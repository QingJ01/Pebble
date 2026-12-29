//! Integration harness: drives `SyncWorker` against an in-process fake IMAP
//! server (tokio TCP, scripted responses) over a plain connection.

use super::*;
use crate::imap::{ConnectionSecurity, ImapConfig};
use pebble_core::{Account, ProviderType};
use std::collections::HashMap;
use std::sync::Mutex as StdMutex;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

mod action_pool;
mod actions;
mod header_first;
mod undelivered;

/// One message in the fake mailbox.
#[derive(Clone)]
struct FakeMessage {
    uid: u32,
    seen: bool,
    raw: Vec<u8>,
}

/// Mailbox state shared between the test and the server task.
#[derive(Default)]
struct FakeMailbox {
    uid_validity: u32,
    messages: Vec<FakeMessage>,
    /// Every command line received, without its tag (for assertions).
    commands: Vec<String>,
    /// Close the connection without replying to a command with this prefix.
    hang_up_on: Option<&'static str>,
    /// Answer a command with this prefix with a tagged NO.
    refuse: Option<&'static str>,
    /// Advertise IDLE. Like some real servers, this one then never reports
    /// anything while idling: it only answers DONE.
    idle: bool,
    /// Advertise CONDSTORE: SELECT reports HIGHESTMODSEQ, FETCH answers
    /// MODSEQ and honors CHANGEDSINCE.
    condstore: bool,
    /// Last MODSEQ handed out by [`FakeMailbox::mark_seen_elsewhere`].
    modseq: u64,
    /// MODSEQ of messages changed after the start; the rest are at 1.
    changed_at: HashMap<u32, u64>,
    /// Another client reads this message while its body is downloaded.
    read_during_download: Option<u32>,
    /// Bodies the server cannot read: a FETCH stops at the first of them and
    /// ends with NO.
    broken: HashSet<u32>,
    /// Close the connection after this many bytes of a body FETCH.
    cut_bodies_after: Option<usize>,
    /// Another client expunges this message right after it was sized.
    expunge_after_sizing: Option<u32>,
    /// Mailboxes besides the Inbox, by name. They are not listed.
    others: HashMap<String, Vec<FakeMessage>>,
    /// Reject the login of any further connection.
    max_connections: Option<usize>,
    connections: usize,
    most_connections: usize,
    /// Answer body FETCHes only while this has permits; each one takes one.
    body_gate: Option<Arc<tokio::sync::Semaphore>>,
    /// Delay before the reply to every command.
    round_trip: Duration,
    /// Shared by all connections.
    bytes_per_second: Option<u64>,
    link_busy_until: Option<tokio::time::Instant>,
}

impl FakeMailbox {
    fn message_modseq(&self, uid: u32) -> u64 {
        self.changed_at.get(&uid).copied().unwrap_or(1)
    }

    fn highest_modseq(&self) -> u64 {
        self.modseq.max(1)
    }

    /// Mark a message read the way another client (webmail) would.
    fn mark_seen_elsewhere(&mut self, uid: u32) {
        self.modseq = self.highest_modseq() + 1;
        let modseq = self.modseq;
        let message = self
            .messages
            .iter_mut()
            .find(|message| message.uid == uid)
            .expect("message on the server");
        message.seen = true;
        self.changed_at.insert(uid, modseq);
    }
}

type Shared = Arc<StdMutex<FakeMailbox>>;

fn raw_message(uid: u32, subject: &str) -> Vec<u8> {
    format!(
        "Message-ID: <m{uid}@fake.test>\r\n\
         From: Sender <sender@fake.test>\r\n\
         To: me@fake.test\r\n\
         Subject: {subject}\r\n\
         Date: Mon, 1 Jan 2024 10:0{d}:00 +0000\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         Body of {subject}\r\n",
        d = uid % 10,
    )
    .into_bytes()
}

/// Parse a UID set such as `1:*`, `3,5:7` against the mailbox's UIDs.
fn uids_in_set(set: &str, all: &[u32]) -> Vec<u32> {
    let max = all.iter().copied().max().unwrap_or(0);
    let mut wanted = Vec::new();
    for part in set.split(',') {
        let (lo, hi) = match part.split_once(':') {
            Some((a, b)) => (a, b),
            None => (part, part),
        };
        let parse = |s: &str| {
            if s == "*" {
                max
            } else {
                s.parse::<u32>().unwrap_or(0)
            }
        };
        let (mut lo, mut hi) = (parse(lo), parse(hi));
        if lo > hi {
            std::mem::swap(&mut lo, &mut hi);
        }
        wanted.extend(all.iter().copied().filter(|uid| *uid >= lo && *uid <= hi));
    }
    wanted.sort_unstable();
    wanted.dedup();
    wanted
}

fn flags(message: &FakeMessage) -> &'static str {
    if message.seen {
        "(\\Seen)"
    } else {
        "()"
    }
}

/// Untagged response bytes for one command (the tagged OK is appended by the caller).
fn respond(mailbox: &mut FakeMailbox, command: &str) -> Vec<u8> {
    let upper = command.to_ascii_uppercase();
    let mut out = Vec::new();
    let uids: Vec<u32> = mailbox.messages.iter().map(|m| m.uid).collect();
    let uid_next = uids.iter().copied().max().unwrap_or(0) + 1;

    if upper.starts_with("CAPABILITY") {
        let mut capabilities = String::from("* CAPABILITY IMAP4rev1 UIDPLUS MOVE");
        if mailbox.idle {
            capabilities.push_str(" IDLE");
        }
        if mailbox.condstore {
            capabilities.push_str(" CONDSTORE");
        }
        push_line(&mut out, capabilities);
    } else if upper.starts_with("LIST") {
        push_line(&mut out, "* LIST (\\HasNoChildren) \"/\" \"INBOX\"");
    } else if upper.starts_with("SELECT") || upper.starts_with("EXAMINE") {
        push_line(&mut out, format!("* {} EXISTS", mailbox.messages.len()));
        push_line(&mut out, "* 0 RECENT");
        push_line(
            &mut out,
            format!("* OK [UIDVALIDITY {}] UIDs valid", mailbox.uid_validity),
        );
        push_line(
            &mut out,
            format!("* OK [UIDNEXT {uid_next}] Predicted next UID"),
        );
        if mailbox.condstore {
            push_line(
                &mut out,
                format!("* OK [HIGHESTMODSEQ {}] Highest", mailbox.highest_modseq()),
            );
        }
        push_line(&mut out, "* FLAGS (\\Seen \\Flagged \\Deleted)");
    } else if upper.starts_with("STATUS") {
        push_line(
            &mut out,
            format!(
                "* STATUS \"INBOX\" (MESSAGES {} UIDNEXT {uid_next} UIDVALIDITY {})",
                mailbox.messages.len(),
                mailbox.uid_validity
            ),
        );
    } else if upper.starts_with("UID SEARCH") {
        // Only "UID n:*"-style criteria are scripted; anything else returns all.
        let found = upper
            .split_whitespace()
            .skip(2)
            .find(|token| token.contains(':') || token.chars().all(|c| c.is_ascii_digit()))
            .map(|set| uids_in_set(set, &uids))
            .unwrap_or_else(|| uids.clone());
        let list: Vec<String> = found.iter().map(u32::to_string).collect();
        push_line(&mut out, format!("* SEARCH {}", list.join(" ")).trim_end());
    } else if upper.starts_with("UID FETCH") {
        let set = command.split_whitespace().nth(2).unwrap_or("");
        let wanted = uids_in_set(set, &uids);
        let changed_since = upper.split("CHANGEDSINCE ").nth(1).and_then(|rest| {
            rest.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse::<u64>()
                .ok()
        });
        let with_modseq =
            mailbox.condstore && (changed_since.is_some() || upper.contains("MODSEQ"));
        for (seq, message) in mailbox.messages.iter().enumerate() {
            if !wanted.contains(&message.uid) {
                continue;
            }
            if upper.contains("BODY.PEEK[]") && mailbox.broken.contains(&message.uid) {
                break;
            }
            if changed_since.is_some_and(|since| mailbox.message_modseq(message.uid) <= since) {
                continue;
            }
            let seq = seq + 1;
            if upper.contains("BODY.PEEK[]")
                || upper.contains("RFC822)")
                || upper.contains("BODY[]")
            {
                out.extend_from_slice(
                    format!(
                        "* {seq} FETCH (UID {} FLAGS {} RFC822.SIZE {} BODY[] {{{}}}\r\n",
                        message.uid,
                        flags(message),
                        message.raw.len(),
                        message.raw.len()
                    )
                    .as_bytes(),
                );
                out.extend_from_slice(&message.raw);
                out.extend_from_slice(b")\r\n");
            } else if let Some(fields) = upper.split("HEADER.FIELDS (").nth(1) {
                let fields = fields.split(')').next().unwrap_or("");
                let header = header_fields(&message.raw, fields);
                out.extend_from_slice(
                    format!(
                        "* {seq} FETCH (UID {} FLAGS {} RFC822.SIZE {} BODY[HEADER.FIELDS ({fields})] {{{}}}\r\n",
                        message.uid,
                        flags(message),
                        message.raw.len(),
                        header.len()
                    )
                    .as_bytes(),
                );
                out.extend_from_slice(&header);
                out.extend_from_slice(b")\r\n");
            } else if upper.contains("BODY.PEEK[HEADER]") {
                let header_end = message
                    .raw
                    .windows(4)
                    .position(|w| w == b"\r\n\r\n")
                    .map(|i| i + 4)
                    .unwrap_or(message.raw.len());
                let header = &message.raw[..header_end];
                out.extend_from_slice(
                    format!(
                        "* {seq} FETCH (UID {} FLAGS {} BODY[HEADER] {{{}}}\r\n",
                        message.uid,
                        flags(message),
                        header.len()
                    )
                    .as_bytes(),
                );
                out.extend_from_slice(header);
                out.extend_from_slice(b")\r\n");
            } else {
                let modseq = if with_modseq {
                    format!(" MODSEQ ({})", mailbox.message_modseq(message.uid))
                } else {
                    String::new()
                };
                push_line(
                    &mut out,
                    format!(
                        "* {seq} FETCH (UID {} FLAGS {} RFC822.SIZE {}{modseq})",
                        message.uid,
                        flags(message),
                        message.raw.len()
                    ),
                );
            }
        }
    } else if upper.starts_with("FETCH") {
        // Sequence-number FETCH: UID/flags listings, or whole messages.
        let count = mailbox.messages.len() as u32;
        let set = command.split_whitespace().nth(1).unwrap_or("");
        let wanted = uids_in_set(set, &(1..=count).collect::<Vec<_>>());
        for (seq, message) in mailbox.messages.iter().enumerate() {
            if upper.contains("BODY.PEEK[]") {
                if wanted.contains(&(seq as u32 + 1)) {
                    if mailbox.broken.contains(&message.uid) {
                        break;
                    }
                    out.extend_from_slice(
                        format!(
                            "* {} FETCH (UID {} BODY[] {{{}}}\r\n",
                            seq + 1,
                            message.uid,
                            message.raw.len()
                        )
                        .as_bytes(),
                    );
                    out.extend_from_slice(&message.raw);
                    out.extend_from_slice(b")\r\n");
                }
                continue;
            }
            push_line(
                &mut out,
                format!(
                    "* {} FETCH (UID {} FLAGS {})",
                    seq + 1,
                    message.uid,
                    flags(message)
                ),
            );
        }
    }
    out
}

/// The header lines named in `fields`, with their continuations.
fn header_fields(raw: &[u8], fields: &str) -> Vec<u8> {
    let text = String::from_utf8_lossy(raw);
    let mut out = String::new();
    let mut keep = false;
    for line in text.split_inclusive("\r\n") {
        if line == "\r\n" {
            break;
        }
        if !line.starts_with([' ', '\t']) {
            let name = line.split(':').next().unwrap_or("");
            keep = fields
                .split(' ')
                .any(|field| field.eq_ignore_ascii_case(name));
        }
        if keep {
            out.push_str(line);
        }
    }
    out.push_str("\r\n");
    out.into_bytes()
}

/// Counts a connection until it ends.
struct Connection(Shared);

impl Connection {
    fn open(mailbox: &Shared) -> Self {
        let mut state = mailbox.lock().unwrap();
        state.connections += 1;
        state.most_connections = state.most_connections.max(state.connections);
        Self(Arc::clone(mailbox))
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.0.lock().unwrap().connections -= 1;
    }
}

/// Write `bytes` at the speed of the simulated link.
async fn write_paced(
    write: &mut tokio::net::tcp::OwnedWriteHalf,
    mailbox: &Shared,
    bytes: &[u8],
) -> std::io::Result<()> {
    let Some(speed) = mailbox.lock().unwrap().bytes_per_second else {
        return write.write_all(bytes).await;
    };
    for chunk in bytes.chunks(32 * 1024) {
        let sent_at = {
            let mut mailbox = mailbox.lock().unwrap();
            let now = tokio::time::Instant::now();
            let start = mailbox.link_busy_until.map_or(now, |until| until.max(now));
            let sent_at = start + Duration::from_secs_f64(chunk.len() as f64 / speed as f64);
            mailbox.link_busy_until = Some(sent_at);
            sent_at
        };
        tokio::time::sleep_until(sent_at).await;
        write.write_all(chunk).await?;
    }
    Ok(())
}

/// Whether a body FETCH includes a message the server cannot read.
fn asks_for_broken(mailbox: &FakeMailbox, upper: &str) -> bool {
    let mut words = upper.split_whitespace();
    let by_uid = words.next() == Some("UID");
    let set = words.nth(usize::from(by_uid)).unwrap_or("");
    if by_uid {
        let uids: Vec<u32> = mailbox.broken.iter().copied().collect();
        // A range may name UIDs that no longer exist.
        return uids_in_set(set, &uids)
            .iter()
            .any(|uid| mailbox.messages.iter().any(|message| message.uid == *uid));
    }
    let count = mailbox.messages.len() as u32;
    uids_in_set(set, &(1..=count).collect::<Vec<_>>())
        .iter()
        .any(|seq| {
            mailbox
                .broken
                .contains(&mailbox.messages[*seq as usize - 1].uid)
        })
}

async fn serve(listener: TcpListener, mailbox: Shared) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let mailbox = Arc::clone(&mailbox);
        let connection = Connection::open(&mailbox);
        tokio::spawn(async move {
            let _connection = connection;
            let (read, mut write) = stream.into_split();
            let mut reader = BufReader::new(read);
            if write
                .write_all(b"* OK [CAPABILITY IMAP4rev1] fake ready\r\n")
                .await
                .is_err()
            {
                return;
            }
            let mut buf = String::new();
            let mut selected = String::from("INBOX");
            loop {
                buf.clear();
                match reader.read_line(&mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {}
                }
                let line = buf.trim_end().to_string();
                // Swallow literals sent by the client (e.g. LOGIN {n}).
                if let Some(len) = line
                    .strip_suffix('}')
                    .and_then(|rest| rest.rsplit_once('{'))
                    .and_then(|(_, n)| n.trim_end_matches('+').parse::<usize>().ok())
                {
                    let _ = write.write_all(b"+ go ahead\r\n").await;
                    let mut literal = vec![0; len];
                    let _ = reader.read_exact(&mut literal).await;
                    let mut rest = String::new();
                    let _ = reader.read_line(&mut rest).await;
                }
                let Some((tag, command)) = line.split_once(' ') else {
                    continue;
                };
                let upper = command.to_ascii_uppercase();
                let round_trip = mailbox.lock().unwrap().round_trip;
                if !round_trip.is_zero() {
                    tokio::time::sleep(round_trip).await;
                }
                if upper.starts_with("LOGIN") {
                    let accepted = {
                        let mailbox = mailbox.lock().unwrap();
                        mailbox
                            .max_connections
                            .is_none_or(|max| mailbox.connections <= max)
                    };
                    if !accepted {
                        mailbox.lock().unwrap().commands.push(command.to_string());
                        let _ = write
                            .write_all(format!("{tag} NO too many connections\r\n").as_bytes())
                            .await;
                        continue;
                    }
                }
                if upper.starts_with("SELECT") {
                    selected = command["SELECT".len()..]
                        .trim()
                        .trim_matches('"')
                        .to_string();
                }
                let body_gate = mailbox
                    .lock()
                    .unwrap()
                    .body_gate
                    .clone()
                    .filter(|_| upper.contains("BODY.PEEK[]"));
                if let Some(gate) = body_gate {
                    mailbox
                        .lock()
                        .unwrap()
                        .commands
                        .push(format!("waiting: {command}"));
                    tokio::select! {
                        permit = gate.acquire_owned() => permit.unwrap().forget(),
                        // The client sends nothing more, so it hung up.
                        _ = reader.fill_buf() => return,
                    }
                }
                if upper == "IDLE" {
                    mailbox.lock().unwrap().commands.push(command.to_string());
                    if write.write_all(b"+ idling\r\n").await.is_err() {
                        return;
                    }
                    loop {
                        buf.clear();
                        match reader.read_line(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(_) if buf.trim().eq_ignore_ascii_case("DONE") => break,
                            Ok(_) => {}
                        }
                    }
                    let _ = write
                        .write_all(format!("{tag} OK IDLE terminated\r\n").as_bytes())
                        .await;
                    continue;
                }
                let (hang_up, refuse, broken, cut_after, response) = {
                    let mut mailbox = mailbox.lock().unwrap();
                    mailbox.commands.push(command.to_string());
                    let response = if selected == "INBOX" {
                        respond(&mut mailbox, command)
                    } else {
                        let other = mailbox.others.remove(&selected).unwrap_or_default();
                        let inbox = std::mem::replace(&mut mailbox.messages, other);
                        let response = respond(&mut mailbox, command);
                        let other = std::mem::replace(&mut mailbox.messages, inbox);
                        mailbox.others.insert(selected.clone(), other);
                        response
                    };
                    let bodies = upper.contains("BODY.PEEK[]");
                    let broken = bodies && asks_for_broken(&mailbox, &upper);
                    let cut_after = mailbox.cut_bodies_after.filter(|_| bodies);
                    if upper.contains("RFC822.SIZE") {
                        if let Some(uid) = mailbox.expunge_after_sizing.take() {
                            mailbox.messages.retain(|message| message.uid != uid);
                        }
                    }
                    if upper.contains("BODY.PEEK[]") {
                        if let Some(uid) = mailbox.read_during_download.take() {
                            mailbox.mark_seen_elsewhere(uid);
                        }
                    }
                    let matches =
                        |prefix: Option<&str>| prefix.is_some_and(|p| upper.starts_with(p));
                    (
                        matches(mailbox.hang_up_on),
                        matches(mailbox.refuse),
                        broken,
                        cut_after,
                        response,
                    )
                };
                if hang_up {
                    // Dropping both halves closes the socket: the client
                    // sees EOF in the middle of the command.
                    return;
                }
                if refuse {
                    let _ = write
                        .write_all(format!("{tag} NO command refused\r\n").as_bytes())
                        .await;
                    continue;
                }
                if let Some(cut_after) = cut_after {
                    let _ = write
                        .write_all(&response[..cut_after.min(response.len())])
                        .await;
                    return;
                }
                let _ = write_paced(&mut write, &mailbox, &response).await;
                if broken {
                    let _ = write
                        .write_all(format!("{tag} NO message cannot be read\r\n").as_bytes())
                        .await;
                    continue;
                }
                if upper.starts_with("LOGOUT") {
                    let _ = write.write_all(b"* BYE logging out\r\n").await;
                    let _ = write
                        .write_all(format!("{tag} OK LOGOUT done\r\n").as_bytes())
                        .await;
                    return;
                }
                let _ = write
                    .write_all(
                        format!(
                            "{tag} OK {} done\r\n",
                            upper.split(' ').next().unwrap_or("")
                        )
                        .as_bytes(),
                    )
                    .await;
            }
        });
    }
}

async fn start_fake_imap(mailbox: Shared) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(serve(listener, mailbox));
    port
}

fn harness_store() -> Arc<Store> {
    with_account(Store::open_in_memory().unwrap())
}

fn with_account(store: Store) -> Arc<Store> {
    let store = Arc::new(store);
    let now = now_timestamp();
    store
        .insert_account(&Account {
            id: "acct".to_string(),
            email: "me@fake.test".to_string(),
            display_name: "Me".to_string(),
            account_label: None,
            provider_display_name: None,
            color: None,
            provider: ProviderType::Imap,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
    store
}

fn fake_provider(port: u16) -> Arc<ImapMailProvider> {
    Arc::new(ImapMailProvider::new(ImapConfig {
        host: "127.0.0.1".to_string(),
        port,
        username: "me".to_string(),
        password: "secret".to_string(),
        security: ConnectionSecurity::Plain,
        accept_invalid_certs: false,
        proxy: None,
    }))
}

fn harness_worker(port: u16, store: Arc<Store>, dir: &Path) -> SyncWorker {
    let (_stop_tx, stop_rx) = watch::channel(false);
    SyncWorker::new("acct", fake_provider(port), store, stop_rx, dir)
}

/// A worker for `run()`, with the stop signal and the stored-message stream.
fn running_harness_worker(
    port: u16,
    store: Arc<Store>,
    dir: &Path,
) -> (
    SyncWorker,
    watch::Sender<bool>,
    mpsc::UnboundedReceiver<StoredMessage>,
) {
    let (stop_tx, stop_rx) = watch::channel(false);
    let (message_tx, message_rx) = mpsc::unbounded_channel();
    let worker = SyncWorker::new("acct", fake_provider(port), store, stop_rx, dir)
        .with_message_tx(message_tx);
    (worker, stop_tx, message_rx)
}

/// Wait for the stored message with `subject`, skipping others.
async fn next_stored(
    message_rx: &mut mpsc::UnboundedReceiver<StoredMessage>,
    subject: &str,
) -> StoredMessage {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let stored = message_rx.recv().await.expect("worker still running");
            if stored.message.subject == subject {
                return stored;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{subject} was never stored"))
}

fn messages(uids: std::ops::RangeInclusive<u32>) -> Vec<FakeMessage> {
    uids.map(|uid| FakeMessage {
        uid,
        seen: false,
        raw: raw_message(uid, &format!("Message {uid}")),
    })
    .collect()
}

/// Issue #152: the first connection fails (at login the network, DNS or a
/// local proxy is often not up yet). The worker used to end there, leaving
/// the account unsynced until the window was focused; it must keep trying,
/// and a sync trigger such as focus must retry at once.
#[tokio::test]
async fn worker_retries_a_refused_first_connection() {
    // A port nobody listens on yet: the first connect is refused.
    let port = {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap().port()
    };
    let store = harness_store();
    let dir = tempfile_dir();
    let (worker, stop_tx, mut message_rx) = running_harness_worker(port, store, &dir);
    let (error_tx, mut error_rx) = mpsc::unbounded_channel();
    let worker = worker.with_error_tx(error_tx);
    let (trigger_tx, trigger_rx) = mpsc::unbounded_channel();
    let config = SyncConfig {
        reconcile_interval_secs: 3600,
        ..Default::default()
    };
    let run = tokio::spawn(async move { worker.run(config, Some(trigger_rx)).await });

    let error = tokio::time::timeout(Duration::from_secs(10), error_rx.recv())
        .await
        .expect("the refused connection is reported")
        .unwrap();
    assert_eq!(error.error_type, "connection");

    // The network comes up, then the user focuses the window.
    let mailbox: Shared = Arc::new(StdMutex::new(FakeMailbox {
        uid_validity: 7,
        messages: messages(1..=2),
        ..Default::default()
    }));
    let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    tokio::spawn(serve(listener, Arc::clone(&mailbox)));
    trigger_tx
        .send(SyncTrigger::WindowFocus)
        .expect("the worker must still be running after a refused connection");

    next_stored(&mut message_rx, "Message 1").await;
    next_stored(&mut message_rx, "Message 2").await;

    stop_tx.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .expect("worker stops")
        .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

/// Issue #152: the server accepts IDLE but never reports new mail over it.
/// With IDLE active the worker used to stop polling, so new mail waited for
/// the 15-minute reconcile (or for the window to be focused, which syncs
/// without notifying). The inbox check must still find it, as new mail.
#[tokio::test]
async fn worker_finds_new_mail_the_idle_server_never_reports() {
    let mailbox: Shared = Arc::new(StdMutex::new(FakeMailbox {
        uid_validity: 7,
        messages: messages(1..=2),
        idle: true,
        ..Default::default()
    }));
    let port = start_fake_imap(Arc::clone(&mailbox)).await;
    let store = harness_store();
    let dir = tempfile_dir();
    let (worker, stop_tx, mut message_rx) = running_harness_worker(port, store, &dir);
    let (status_tx, mut status_rx) = mpsc::unbounded_channel();
    let worker = worker.with_runtime_status_tx(status_tx);
    let config = SyncConfig {
        poll_interval_secs: 1,
        reconcile_interval_secs: 3600,
        idle_check_interval_secs: 1,
        ..Default::default()
    };
    let run = tokio::spawn(async move { worker.run(config, None).await });

    next_stored(&mut message_rx, "Message 2").await;
    let status = tokio::time::timeout(Duration::from_secs(10), status_rx.recv())
        .await
        .expect("runtime status")
        .unwrap();
    assert_eq!(status, SyncRuntimeStatus::ImapIdleAvailable);
    tokio::time::timeout(Duration::from_secs(10), async {
        while !mailbox.lock().unwrap().commands.iter().any(|c| c == "IDLE") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the IDLE watcher starts idling");

    // New mail arrives; the server says nothing over IDLE.
    mailbox.lock().unwrap().messages.extend(messages(3..=3));

    let stored = next_stored(&mut message_rx, "Message 3").await;
    assert!(stored.notify, "mail found by the inbox check is new mail");
    assert!(!stored.reconciliation);

    stop_tx.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .expect("worker stops")
        .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

/// New mail must still be found by the inbox check while the minute flag
/// check runs more often than it (#120 review). A timer made afresh on
/// every pass of the worker's loop restarted each time the flag check
/// fired, so an inbox check of a minute or more never came: no #152
/// fallback under IDLE, and no polling in the background.
async fn inbox_check_still_runs_next_to_the_flag_check(idle: bool) {
    let mailbox: Shared = Arc::new(StdMutex::new(FakeMailbox {
        uid_validity: 7,
        messages: messages(1..=2),
        idle,
        condstore: true,
        ..Default::default()
    }));
    let port = start_fake_imap(Arc::clone(&mailbox)).await;
    let store = harness_store();
    let dir = tempfile_dir();
    let (worker, stop_tx, mut message_rx) = running_harness_worker(port, store, &dir);
    // The inbox check (2 s) is slower than the flag check (1 s), as in
    // production (2 min under IDLE or in the background vs 1 min).
    let config = SyncConfig {
        poll_interval_secs: 2,
        reconcile_interval_secs: 3600,
        idle_check_interval_secs: 2,
        inbox_flag_check_interval_secs: 1,
        ..Default::default()
    };
    let run = tokio::spawn(async move { worker.run(config, None).await });
    next_stored(&mut message_rx, "Message 2").await;
    if idle {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !mailbox.lock().unwrap().commands.iter().any(|c| c == "IDLE") {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the IDLE watcher starts idling");
    }

    // New mail arrives; an IDLE server says nothing about it.
    mailbox.lock().unwrap().messages.extend(messages(3..=3));

    let stored = next_stored(&mut message_rx, "Message 3").await;
    assert!(stored.notify, "mail found by the inbox check is new mail");

    stop_worker(stop_tx, run, dir).await;
}

#[tokio::test]
async fn inbox_check_still_runs_next_to_the_flag_check_under_idle() {
    inbox_check_still_runs_next_to_the_flag_check(true).await;
}

#[tokio::test]
async fn inbox_check_still_runs_next_to_the_flag_check_when_polling() {
    inbox_check_still_runs_next_to_the_flag_check(false).await;
}

fn inbox_subjects(store: &Store) -> Vec<String> {
    let inbox = store
        .list_folders("acct")
        .unwrap()
        .into_iter()
        .find(|folder| folder.role == Some(pebble_core::FolderRole::Inbox))
        .expect("inbox folder");
    let mut subjects: Vec<String> = store
        .list_messages_by_folder(&inbox.id, 100, 0)
        .unwrap()
        .into_iter()
        .map(|message| message.subject)
        .collect();
    subjects.sort();
    subjects
}

fn inbox_message(store: &Store, subject: &str) -> pebble_core::MessageSummary {
    let inbox = store
        .list_folders("acct")
        .unwrap()
        .into_iter()
        .find(|folder| folder.role == Some(pebble_core::FolderRole::Inbox))
        .expect("inbox folder");
    store
        .list_messages_by_folder(&inbox.id, 100, 0)
        .unwrap()
        .into_iter()
        .find(|message| message.subject == subject)
        .unwrap_or_else(|| panic!("{subject} is stored"))
}

async fn wait_until_read(store: &Store, subject: &str) -> pebble_core::MessageSummary {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let message = inbox_message(store, subject);
            if message.is_read {
                return message;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{subject} never showed as read"))
}

/// Flag reconcile leaves rows touched in the last minute alone (local
/// write-back race guard); age the freshly synced rows past it.
async fn age_stored_messages(store: &Arc<Store>) {
    store
        .with_write_async(|conn| {
            conn.execute("UPDATE messages SET updated_at = updated_at - 3600", [])?;
            Ok(())
        })
        .await
        .unwrap();
}

fn count_commands(mailbox: &Shared, pick: impl Fn(&str) -> bool) -> usize {
    mailbox
        .lock()
        .unwrap()
        .commands
        .iter()
        .filter(|command| pick(&command.to_ascii_uppercase()))
        .count()
}

/// A flag fetch made by reconcile, as opposed to a download of new mail.
fn is_flag_fetch(command: &str) -> bool {
    command.starts_with("UID FETCH")
        && (command.contains("FLAGS MODSEQ") || command.contains("CHANGEDSINCE"))
}

async fn stop_worker(stop_tx: watch::Sender<bool>, run: tokio::task::JoinHandle<()>, dir: PathBuf) {
    stop_tx.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .expect("worker stops")
        .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

/// Issue #120: mail read in another client (webmail) stayed unread for up
/// to 15 minutes, because IDLE and the inbox check only look for new UIDs.
/// With CONDSTORE the Inbox flag check must pick it up on its own, fetch
/// only what changed, and leave flags alone while HIGHESTMODSEQ stands still.
#[tokio::test]
async fn inbox_flag_check_shows_mail_read_in_another_client() {
    let mailbox: Shared = Arc::new(StdMutex::new(FakeMailbox {
        uid_validity: 7,
        messages: messages(1..=2),
        idle: true,
        condstore: true,
        ..Default::default()
    }));
    let port = start_fake_imap(Arc::clone(&mailbox)).await;
    let store = harness_store();
    let dir = tempfile_dir();
    let (worker, stop_tx, mut message_rx) = running_harness_worker(port, Arc::clone(&store), &dir);
    let (refresh_tx, mut refresh_rx) = mpsc::unbounded_channel();
    let worker = worker.with_thread_refresh_tx(refresh_tx);
    // Only the flag check runs often: no inbox check, no timed reconcile.
    let config = SyncConfig {
        poll_interval_secs: 3600,
        reconcile_interval_secs: 3600,
        idle_check_interval_secs: 3600,
        inbox_flag_check_interval_secs: 1,
        ..Default::default()
    };
    let run = tokio::spawn(async move { worker.run(config, None).await });
    next_stored(&mut message_rx, "Message 2").await;
    age_stored_messages(&store).await;

    // The first check applies the Inbox's flags once and records the MODSEQ
    // they were applied at (the startup sync deliberately does not).
    let inbox_id = store
        .list_folders("acct")
        .unwrap()
        .into_iter()
        .find(|folder| folder.role == Some(pebble_core::FolderRole::Inbox))
        .unwrap()
        .id;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let state = store.get_folder_sync_state("acct", &inbox_id).unwrap();
            if parse_imap_folder_cursor(state.as_deref()).highest_modseq == Some(1) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the first flag check records the Inbox's MODSEQ");
    let flag_fetches = count_commands(&mailbox, is_flag_fetch);
    let selects = count_commands(&mailbox, |c| c.starts_with("SELECT"));
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(
        count_commands(&mailbox, |c| c.starts_with("SELECT")) > selects,
        "the check keeps running"
    );
    assert_eq!(
        count_commands(&mailbox, is_flag_fetch),
        flag_fetches,
        "an unchanged HIGHESTMODSEQ fetches no flags"
    );
    assert!(!inbox_message(&store, "Message 1").is_read);

    mailbox.lock().unwrap().mark_seen_elsewhere(1);

    let read = wait_until_read(&store, "Message 1").await;
    assert!(!inbox_message(&store, "Message 2").is_read);
    let last_flag_fetch = {
        let mailbox = mailbox.lock().unwrap();
        mailbox
            .commands
            .iter()
            .rev()
            .find(|c| is_flag_fetch(&c.to_ascii_uppercase()))
            .cloned()
            .unwrap()
    };
    assert!(
        last_flag_fetch
            .to_ascii_uppercase()
            .contains("CHANGEDSINCE 1"),
        "only what changed is fetched: {last_flag_fetch}"
    );
    let refresh = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let refresh = refresh_rx.recv().await.expect("worker still running");
            if refresh.message_ids.contains(&read.id) {
                return refresh;
            }
        }
    })
    .await
    .expect("open lists are told to refresh");
    assert_eq!(refresh.folder_ids, vec![inbox_id]);

    stop_worker(stop_tx, run, dir).await;
}

/// Issue #120: coming back to Pebble from a webmail tab shows at once what
/// was read there, without waiting for the next flag check.
#[tokio::test]
async fn window_focus_shows_mail_read_in_another_client() {
    let mailbox: Shared = Arc::new(StdMutex::new(FakeMailbox {
        uid_validity: 7,
        messages: messages(1..=2),
        condstore: true,
        ..Default::default()
    }));
    let port = start_fake_imap(Arc::clone(&mailbox)).await;
    let store = harness_store();
    let dir = tempfile_dir();
    let (worker, stop_tx, mut message_rx) = running_harness_worker(port, Arc::clone(&store), &dir);
    let (trigger_tx, trigger_rx) = mpsc::unbounded_channel();
    let config = SyncConfig {
        poll_interval_secs: 3600,
        reconcile_interval_secs: 3600,
        inbox_flag_check_interval_secs: 3600,
        ..Default::default()
    };
    let run = tokio::spawn(async move { worker.run(config, Some(trigger_rx)).await });
    next_stored(&mut message_rx, "Message 2").await;
    age_stored_messages(&store).await;

    mailbox.lock().unwrap().mark_seen_elsewhere(1);
    trigger_tx.send(SyncTrigger::WindowFocus).unwrap();

    wait_until_read(&store, "Message 1").await;
    assert!(!inbox_message(&store, "Message 2").is_read);

    stop_worker(stop_tx, run, dir).await;
}

/// Issue #120: Sync now only fetched new mail, so mail read in another
/// client stayed unread until the 15-minute reconcile. A manual refresh
/// syncs flags too, also on servers without CONDSTORE.
#[tokio::test]
async fn manual_refresh_shows_mail_read_in_another_client() {
    let mailbox: Shared = Arc::new(StdMutex::new(FakeMailbox {
        uid_validity: 7,
        messages: messages(1..=2),
        ..Default::default()
    }));
    let port = start_fake_imap(Arc::clone(&mailbox)).await;
    let store = harness_store();
    let dir = tempfile_dir();
    let (worker, stop_tx, mut message_rx) = running_harness_worker(port, Arc::clone(&store), &dir);
    let (trigger_tx, trigger_rx) = mpsc::unbounded_channel();
    let config = SyncConfig {
        poll_interval_secs: 3600,
        reconcile_interval_secs: 3600,
        ..Default::default()
    };
    let run = tokio::spawn(async move { worker.run(config, Some(trigger_rx)).await });
    next_stored(&mut message_rx, "Message 2").await;
    age_stored_messages(&store).await;

    mailbox.lock().unwrap().messages[0].seen = true;
    trigger_tx.send(SyncTrigger::Manual).unwrap();

    wait_until_read(&store, "Message 1").await;
    assert!(!inbox_message(&store, "Message 2").is_read);

    stop_worker(stop_tx, run, dir).await;
}

/// Issue #120: reconcile leaves alone a message stored in the last minute,
/// but used to record the server's HIGHESTMODSEQ anyway. With CONDSTORE the
/// next pass only asks for changes after it, so mail read elsewhere right
/// after it arrived stayed unread for good.
#[tokio::test]
async fn mail_read_elsewhere_right_after_it_arrived_is_not_lost() {
    let mailbox: Shared = Arc::new(StdMutex::new(FakeMailbox {
        uid_validity: 7,
        messages: messages(1..=2),
        condstore: true,
        ..Default::default()
    }));
    let port = start_fake_imap(Arc::clone(&mailbox)).await;
    let store = harness_store();
    let dir = tempfile_dir();
    let worker = harness_worker(port, Arc::clone(&store), &dir);
    worker.provider.connect().await.unwrap();
    worker.initial_sync().await.unwrap();
    let inbox = store
        .list_folders("acct")
        .unwrap()
        .into_iter()
        .find(|folder| folder.role == Some(pebble_core::FolderRole::Inbox))
        .unwrap();
    worker.reconcile_folder(&inbox).await.unwrap();

    // Read in webmail while the copy here is still fresh: left for later.
    mailbox.lock().unwrap().mark_seen_elsewhere(1);
    worker.reconcile_folder(&inbox).await.unwrap();
    assert!(!inbox_message(&store, "Message 1").is_read);

    // A minute on, the next pass still asks for that change.
    age_stored_messages(&store).await;
    worker.reconcile_folder(&inbox).await.unwrap();
    assert!(
        inbox_message(&store, "Message 1").is_read,
        "commands: {:#?}",
        mailbox.lock().unwrap().commands
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn backfill_page_then_reconcile_against_fake_imap_server() {
    let mailbox: Shared = Arc::new(StdMutex::new(FakeMailbox {
        uid_validity: 7,
        messages: (1..=3)
            .map(|uid| FakeMessage {
                uid,
                seen: uid == 1,
                raw: raw_message(uid, &format!("Message {uid}")),
            })
            .collect(),
        ..Default::default()
    }));
    let port = start_fake_imap(Arc::clone(&mailbox)).await;
    let store = harness_store();
    let dir = tempfile_dir();
    let worker = harness_worker(port, Arc::clone(&store), &dir);

    worker.provider.connect().await.unwrap();
    worker.initial_sync().await.unwrap();

    assert_eq!(
        inbox_subjects(&store),
        vec!["Message 1", "Message 2", "Message 3"],
        "commands: {:#?}",
        mailbox.lock().unwrap().commands
    );

    let inbox_messages = |store: &Store| {
        let inbox = store
            .list_folders("acct")
            .unwrap()
            .into_iter()
            .find(|folder| folder.role == Some(pebble_core::FolderRole::Inbox))
            .unwrap();
        store.list_messages_by_folder(&inbox.id, 100, 0).unwrap()
    };
    // Backfill also pulls the server's flags for new messages, so message 1
    // (\Seen on the server) starts read without waiting for a reconcile.
    let initial = inbox_messages(&store);
    assert_eq!(initial.len(), 3);
    for message in &initial {
        assert_eq!(
            message.is_read,
            message.subject == "Message 1",
            "initial read state of {}: {:#?}",
            message.subject,
            mailbox.lock().unwrap().commands
        );
    }
    {
        let commands = &mailbox.lock().unwrap().commands;
        assert!(commands.iter().any(|c| c.starts_with("LOGIN")));
        assert!(commands.iter().any(|c| c.contains("BODY.PEEK[]")));
    }

    // Server side: message 2 is expunged and message 3 is read elsewhere.
    {
        let mut mailbox = mailbox.lock().unwrap();
        mailbox.messages.retain(|message| message.uid != 2);
        mailbox
            .messages
            .iter_mut()
            .filter(|message| message.uid == 3)
            .for_each(|message| message.seen = true);
    }

    let inbox = store
        .list_folders("acct")
        .unwrap()
        .into_iter()
        .find(|folder| folder.role == Some(pebble_core::FolderRole::Inbox))
        .unwrap();
    // Flag reconcile skips rows touched in the last minute (local write-back
    // race guard); age the freshly synced rows past it.
    store
        .with_write_async(|conn| {
            conn.execute("UPDATE messages SET updated_at = updated_at - 3600", [])?;
            Ok(())
        })
        .await
        .unwrap();
    worker.reconcile_folder(&inbox).await.unwrap();

    assert_eq!(
        inbox_subjects(&store),
        vec!["Message 1", "Message 3"],
        "commands: {:#?}",
        mailbox.lock().unwrap().commands
    );
    // Both messages are \Seen on the server now; reconcile pulls the flags.
    let after = inbox_messages(&store);
    assert!(
        after.iter().all(|message| message.is_read),
        "reconcile must pull the remote \\Seen flags: {:#?}",
        mailbox.lock().unwrap().commands
    );
    assert!(mailbox
        .lock()
        .unwrap()
        .commands
        .iter()
        .any(|c| c.starts_with("UID FETCH") && c.contains("FLAGS")));
    let _ = worker.provider.disconnect().await;
    let _ = std::fs::remove_dir_all(dir);
}

fn tempfile_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pebble-fake-imap-{}", new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn push_line(out: &mut Vec<u8>, text: impl AsRef<str>) {
    out.extend_from_slice(text.as_ref().as_bytes());
    out.extend_from_slice(b"\r\n");
}

/// Mailbox with messages 1..=n, synced into a fresh store.
async fn synced_harness(n: u32) -> (Shared, Arc<Store>, SyncWorker, PathBuf, pebble_core::Folder) {
    let mailbox: Shared = Arc::new(StdMutex::new(FakeMailbox {
        uid_validity: 7,
        messages: (1..=n)
            .map(|uid| FakeMessage {
                uid,
                seen: false,
                raw: raw_message(uid, &format!("Message {uid}")),
            })
            .collect(),
        ..Default::default()
    }));
    let port = start_fake_imap(Arc::clone(&mailbox)).await;
    let store = harness_store();
    let dir = tempfile_dir();
    let worker = harness_worker(port, Arc::clone(&store), &dir);
    worker.provider.connect().await.unwrap();
    worker.initial_sync().await.unwrap();
    let inbox = store
        .list_folders("acct")
        .unwrap()
        .into_iter()
        .find(|folder| folder.role == Some(pebble_core::FolderRole::Inbox))
        .unwrap();
    // Let the first reconcile set the deletion baseline and verify
    // tombstones, so later passes only run the checks a test triggers.
    worker.reconcile_folder(&inbox).await.unwrap();
    assert_eq!(inbox_subjects(&store).len(), n as usize);
    (mailbox, store, worker, dir, inbox)
}

/// Issue #134: the server drops the connection in the middle of the UID
/// SEARCH that checks for expunged messages. async-imap reports that as an
/// empty result; reconcile must fail instead of emptying the folder. The
/// strict search, the second look before emptying a folder and the SELECT
/// completeness check each stop this on their own.
#[tokio::test]
async fn reconcile_keeps_messages_when_the_connection_drops_during_uid_search() {
    let (mailbox, store, worker, dir, inbox) = synced_harness(3).await;
    {
        let mut mailbox = mailbox.lock().unwrap();
        // A new message changes EXISTS/UIDNEXT so the deletion check runs.
        mailbox.messages.push(FakeMessage {
            uid: 9,
            seen: false,
            raw: raw_message(9, "Message 9"),
        });
        mailbox.messages.retain(|message| message.uid != 2);
        mailbox.hang_up_on = Some("UID SEARCH");
    }

    let result = worker.reconcile_folder(&inbox).await;

    assert!(result.is_err(), "a dropped search must be an error");
    assert_eq!(
        inbox_subjects(&store),
        vec!["Message 1", "Message 2", "Message 3"],
        "nothing may be deleted on a failed check"
    );
    let _ = worker.provider.disconnect().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn reconcile_keeps_messages_when_the_server_refuses_uid_search() {
    let (mailbox, store, worker, dir, inbox) = synced_harness(3).await;
    {
        let mut mailbox = mailbox.lock().unwrap();
        mailbox.messages.retain(|message| message.uid != 3);
        mailbox.refuse = Some("UID SEARCH");
    }

    assert!(worker.reconcile_folder(&inbox).await.is_err());
    assert_eq!(
        inbox_subjects(&store),
        vec!["Message 1", "Message 2", "Message 3"]
    );

    // Once the server answers again the real expunge goes through.
    mailbox.lock().unwrap().refuse = None;
    worker.reconcile_folder(&inbox).await.unwrap();
    assert_eq!(inbox_subjects(&store), vec!["Message 1", "Message 2"]);
    let _ = worker.provider.disconnect().await;
    let _ = std::fs::remove_dir_all(dir);
}

/// Folders emptied by the old bug come back on the first reconcile, while a
/// soft-deleted message the server no longer has stays deleted.
#[tokio::test]
async fn reconcile_restores_soft_deleted_messages_the_server_still_has() {
    let (mailbox, store, worker, dir, inbox) = synced_harness(3).await;
    let ids: Vec<String> = store
        .list_messages_by_folder(&inbox.id, 100, 0)
        .unwrap()
        .into_iter()
        .map(|message| message.id)
        .collect();
    store.bulk_soft_delete(&ids).unwrap();
    // State written by an older version: no tombstone check done yet.
    let mut cursor = worker
        .stored_imap_folder_cursor_async(&inbox)
        .await
        .unwrap();
    cursor.tombstones_verified = false;
    let state = serialize_imap_folder_cursor(&cursor).unwrap();
    store
        .set_folder_sync_state("acct", &inbox.id, &state)
        .unwrap();
    {
        let mut mailbox = mailbox.lock().unwrap();
        mailbox.messages.retain(|message| message.uid != 3);
        // Read in another client while Pebble had it marked deleted.
        mailbox
            .messages
            .iter_mut()
            .filter(|message| message.uid == 1)
            .for_each(|message| message.seen = true);
    }
    assert!(inbox_subjects(&store).is_empty());

    worker.reconcile_folder(&inbox).await.unwrap();

    assert_eq!(inbox_subjects(&store), vec!["Message 1", "Message 2"]);
    let restored = store.list_messages_by_folder(&inbox.id, 100, 0).unwrap();
    for message in &restored {
        assert_eq!(
            message.is_read,
            message.subject == "Message 1",
            "restored {} must carry the server's flags",
            message.subject
        );
    }
    let mut pending: Vec<String> = store
        .list_search_pending()
        .unwrap()
        .into_iter()
        .map(|(id, operation)| {
            assert_eq!(operation, "index");
            id
        })
        .collect();
    pending.sort();
    let mut restored_ids: Vec<String> = restored.into_iter().map(|m| m.id).collect();
    restored_ids.sort();
    assert_eq!(
        pending, restored_ids,
        "restored messages are queued for search"
    );
    assert!(
        worker
            .stored_imap_folder_cursor_async(&inbox)
            .await
            .unwrap()
            .tombstones_verified
    );

    // The check is done once: an unchanged mailbox needs no further search.
    let searches_before = mailbox
        .lock()
        .unwrap()
        .commands
        .iter()
        .filter(|c| c.starts_with("UID SEARCH"))
        .count();
    worker.reconcile_folder(&inbox).await.unwrap();
    let searches_after = mailbox
        .lock()
        .unwrap()
        .commands
        .iter()
        .filter(|c| c.starts_with("UID SEARCH"))
        .count();
    assert_eq!(searches_before, searches_after);
    let _ = worker.provider.disconnect().await;
    let _ = std::fs::remove_dir_all(dir);
}

fn inbox_folder(store: &Store) -> pebble_core::Folder {
    store
        .list_folders("acct")
        .unwrap()
        .into_iter()
        .find(|folder| folder.role == Some(pebble_core::FolderRole::Inbox))
        .expect("inbox folder")
}

/// Every message FETCH made so far, without the UID set.
fn fetch_items(mailbox: &Shared) -> Vec<String> {
    mailbox
        .lock()
        .unwrap()
        .commands
        .iter()
        .filter(|command| command.starts_with("UID FETCH"))
        .map(|command| command.splitn(4, ' ').nth(3).unwrap().to_string())
        .collect()
}

/// Size and flags share one FETCH per page; after it only bodies are
/// fetched, one FETCH per batch of 50.
#[tokio::test]
async fn new_messages_cost_one_info_fetch_plus_one_fetch_per_body_batch() {
    let mut on_server = messages(1..=120);
    on_server[6].seen = true;
    on_server[110].seen = true;
    let mailbox: Shared = Arc::new(StdMutex::new(FakeMailbox {
        uid_validity: 7,
        messages: on_server,
        ..Default::default()
    }));
    let port = start_fake_imap(Arc::clone(&mailbox)).await;
    let store = harness_store();
    let dir = tempfile_dir();
    let (message_tx, mut message_rx) = mpsc::unbounded_channel();
    let worker = harness_worker(port, Arc::clone(&store), &dir).with_message_tx(message_tx);
    worker.provider.connect().await.unwrap();
    worker.initial_sync().await.unwrap();

    assert_eq!(
        fetch_items(&mailbox),
        vec![
            "(UID FLAGS RFC822.SIZE)",
            "(UID BODY.PEEK[])",
            "(UID BODY.PEEK[])",
            "(UID BODY.PEEK[])",
        ]
    );
    let stored = store
        .list_messages_by_folder(&inbox_folder(&store).id, 200, 0)
        .unwrap();
    assert_eq!(stored.len(), 120);
    let mut read: Vec<&str> = stored
        .iter()
        .filter(|message| message.is_read)
        .map(|message| message.subject.as_str())
        .collect();
    read.sort_unstable();
    assert_eq!(read, vec!["Message 111", "Message 7"]);
    // Announced once each, in the order they were downloaded.
    let mut announced = Vec::new();
    while let Ok(event) = message_rx.try_recv() {
        announced.push(event.message.remote_id.parse::<u32>().unwrap());
    }
    assert_eq!(announced, (1..=120).collect::<Vec<_>>());
    let _ = worker.provider.disconnect().await;
    let _ = std::fs::remove_dir_all(dir);
}

/// Flags are best effort: a server that refuses the combined FETCH still
/// gets synced, with every message unread.
#[tokio::test]
async fn refused_flags_do_not_fail_the_sync() {
    let mut on_server = messages(1..=2);
    on_server[0].seen = true;
    let mailbox: Shared = Arc::new(StdMutex::new(FakeMailbox {
        uid_validity: 7,
        messages: on_server,
        refuse: Some("UID FETCH 1:2 (UID FLAGS"),
        ..Default::default()
    }));
    let port = start_fake_imap(Arc::clone(&mailbox)).await;
    let store = harness_store();
    let dir = tempfile_dir();
    let worker = harness_worker(port, Arc::clone(&store), &dir);
    worker.provider.connect().await.unwrap();
    worker.initial_sync().await.unwrap();

    assert_eq!(
        fetch_items(&mailbox),
        vec![
            "(UID FLAGS RFC822.SIZE)",
            "(UID RFC822.SIZE)",
            "(UID BODY.PEEK[])",
        ]
    );
    assert_eq!(inbox_subjects(&store), vec!["Message 1", "Message 2"]);
    assert!(!inbox_message(&store, "Message 1").is_read);
    let _ = worker.provider.disconnect().await;
    let _ = std::fs::remove_dir_all(dir);
}

/// Flags are read before the bodies, so a message read elsewhere during the
/// download is stored unread. The next reconcile must still see that change,
/// also when it only asks for what changed since the last MODSEQ.
#[tokio::test]
async fn mail_read_elsewhere_during_its_download_is_corrected_by_reconcile() {
    for condstore in [true, false] {
        let mailbox: Shared = Arc::new(StdMutex::new(FakeMailbox {
            uid_validity: 7,
            messages: messages(1..=2),
            condstore,
            ..Default::default()
        }));
        let port = start_fake_imap(Arc::clone(&mailbox)).await;
        let store = harness_store();
        let dir = tempfile_dir();
        let worker = harness_worker(port, Arc::clone(&store), &dir);
        worker.provider.connect().await.unwrap();
        worker.initial_sync().await.unwrap();
        let inbox = inbox_folder(&store);
        // Records the MODSEQ that later passes start from.
        worker.reconcile_folder(&inbox).await.unwrap();

        {
            let mut mailbox = mailbox.lock().unwrap();
            mailbox.messages.extend(messages(3..=3));
            mailbox.read_during_download = Some(3);
        }
        worker.poll_new_messages().await.unwrap();
        assert!(!inbox_message(&store, "Message 3").is_read);

        // Too fresh to touch, and not forgotten because of that.
        worker.reconcile_folder(&inbox).await.unwrap();
        age_stored_messages(&store).await;
        worker.reconcile_folder(&inbox).await.unwrap();

        assert!(
            inbox_message(&store, "Message 3").is_read,
            "condstore {condstore}, commands: {:#?}",
            mailbox.lock().unwrap().commands
        );
        assert!(!inbox_message(&store, "Message 2").is_read);
        let _ = worker.provider.disconnect().await;
        let _ = std::fs::remove_dir_all(dir);
    }
}

fn threaded_message(uid: u32, headers: &str) -> FakeMessage {
    let mut raw = headers.as_bytes().to_vec();
    raw.extend(raw_message(uid, &format!("Message {uid}")));
    FakeMessage {
        uid,
        seen: false,
        raw,
    }
}

async fn execute_batch(store: &Arc<Store>, sql: &'static str) {
    store
        .with_write_async(move |conn| Ok(conn.execute_batch(sql)?))
        .await
        .unwrap();
}

/// One message of a batch cannot be stored: only that one fails, and its
/// reply must not land in a thread that only the lost message pointed to.
/// The retry stores it and joins the conversation.
#[tokio::test]
async fn a_message_that_cannot_be_stored_fails_alone_and_is_retried() {
    // 3 replies to 2, which replies to 1. 4 is unrelated.
    let mailbox: Shared = Arc::new(StdMutex::new(FakeMailbox {
        uid_validity: 7,
        messages: vec![
            threaded_message(1, ""),
            threaded_message(2, "In-Reply-To: <m1@fake.test>\r\n"),
            threaded_message(3, "In-Reply-To: <m2@fake.test>\r\n"),
            threaded_message(4, ""),
        ],
        ..Default::default()
    }));
    let port = start_fake_imap(Arc::clone(&mailbox)).await;
    let store = harness_store();
    execute_batch(
        &store,
        "CREATE TRIGGER fail_uid_2 BEFORE INSERT ON message_folders
         WHEN (SELECT remote_id FROM messages WHERE id = NEW.message_id) = '2'
         BEGIN SELECT RAISE(ABORT, 'injected store failure'); END;",
    )
    .await;
    let dir = tempfile_dir();
    let (message_tx, mut message_rx) = mpsc::unbounded_channel();
    let worker = harness_worker(port, Arc::clone(&store), &dir).with_message_tx(message_tx);
    worker.provider.connect().await.unwrap();
    worker.initial_sync().await.unwrap();

    let inbox = inbox_folder(&store);
    let thread_of = |subject: &str| {
        let id = inbox_message(&store, subject).id;
        store.get_message(&id).unwrap().unwrap().thread_id.unwrap()
    };
    assert_eq!(
        inbox_subjects(&store),
        vec!["Message 1", "Message 3", "Message 4"]
    );
    assert_eq!(thread_of("Message 1"), "<m1@fake.test>");
    assert_eq!(thread_of("Message 3"), "<m2@fake.test>");
    let failure = store
        .get_sync_failure("acct", &inbox.id, "2")
        .unwrap()
        .expect("the failure is recorded");
    assert!(failure.reason.contains("injected store failure"));
    let cursor = worker
        .stored_imap_folder_cursor_async(&inbox)
        .await
        .unwrap();
    assert_eq!(cursor.retry_uids, vec![2]);
    let mut announced = Vec::new();
    while let Ok(event) = message_rx.try_recv() {
        announced.push(event.message.remote_id);
    }
    assert_eq!(announced, vec!["1", "3", "4"]);

    execute_batch(&store, "DROP TRIGGER fail_uid_2").await;
    worker.poll_new_messages().await.unwrap();

    assert_eq!(inbox_subjects(&store).len(), 4);
    assert_eq!(thread_of("Message 2"), "<m1@fake.test>");
    assert_eq!(thread_of("Message 3"), "<m1@fake.test>");
    assert!(!store
        .has_sync_failures_for_folder("acct", &inbox.id)
        .unwrap());
    let _ = worker.provider.disconnect().await;
    let _ = std::fs::remove_dir_all(dir);
}

/// The commit itself fails: nothing is announced, and every message of the
/// batch is queued for retry instead of being skipped by the cursor.
#[tokio::test]
async fn a_failed_commit_queues_the_whole_batch_for_retry() {
    let mailbox: Shared = Arc::new(StdMutex::new(FakeMailbox {
        uid_validity: 7,
        messages: messages(1..=3),
        ..Default::default()
    }));
    let port = start_fake_imap(Arc::clone(&mailbox)).await;
    let store = harness_store();
    // A deferred foreign key is only checked by COMMIT.
    execute_batch(
        &store,
        "CREATE TABLE commit_guard (
             id TEXT REFERENCES accounts(id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TRIGGER fail_commit AFTER INSERT ON messages WHEN NEW.remote_id = '2'
         BEGIN INSERT INTO commit_guard VALUES ('no-such-account'); END;",
    )
    .await;
    let dir = tempfile_dir();
    let (message_tx, mut message_rx) = mpsc::unbounded_channel();
    let worker = harness_worker(port, Arc::clone(&store), &dir).with_message_tx(message_tx);
    worker.provider.connect().await.unwrap();
    worker.initial_sync().await.unwrap();

    let inbox = inbox_folder(&store);
    assert!(inbox_subjects(&store).is_empty());
    assert!(message_rx.try_recv().is_err());
    let cursor = worker
        .stored_imap_folder_cursor_async(&inbox)
        .await
        .unwrap();
    assert_eq!(cursor.retry_uids, vec![1, 2, 3]);

    execute_batch(&store, "DROP TRIGGER fail_commit").await;
    worker.poll_new_messages().await.unwrap();
    assert_eq!(inbox_subjects(&store).len(), 3);
    let _ = worker.provider.disconnect().await;
    let _ = std::fs::remove_dir_all(dir);
}

/// The connection drops in the FETCH that sizes new messages. async-imap
/// reports that as an empty result; it must not pass for "nothing to
/// download", or the cursor would move past mail that was never stored.
#[tokio::test]
async fn a_connection_dropped_while_sizing_does_not_skip_mail() {
    let (mailbox, store, worker, dir, inbox) = synced_harness(2).await;
    {
        let mut mailbox = mailbox.lock().unwrap();
        mailbox.messages.extend(messages(3..=3));
        mailbox.hang_up_on = Some("UID FETCH 3 (UID FLAGS");
    }

    let result = worker.sync_imap_folder_with_cursor(&inbox, None).await;

    assert!(result.is_err());
    let cursor = worker
        .stored_imap_folder_cursor_async(&inbox)
        .await
        .unwrap();
    assert_eq!(cursor.last_uid, Some(2));

    mailbox.lock().unwrap().hang_up_on = None;
    worker.poll_new_messages().await.unwrap();
    assert_eq!(
        inbox_subjects(&store),
        vec!["Message 1", "Message 2", "Message 3"]
    );
    let _ = worker.provider.disconnect().await;
    let _ = std::fs::remove_dir_all(dir);
}

/// `report.pdf` and HTML that shows `cid:logo`, with the logo itself or not.
fn message_showing_logo(uid: u32, with_logo: bool) -> FakeMessage {
    let mut raw = format!(
        "Message-ID: <m{uid}@fake.test>\r\n\
         From: Sender <sender@fake.test>\r\n\
         To: me@fake.test\r\n\
         Subject: Message {uid}\r\n\
         Date: Mon, 1 Jan 2024 10:00:00 +0000\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=b\r\n\
         \r\n\
         --b\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         \r\n\
         <p>Hi</p><img src=\"cid:logo\">\r\n\
         --b\r\n\
         Content-Type: application/pdf\r\n\
         Content-Disposition: attachment; filename=\"report.pdf\"\r\n\
         \r\n\
         pdf\r\n"
    );
    if with_logo {
        raw.push_str(
            "--b\r\n\
             Content-Type: image/png\r\n\
             Content-Disposition: inline; filename=\"logo.png\"\r\n\
             Content-ID: <logo>\r\n\
             \r\n\
             png\r\n",
        );
    }
    raw.push_str("--b--\r\n");
    FakeMessage {
        uid,
        seen: false,
        raw: raw.into_bytes(),
    }
}

/// Stored by an older version, both messages lack the row of an image they
/// show. Both are downloaded again, once: the second one quotes an image that
/// the server does not have either.
#[tokio::test]
async fn messages_lacking_an_inline_image_row_are_downloaded_again_once() {
    let mailbox: Shared = Arc::new(StdMutex::new(FakeMailbox {
        uid_validity: 7,
        messages: vec![
            message_showing_logo(1, true),
            message_showing_logo(2, false),
        ],
        ..Default::default()
    }));
    let port = start_fake_imap(Arc::clone(&mailbox)).await;
    let store = harness_store();
    let dir = tempfile_dir();
    let worker = harness_worker(port, Arc::clone(&store), &dir);
    worker.provider.connect().await.unwrap();
    worker.initial_sync().await.unwrap();
    let inbox = inbox_folder(&store);
    let downloads = || {
        let items = fetch_items(&mailbox);
        items.iter().filter(|i| i.contains("BODY.PEEK[]")).count()
    };
    let files = |uid: u32| -> Vec<String> {
        let subject = format!("Message {uid}");
        let id = inbox_message(&store, &subject).id;
        let mut names: Vec<String> = store
            .list_attachments_by_message(&id)
            .unwrap()
            .into_iter()
            .map(|attachment| attachment.filename)
            .collect();
        names.sort();
        names
    };
    let first_sync = downloads();
    worker.sync_uid_page(&inbox, &[1, 2], false).await.unwrap();
    assert_eq!(downloads(), first_sync, "nothing is missing yet");

    execute_batch(
        &store,
        "DELETE FROM attachments WHERE content_id IS NOT NULL;
         DELETE FROM attachment_checks;",
    )
    .await;
    assert_eq!(files(1), ["report.pdf"]);
    let ids = [1, 2].map(|uid| inbox_message(&store, &format!("Message {uid}")).id);

    for _ in 0..3 {
        worker.sync_uid_page(&inbox, &[1, 2], false).await.unwrap();
        assert_eq!(downloads(), first_sync + 1, "one more batch, once");
    }
    assert_eq!(files(1), ["logo.png", "report.pdf"]);
    assert_eq!(files(2), ["report.pdf"]);
    assert_eq!(
        ids,
        [1, 2].map(|uid| inbox_message(&store, &format!("Message {uid}")).id),
        "the messages keep their identity"
    );
    let _ = worker.provider.disconnect().await;
    let _ = std::fs::remove_dir_all(dir);
}
