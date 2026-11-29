//! The local listener: pairing, token checks, rate limits, audit.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use pebble_core::{new_id, now_timestamp};
use pebble_mcp::protocol::{BridgeRequest, BridgeResponse, ErrorCode};
use pebble_search::TantivySearch;
use pebble_store::Store;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::oneshot;
use tracing::{info, warn};

use super::{token_hash, tools, CHANGED_EVENT, PAIR_EVENT};
use crate::state::AppState;

/// Calls per client per minute.
const RATE_LIMIT: usize = 60;
/// How long a pairing request waits for the user.
const PAIR_TIMEOUT: Duration = Duration::from_secs(170);
/// Longest request line accepted.
const MAX_LINE: usize = 256 * 1024;
/// A request must arrive this quickly after connecting.
const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// Connections served at once; more are closed.
const MAX_CONNECTIONS: usize = 32;
/// Pairing requests waiting for the user at once.
const MAX_PENDING: usize = 3;
/// Pairing requests accepted per minute, from all clients together.
const PAIRS_PER_MINUTE: usize = 5;
/// After the user declines a client (or doesn't answer), its requests are
/// turned away this long instead of asking again.
const PAIR_COOLDOWN: Duration = Duration::from_secs(5 * 60);
/// An approved pairing the bridge never confirms (nor uses) within this
/// time is revoked: nobody holds its token.
const CONFIRM_DEADLINE: Duration = Duration::from_secs(120);
/// How long a start waits for the previous listener to let go of the
/// socket or pipe.
const LISTENER_WAIT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingPair {
    pub id: String,
    pub client: String,
    pub created_at: i64,
    /// The program that connected (normally Pebble's own bridge), when the
    /// system says. Unix only.
    pub program: Option<String>,
    /// The program that started it: usually the MCP client app.
    pub launcher: Option<String>,
}

struct Pending {
    info: PendingPair,
    reply: oneshot::Sender<BridgeResponse>,
}

#[derive(Default)]
struct Shared {
    pending: HashMap<String, Pending>,
    calls: HashMap<String, VecDeque<Instant>>,
    /// Client name → until when its pairing requests are turned away.
    cooldown: HashMap<String, Instant>,
    /// When recent pairing requests were accepted (global limit).
    pair_requests: VecDeque<Instant>,
    /// Token hash → (client id, when approved) for pairings the bridge
    /// hasn't confirmed yet.
    unconfirmed: HashMap<String, (String, Instant)>,
}

/// Whether a pairing request may go to the user now. Turns away a client
/// the user declined (or ignored) a moment ago, a second request from the
/// same client, and too many requests in all.
fn admit_pair(shared: &mut Shared, client: &str, now: Instant) -> Result<(), BridgeResponse> {
    shared.cooldown.retain(|_, until| *until > now);
    if let Some(until) = shared.cooldown.get(client) {
        let minutes = until.duration_since(now).as_secs().div_ceil(60).max(1);
        return Err(BridgeResponse::error(
            ErrorCode::RateLimited,
            format!(
                "The user declined or didn't answer this app's request in Pebble a moment ago. Pebble won't ask again for about {minutes} min."
            ),
        ));
    }
    // One open request per client name, and only a few in all.
    if shared.pending.values().any(|p| p.info.client == client) {
        return Err(BridgeResponse::error(
            ErrorCode::Pending,
            "A request from this client is already waiting for the user in Pebble.",
        ));
    }
    if shared.pending.len() >= MAX_PENDING {
        return Err(BridgeResponse::error(
            ErrorCode::Pending,
            "Pebble has other connection requests waiting. Try again later.",
        ));
    }
    while shared
        .pair_requests
        .front()
        .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60))
    {
        shared.pair_requests.pop_front();
    }
    if shared.pair_requests.len() >= PAIRS_PER_MINUTE {
        return Err(BridgeResponse::error(
            ErrorCode::RateLimited,
            "Too many connection requests to Pebble. Try again in a minute.",
        ));
    }
    shared.pair_requests.push_back(now);
    Ok(())
}

fn start_cooldown(client: &str, now: Instant) {
    if let Ok(mut shared) = shared().lock() {
        shared
            .cooldown
            .insert(client.to_string(), now + PAIR_COOLDOWN);
    }
}

/// A token the bridge confirmed it stored (or used): keep its pairing.
fn confirm_token(hash: &str) {
    if let Ok(mut shared) = shared().lock() {
        shared.unconfirmed.remove(hash);
    }
}

/// Revoke approved pairings nobody confirmed in time (the bridge couldn't
/// store the token, or went away), so no connection is left that nobody
/// holds.
fn sweep_unconfirmed(store: &Store, now: Instant) {
    let expired: Vec<String> = match shared().lock() {
        Ok(mut shared) => {
            let mut expired = Vec::new();
            shared.unconfirmed.retain(|_, (client_id, approved)| {
                let keep = now.duration_since(*approved) < CONFIRM_DEADLINE;
                if !keep {
                    expired.push(client_id.clone());
                }
                keep
            });
            expired
        }
        Err(_) => return,
    };
    for client_id in expired {
        if let Err(e) = store.revoke_mcp_client(&client_id, now_timestamp()) {
            warn!("MCP: couldn't revoke an unconfirmed connection: {e}");
        }
    }
}

fn shared() -> &'static Mutex<Shared> {
    static SHARED: OnceLock<Mutex<Shared>> = OnceLock::new();
    SHARED.get_or_init(|| Mutex::new(Shared::default()))
}

struct Running {
    #[cfg_attr(not(windows), allow(dead_code))]
    endpoint: String,
    stop: oneshot::Sender<()>,
}

/// Resolves when the most recent listener task has ended (its sender is
/// dropped then), so a quick off/on waits for it to let go of the socket
/// or pipe.
fn listener_done() -> &'static Mutex<Option<oneshot::Receiver<()>>> {
    static DONE: OnceLock<Mutex<Option<oneshot::Receiver<()>>>> = OnceLock::new();
    DONE.get_or_init(|| Mutex::new(None))
}

/// Starts run one at a time (they wait, so the state lock can't be held).
fn start_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

async fn wait_for(done: Option<oneshot::Receiver<()>>, budget: Duration) {
    if let Some(done) = done {
        let _ = tokio::time::timeout(budget, done).await;
    }
}

/// The socket file's identity, so a listener only removes the file it
/// created, never one a newer listener bound at the same path.
#[cfg(unix)]
fn socket_id(path: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path)
        .ok()
        .map(|m| (m.dev(), m.ino()))
}

#[cfg(unix)]
fn remove_socket_if_ours(path: &std::path::Path, ours: Option<(u64, u64)>) -> bool {
    if ours.is_some() && socket_id(path) == ours {
        std::fs::remove_file(path).is_ok()
    } else {
        false
    }
}

fn connections() -> &'static Arc<tokio::sync::Semaphore> {
    static CONNECTIONS: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    CONNECTIONS.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS)))
}

/// A client name safe to show: no control, bidi or zero-width characters,
/// whitespace collapsed, at most 60 characters.
pub fn clean_client_name(name: &str) -> String {
    let invisible = |c: char| {
        c.is_control()
            || matches!(c,
                '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
    };
    let cleaned: String = name
        .chars()
        .filter(|c| !invisible(*c))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let cleaned: String = cleaned.chars().take(60).collect();
    if cleaned.is_empty() {
        "MCP client".to_string()
    } else {
        cleaned
    }
}

fn running() -> &'static Mutex<Option<Running>> {
    static RUNNING: OnceLock<Mutex<Option<Running>>> = OnceLock::new();
    RUNNING.get_or_init(|| Mutex::new(None))
}

pub fn is_running() -> bool {
    running().lock().map(|r| r.is_some()).unwrap_or(false)
}

/// Open pairing requests, oldest first (the dialog answers them in order).
pub fn pending_pairs() -> Vec<PendingPair> {
    let mut list: Vec<PendingPair> = shared()
        .lock()
        .map(|s| s.pending.values().map(|p| p.info.clone()).collect())
        .unwrap_or_default();
    list.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
    list
}

/// The user's answer to a pairing request. Approving issues a token with
/// the given grants (already sanitised by the caller).
pub fn respond_to_pairing(
    store: &Store,
    id: &str,
    approve: bool,
    grants: &BTreeMap<String, String>,
) -> Result<(), String> {
    let pending = shared()
        .lock()
        .map_err(|_| "busy".to_string())?
        .pending
        .remove(id)
        .ok_or("This request is no longer waiting")?;
    sweep_unconfirmed(store, Instant::now());
    if !approve {
        start_cooldown(&pending.info.client, Instant::now());
        let _ = pending.reply.send(BridgeResponse::error(
            ErrorCode::Denied,
            "The user declined the connection",
        ));
        return Ok(());
    }
    // The client gave up (it quit, or the request timed out): don't keep a
    // connection nobody can use.
    if pending.reply.is_closed() {
        return Err("The app stopped waiting. Connect it again and approve the new request".into());
    }
    let token = super::new_token();
    let hash = token_hash(&token);
    let client_id = new_id();
    store
        .insert_mcp_client(
            &client_id,
            &pending.info.client,
            &hash,
            grants,
            now_timestamp(),
        )
        .map_err(|e| e.to_string())?;
    // Complete only once the bridge confirms it stored the token (or uses
    // it); otherwise a later sweep revokes it.
    if let Ok(mut shared) = shared().lock() {
        shared
            .unconfirmed
            .insert(hash.clone(), (client_id.clone(), Instant::now()));
    }
    if pending.reply.send(BridgeResponse::token(token)).is_err() {
        confirm_token(&hash);
        let _ = store.revoke_mcp_client(&client_id, now_timestamp());
        return Err("The app stopped waiting. Connect it again and approve the new request".into());
    }
    Ok(())
}

/// `Some(first)` when over the limit (`first` for the first refusal in the
/// window, which is the only one audited).
fn rate_limited(client_id: &str) -> Option<bool> {
    let Ok(mut shared) = shared().lock() else {
        return None;
    };
    let now = Instant::now();
    let calls = shared.calls.entry(client_id.to_string()).or_default();
    while calls
        .front()
        .is_some_and(|t| now.duration_since(*t) > Duration::from_secs(60))
    {
        calls.pop_front();
    }
    if calls.len() >= RATE_LIMIT {
        let first = calls.len() == RATE_LIMIT;
        if first {
            // Mark the window as reported (an extra entry; it expires too).
            calls.push_back(now);
        }
        return Some(first);
    }
    calls.push_back(now);
    None
}

/// Check the token and run the tool. Audit rows never hold arguments or
/// results, only the tool, the accounts, a count and the outcome.
pub fn handle_call(
    store: &Store,
    search: &TantivySearch,
    token: &str,
    tool: &str,
    args: serde_json::Value,
) -> BridgeResponse {
    let hash = token_hash(token);
    sweep_unconfirmed(store, Instant::now());
    let client = match store.mcp_client_by_token_hash(&hash) {
        Ok(Some(client)) => {
            confirm_token(&hash);
            client
        }
        Ok(None) => {
            return BridgeResponse::error(ErrorCode::Unauthorized, "Unknown or revoked connection")
        }
        Err(e) => return BridgeResponse::error(ErrorCode::Internal, e.to_string()),
    };
    let now = now_timestamp();
    // Unknown tool names are client input: don't store them as given.
    let tool_name = if pebble_mcp::protocol::Level::required_for(tool).is_some() {
        tool
    } else {
        "unknown"
    };
    let audit = |accounts: &[String], results: u32, outcome: &str| {
        if let Err(e) =
            store.insert_mcp_audit(&client.id, tool_name, accounts, results, outcome, now)
        {
            warn!("Failed to record MCP call: {e}");
        }
    };
    if let Some(first) = rate_limited(&client.id) {
        if first {
            audit(&[], 0, ErrorCode::RateLimited.as_str());
        }
        return BridgeResponse::error(
            ErrorCode::RateLimited,
            "Too many calls; Pebble allows 60 a minute per client. Wait a moment.",
        );
    }
    let _ = store.touch_mcp_client(&client.id, now);
    match tools::run(store, search, &client, tool, args) {
        Ok(result) => {
            audit(&result.accounts, result.results, "ok");
            BridgeResponse::ok(result.value)
        }
        Err((code, message)) => {
            audit(&[], 0, code.as_str());
            BridgeResponse::error(code, message)
        }
    }
}

/// The bridge stored the token from an approved pairing.
pub fn handle_confirm(store: &Store, token: &str) -> BridgeResponse {
    let hash = token_hash(token);
    match store.mcp_client_by_token_hash(&hash) {
        Ok(Some(_)) => {
            confirm_token(&hash);
            BridgeResponse::ok(serde_json::json!({}))
        }
        Ok(None) => BridgeResponse::error(ErrorCode::Unauthorized, "Unknown or revoked connection"),
        Err(e) => BridgeResponse::error(ErrorCode::Internal, e.to_string()),
    }
}

/// Who connected, for the pairing dialog: the connecting program and the
/// one that started it (the MCP client). Only a hint: same-user programs
/// can start the bridge from anywhere.
fn describe_peer(pid: Option<u32>) -> (Option<String>, Option<String>) {
    let Some(pid) = pid else {
        return (None, None);
    };
    let program = pebble_mcp::local::process_path(pid);
    let launcher = pebble_mcp::local::parent_pid(pid)
        .filter(|parent| *parent > 1)
        .and_then(pebble_mcp::local::process_path);
    (program, launcher)
}

async fn handle_pair(app: &AppHandle, client: String, peer_pid: Option<u32>) -> BridgeResponse {
    let client = clean_client_name(&client);
    if let Some(state) = app.try_state::<AppState>() {
        sweep_unconfirmed(&state.store, Instant::now());
    }
    let (tx, rx) = oneshot::channel();
    let (program, launcher) = describe_peer(peer_pid);
    let info = PendingPair {
        id: new_id(),
        client,
        created_at: now_timestamp(),
        program,
        launcher,
    };
    {
        let Ok(mut shared) = shared().lock() else {
            return BridgeResponse::error(ErrorCode::Internal, "busy");
        };
        if let Err(refused) = admit_pair(&mut shared, &info.client, Instant::now()) {
            return refused;
        }
        shared.pending.insert(
            info.id.clone(),
            Pending {
                info: info.clone(),
                reply: tx,
            },
        );
    }
    let _ = app.emit(PAIR_EVENT, &info);
    // Pebble may be hidden in the tray: show the window (without taking
    // focus from what the user is doing) and say so in a notification.
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
    }
    let labels = crate::commands::notifications::notification_labels();
    let body = crate::commands::notifications::fill(&labels.mcp_pair, &[("client", &info.client)]);
    if let Err(e) =
        crate::commands::notifications::show_desktop_notification(app, &labels.agent_title, &body)
    {
        warn!("MCP: couldn't show the pairing notification: {e}");
    }
    match tokio::time::timeout(PAIR_TIMEOUT, rx).await {
        Ok(Ok(response)) => {
            let _ = app.emit(CHANGED_EVENT, ());
            response
        }
        _ => {
            if let Ok(mut shared) = shared().lock() {
                shared.pending.remove(&info.id);
            }
            // Unanswered: don't ask again right away.
            start_cooldown(&info.client, Instant::now());
            let _ = app.emit(CHANGED_EVENT, ());
            BridgeResponse::error(
                ErrorCode::Pending,
                "Nobody answered the request in Pebble. Try again and approve it there.",
            )
        }
    }
}

async fn serve_connection<S: AsyncRead + AsyncWrite + Unpin>(
    app: AppHandle,
    stream: S,
    peer_pid: Option<u32>,
) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = BufReader::new(read).take(MAX_LINE as u64);
    let mut line = String::new();
    let read = tokio::time::timeout(READ_TIMEOUT, reader.read_line(&mut line)).await;
    let response = match read {
        Err(_) | Ok(Ok(0)) | Ok(Err(_)) => return,
        Ok(Ok(_)) => match serde_json::from_str::<BridgeRequest>(line.trim()) {
            Err(_) => BridgeResponse::error(ErrorCode::Invalid, "Unreadable request"),
            Ok(BridgeRequest::Pair { client }) => handle_pair(&app, client, peer_pid).await,
            Ok(BridgeRequest::Confirm { token }) => {
                let Some(state) = app.try_state::<AppState>() else {
                    return;
                };
                let store = Arc::clone(&state.store);
                tokio::task::spawn_blocking(move || handle_confirm(&store, &token))
                    .await
                    .unwrap_or_else(|_| BridgeResponse::error(ErrorCode::Internal, "Pebble failed"))
            }
            Ok(BridgeRequest::Call { token, tool, args }) => {
                let Some(state) = app.try_state::<AppState>() else {
                    return;
                };
                let store = Arc::clone(&state.store);
                let search = Arc::clone(&state.search);
                let changed_app = app.clone();
                let response = tokio::task::spawn_blocking(move || {
                    handle_call(&store, &search, &token, &tool, args)
                })
                .await
                .unwrap_or_else(|_| BridgeResponse::error(ErrorCode::Internal, "Pebble failed"));
                let _ = changed_app.emit(CHANGED_EVENT, ());
                response
            }
        },
    };
    let mut text = serde_json::to_string(&response).unwrap_or_else(|_| "{}".into());
    text.push('\n');
    let _ = write.write_all(text.as_bytes()).await;
    let _ = write.flush().await;
}

/// Serve one accepted connection if there is room; otherwise drop it.
fn accept<S>(app: &AppHandle, stream: S, peer_pid: Option<u32>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    match Arc::clone(connections()).try_acquire_owned() {
        Ok(permit) => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                serve_connection(app, stream, peer_pid).await;
                drop(permit);
            });
        }
        Err(_) => warn!("MCP: too many connections; one was closed"),
    }
}

/// Create one pipe instance that only this user (and SYSTEM) may open.
#[cfg(windows)]
fn create_pipe(
    endpoint: &str,
    first: bool,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    let mut options = tokio::net::windows::named_pipe::ServerOptions::new();
    options
        .first_pipe_instance(first)
        .reject_remote_clients(true);
    pebble_mcp::local::create_private_pipe(&options, endpoint)
}

/// Start listening (no-op when already running). Starts are serialized,
/// and a start first lets a listener that was just stopped finish, so a
/// quick off/on doesn't find the old socket or pipe still in use.
pub async fn start(app: AppHandle, endpoint: String) -> Result<(), String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static GENERATION: AtomicU64 = AtomicU64::new(1);
    let _serial = start_lock().lock().await;
    if is_running() {
        return Ok(());
    }
    let previous = listener_done().lock().ok().and_then(|mut done| done.take());
    wait_for(previous, LISTENER_WAIT).await;
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst);
    let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
    let (done_tx, done_rx) = oneshot::channel::<()>();

    // On Windows the first pipe instance is created here, so a pipe already
    // taken by another process fails the start instead of failing later.
    // Instances still serving the old listener's last calls can hold the
    // name for a moment, so retry briefly.
    #[cfg(windows)]
    let first_server = {
        let deadline = Instant::now() + LISTENER_WAIT;
        loop {
            match create_pipe(&endpoint, true) {
                Ok(server) => break server,
                Err(_) if Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Err(e) => return Err(format!("can't create the pipe ({e})")),
            }
        }
    };

    let mut slot = running().lock().map_err(|_| "busy".to_string())?;
    if slot.is_some() {
        return Ok(());
    }

    // Bound under the state lock, which an old listener also holds while
    // it removes its socket.
    #[cfg(unix)]
    let (listener, ours) = {
        use std::os::unix::fs::PermissionsExt;
        let path = std::path::Path::new(&endpoint);
        if let Some(parent) = path.parent() {
            pebble_mcp::local::prepare_socket_dir(parent)?;
        }
        if std::fs::symlink_metadata(path).is_ok() {
            // A socket left by a previous run.
            let _ = std::fs::remove_file(path);
        }
        let listener = tokio::net::UnixListener::bind(path).map_err(|e| e.to_string())?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
        (listener, socket_id(path))
    };

    *slot = Some(Running {
        endpoint: endpoint.clone(),
        stop: stop_tx,
    });
    drop(slot);
    if let Ok(mut done) = listener_done().lock() {
        *done = Some(done_rx);
    }
    info!("MCP: listening (generation {generation})");

    #[cfg(unix)]
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                accepted = listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        let pid = stream
                            .peer_cred()
                            .ok()
                            .and_then(|cred| cred.pid())
                            .and_then(|pid| u32::try_from(pid).ok());
                        accept(&app, stream, pid)
                    }
                    Err(e) => warn!("MCP: accept failed: {e}"),
                },
            }
        }
        drop(listener);
        // Remove the socket only if it is still the one bound here (a newer
        // listener may own the path now), under the state lock so a start
        // can't bind between the check and the removal.
        if let Ok(_state) = running().lock() {
            remove_socket_if_ours(std::path::Path::new(&endpoint), ours);
        }
        drop(done_tx);
    });

    #[cfg(windows)]
    tauri::async_runtime::spawn(async move {
        // Remote clients are rejected, and every instance only lets this
        // user (and SYSTEM) open it.
        let mut server = first_server;
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                connected = server.connect() => {
                    if let Err(e) = connected {
                        warn!("MCP: connect failed: {e}");
                    }
                }
            }
            let next = match create_pipe(&endpoint, false) {
                Ok(next) => next,
                Err(e) => {
                    warn!("MCP: can't create pipe: {e}");
                    if let Ok(mut slot) = running().lock() {
                        if slot.as_ref().is_some_and(|r| r.endpoint == endpoint) {
                            *slot = None;
                        }
                    }
                    break;
                }
            };
            let connected = std::mem::replace(&mut server, next);
            accept(&app, connected, None);
        }
        drop(server);
        drop(done_tx);
    });

    Ok(())
}

/// Stop listening and turn away pairing requests still open. The listener
/// task ends shortly after; the next [`start`] waits for it.
pub fn stop() {
    if let Ok(mut slot) = running().lock() {
        if let Some(running) = slot.take() {
            let _ = running.stop.send(());
            info!("MCP: stopped listening");
        }
    }
    if let Ok(mut shared) = shared().lock() {
        for (_, pending) in shared.pending.drain() {
            let _ = pending.reply.send(BridgeResponse::error(
                ErrorCode::Disabled,
                "MCP was turned off in Pebble",
            ));
        }
    }
}

#[cfg(test)]
mod tests;
