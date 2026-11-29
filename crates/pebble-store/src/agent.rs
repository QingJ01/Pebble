//! Follow-ups (thread watches) and the agent activity feed (#107, M2).

use pebble_core::{new_id, normalize_subject, Message, PebbleError, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::Store;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadWatch {
    pub id: String,
    pub account_id: String,
    pub thread_id: Option<String>,
    pub subject_key: String,
    /// Lower-case addresses whose reply we wait for; empty = anyone else.
    pub participants: Vec<String>,
    pub anchor_message_id: Option<String>,
    pub title: String,
    pub status: String,
    pub source: String,
    pub conversation_id: Option<String>,
    pub created_at: i64,
    pub deadline: Option<i64>,
    pub nudged_at: Option<i64>,
    pub matched_message_id: Option<String>,
    pub matched_at: Option<i64>,
    pub updated_at: i64,
    /// The message to open for this follow-up (filled by
    /// [`Store::watch_link_message`]; not stored).
    #[serde(default)]
    pub link_message_id: Option<String>,
}

/// What a new follow-up waits for.
#[derive(Debug, Clone, Default)]
pub struct NewThreadWatch {
    pub account_id: String,
    pub thread_id: Option<String>,
    pub subject: String,
    pub participants: Vec<String>,
    pub anchor_message_id: Option<String>,
    pub source: String,
    pub conversation_id: Option<String>,
    pub deadline: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEvent {
    pub id: String,
    pub kind: String,
    pub dedupe_key: String,
    pub account_id: Option<String>,
    pub message_id: Option<String>,
    pub thread_id: Option<String>,
    pub watch_id: Option<String>,
    pub conversation_id: Option<String>,
    pub payload: serde_json::Value,
    pub created_at: i64,
    pub read_at: Option<i64>,
    pub dismissed_at: Option<i64>,
    /// `pending` / `pushed` / `in_app`.
    pub push_state: String,
    pub pushed_at: Option<i64>,
    /// The user's answer, e.g. `{"action":"snooze","days":2,"at":…}`.
    pub resolution: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default)]
pub struct NewAgentEvent {
    pub kind: String,
    pub dedupe_key: String,
    pub account_id: Option<String>,
    pub message_id: Option<String>,
    pub thread_id: Option<String>,
    pub watch_id: Option<String>,
    pub conversation_id: Option<String>,
    pub payload: serde_json::Value,
    /// Ask for a desktop notification (`pending`); otherwise in the app only.
    pub push: bool,
}

/// Seconds a reply may predate its follow-up (server clock skew).
const WATCH_CLOCK_SKEW: i64 = 5 * 60;

/// Subject key used to match replies: normalised (Re:/Fwd: stripped) and
/// lower-cased.
pub fn subject_key(subject: &str) -> String {
    normalize_subject(subject).trim().to_lowercase()
}

const WATCH_COLUMNS: &str =
    "id, account_id, thread_id, subject_key, participants_json, anchor_message_id, \
     title, status, source, conversation_id, created_at, deadline, nudged_at, matched_message_id, \
     matched_at, updated_at";

fn row_to_watch(row: &rusqlite::Row) -> rusqlite::Result<ThreadWatch> {
    let participants_json: String = row.get(4)?;
    Ok(ThreadWatch {
        id: row.get(0)?,
        account_id: row.get(1)?,
        thread_id: row.get(2)?,
        subject_key: row.get(3)?,
        participants: serde_json::from_str(&participants_json).unwrap_or_default(),
        anchor_message_id: row.get(5)?,
        title: row.get(6)?,
        status: row.get(7)?,
        source: row.get(8)?,
        conversation_id: row.get(9)?,
        created_at: row.get(10)?,
        deadline: row.get(11)?,
        nudged_at: row.get(12)?,
        matched_message_id: row.get(13)?,
        matched_at: row.get(14)?,
        updated_at: row.get(15)?,
        link_message_id: None,
    })
}

const EVENT_COLUMNS: &str = "id, kind, dedupe_key, account_id, message_id, thread_id, watch_id, \
     conversation_id, payload_json, created_at, read_at, dismissed_at, push_state, pushed_at, resolution_json";

fn row_to_event(row: &rusqlite::Row) -> rusqlite::Result<AgentEvent> {
    let payload: String = row.get(8)?;
    Ok(AgentEvent {
        id: row.get(0)?,
        kind: row.get(1)?,
        dedupe_key: row.get(2)?,
        account_id: row.get(3)?,
        message_id: row.get(4)?,
        thread_id: row.get(5)?,
        watch_id: row.get(6)?,
        conversation_id: row.get(7)?,
        payload: serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null),
        created_at: row.get(9)?,
        read_at: row.get(10)?,
        dismissed_at: row.get(11)?,
        push_state: row.get(12)?,
        pushed_at: row.get(13)?,
        resolution: row
            .get::<_, Option<String>>(14)?
            .and_then(|json| serde_json::from_str(&json).ok()),
    })
}

/// Mail providers whose domain many unrelated people share: a reply from
/// "someone at the same domain" means nothing there.
fn is_shared_mail_domain(domain: &str) -> bool {
    const SHARED: &[&str] = &[
        "gmail.com",
        "googlemail.com",
        "outlook.com",
        "hotmail.com",
        "live.com",
        "msn.com",
        "yahoo.com",
        "ymail.com",
        "icloud.com",
        "me.com",
        "mac.com",
        "aol.com",
        "qq.com",
        "163.com",
        "126.com",
        "yeah.net",
        "foxmail.com",
        "sina.com",
        "sohu.com",
        "proton.me",
        "protonmail.com",
        "pm.me",
        "mail.ru",
        "zoho.com",
        "fastmail.com",
        "hey.com",
        "tutanota.com",
    ];
    // Country variants: gmx.de, yandex.ru, yahoo.co.jp, hotmail.co.uk, …
    const SHARED_FAMILIES: &[&str] = &["gmx", "yandex", "yahoo", "hotmail", "outlook", "live"];
    let domain = domain.trim().to_lowercase();
    SHARED.contains(&domain.as_str())
        || domain
            .split_once('.')
            .is_some_and(|(first, _)| SHARED_FAMILIES.contains(&first))
}

/// When a new follow-up starts counting replies.
#[derive(Debug, Clone, Copy, Default)]
pub struct WatchStart {
    /// When the mail goes out, for a scheduled send (default: now).
    pub sends_at: Option<i64>,
    /// Date of the message replied to (or followed): only mail strictly
    /// newer than it can be the answer.
    pub after_date: Option<i64>,
}

impl WatchStart {
    /// The follow-up's `created_at`: the send time, and late enough that
    /// the clock-skew allowance never reaches back to the replied-to mail.
    fn created_at(&self, now: i64) -> i64 {
        const MAX_AHEAD: i64 = 366 * 24 * 60 * 60;
        let mut start = self
            .sends_at
            .filter(|at| *at > now && *at <= now + MAX_AHEAD)
            .unwrap_or(now);
        if let Some(after) = self.after_date {
            start = start.max(after.min(now) + 1 + WATCH_CLOCK_SKEW);
        }
        start
    }
}

impl ThreadWatch {
    /// Mail dated before this is not an answer (allows a few minutes of
    /// clock skew between servers).
    fn replies_from(&self) -> i64 {
        self.created_at - WATCH_CLOCK_SKEW
    }

    /// Whether `message` (already known to be from someone else, and not
    /// automated) is the reply this watch waits for.
    pub fn matches(&self, message: &Message) -> bool {
        self.status == "active" && self.answers(message)
    }

    /// [`Self::matches`] without the status check.
    fn answers(&self, message: &Message) -> bool {
        if message.account_id != self.account_id {
            return false;
        }
        if self.anchor_message_id.as_deref() == Some(message.id.as_str()) {
            return false;
        }
        // Mail older than the follow-up (a late sync, an earlier message
        // in the thread, the mail being replied to) is not its answer.
        if message.date < self.replies_from() {
            return false;
        }
        if let (Some(watched), Some(thread)) = (&self.thread_id, &message.thread_id) {
            // In the thread, anyone but the user answers it (mail to
            // team@ or support@ is answered by a person's own address).
            // Two known threads that differ are different conversations,
            // whatever their subjects.
            return watched == thread;
        }
        // Subject matching (sent mail not threaded yet) needs the people we
        // wait for, or someone at their (own, not a free-mail) domain;
        // "Weekly sync" from anyone else is another conversation.
        let from = message.from_address.trim().to_lowercase();
        let domain = |address: &str| address.rsplit_once('@').map(|(_, d)| d.to_string());
        let from_ok = self.participants.contains(&from)
            || domain(&from)
                .filter(|d| !is_shared_mail_domain(d))
                .is_some_and(|d| {
                    self.participants
                        .iter()
                        .any(|p| domain(p).as_deref() == Some(d.as_str()))
                });
        !self.participants.is_empty()
            && !self.subject_key.is_empty()
            && from_ok
            && subject_key(&message.subject) == self.subject_key
    }
}

impl Store {
    pub fn create_thread_watch(&self, input: &NewThreadWatch, now: i64) -> Result<ThreadWatch> {
        self.create_thread_watch_starting(input, now, WatchStart::default())
    }

    /// [`Self::create_thread_watch`] for mail sent later (a scheduled send)
    /// or replying to a message: replies count from `start`.
    pub fn create_thread_watch_starting(
        &self,
        input: &NewThreadWatch,
        now: i64,
        start: WatchStart,
    ) -> Result<ThreadWatch> {
        if input.thread_id.is_none() && subject_key(&input.subject).is_empty() {
            return Err(PebbleError::Validation(
                "A follow-up needs a thread or a subject".into(),
            ));
        }
        let participants: Vec<String> = input
            .participants
            .iter()
            .map(|p| p.trim().to_lowercase())
            .filter(|p| p.contains('@'))
            .collect();
        let anchor = input.anchor_message_id.clone();
        let watch = ThreadWatch {
            id: new_id(),
            account_id: input.account_id.clone(),
            thread_id: input.thread_id.clone(),
            subject_key: subject_key(&input.subject),
            participants,
            anchor_message_id: input.anchor_message_id.clone(),
            title: normalize_subject(&input.subject).trim().to_string(),
            status: "active".into(),
            source: if input.source.is_empty() {
                "ui".into()
            } else {
                input.source.clone()
            },
            conversation_id: input.conversation_id.clone(),
            created_at: start.created_at(now),
            deadline: input.deadline,
            nudged_at: None,
            matched_message_id: None,
            matched_at: None,
            updated_at: now,
            link_message_id: None,
        };
        self.with_write(|conn| {
            // Re-sending the same outgoing mail replaces its follow-up.
            if let Some(anchor) = &anchor {
                conn.execute(
                    "UPDATE thread_watches SET status = 'cancelled', updated_at = ?2
                     WHERE anchor_message_id = ?1 AND status IN ('active', 'paused')",
                    params![anchor, now],
                )?;
            }
            // One active follow-up per thread: replace the previous one.
            if let Some(thread_id) = &watch.thread_id {
                conn.execute(
                    "UPDATE thread_watches SET status = 'cancelled', updated_at = ?3
                     WHERE account_id = ?1 AND thread_id = ?2 AND status IN ('active', 'paused')",
                    params![watch.account_id, thread_id, now],
                )?;
            }
            conn.execute(
                &format!("INSERT INTO thread_watches ({WATCH_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)"),
                params![
                    watch.id,
                    watch.account_id,
                    watch.thread_id,
                    watch.subject_key,
                    serde_json::to_string(&watch.participants).unwrap_or_else(|_| "[]".into()),
                    watch.anchor_message_id,
                    watch.title,
                    watch.status,
                    watch.source,
                    watch.conversation_id,
                    watch.created_at,
                    watch.deadline,
                    watch.nudged_at,
                    watch.matched_message_id,
                    watch.matched_at,
                    watch.updated_at
                ],
            )?;
            Ok(())
        })?;
        Ok(watch)
    }

    pub fn get_thread_watch(&self, id: &str) -> Result<Option<ThreadWatch>> {
        self.with_read(|conn| {
            Ok(conn
                .query_row(
                    &format!("SELECT {WATCH_COLUMNS} FROM thread_watches WHERE id = ?1"),
                    params![id],
                    row_to_watch,
                )
                .optional()?)
        })
    }

    /// Watches that are active or paused, newest first, plus recently
    /// finished ones (`finished_since`).
    pub fn list_thread_watches(&self, finished_since: i64) -> Result<Vec<ThreadWatch>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {WATCH_COLUMNS} FROM thread_watches
                 WHERE status IN ('active', 'paused') OR updated_at >= ?1
                 ORDER BY CASE status WHEN 'active' THEN 0 WHEN 'paused' THEN 1 ELSE 2 END, created_at DESC
                 LIMIT 200"
            ))?;
            let rows = stmt
                .query_map(params![finished_since], row_to_watch)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    pub fn active_thread_watches(&self, account_id: &str) -> Result<Vec<ThreadWatch>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT {WATCH_COLUMNS} FROM thread_watches WHERE account_id = ?1 AND status = 'active'"
            ))?;
            let rows = stmt
                .query_map(params![account_id], row_to_watch)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    /// The active watch thread for `thread_id`, if any.
    pub fn watch_for_thread(
        &self,
        account_id: &str,
        thread_id: &str,
    ) -> Result<Option<ThreadWatch>> {
        self.with_read(|conn| {
            Ok(conn
                .query_row(
                    &format!(
                        "SELECT {WATCH_COLUMNS} FROM thread_watches
                         WHERE account_id = ?1 AND thread_id = ?2 AND status IN ('active', 'paused')
                         ORDER BY created_at DESC LIMIT 1"
                    ),
                    params![account_id, thread_id],
                    row_to_watch,
                )
                .optional()?)
        })
    }

    /// Change status (`active` / `paused` / `cancelled`) or deadline.
    pub fn update_thread_watch(
        &self,
        id: &str,
        status: Option<&str>,
        deadline: Option<Option<i64>>,
        now: i64,
    ) -> Result<Option<ThreadWatch>> {
        if let Some(status) = status {
            if !matches!(status, "active" | "paused" | "cancelled") {
                return Err(PebbleError::Validation(format!(
                    "Unknown follow-up status: {status}"
                )));
            }
        }
        self.with_write(|conn| {
            if let Some(status) = status {
                conn.execute(
                    "UPDATE thread_watches SET status = ?2, updated_at = ?3
                     WHERE id = ?1 AND status IN ('active', 'paused')",
                    params![id, status, now],
                )?;
            }
            if let Some(deadline) = deadline {
                conn.execute(
                    "UPDATE thread_watches SET deadline = ?2, nudged_at = NULL, updated_at = ?3
                     WHERE id = ?1 AND status IN ('active', 'paused')",
                    params![id, deadline, now],
                )?;
            }
            Ok(())
        })?;
        self.get_thread_watch(id)
    }

    /// Record the reply that satisfied a watch. Returns `false` if it was
    /// no longer active (already matched elsewhere).
    pub fn complete_thread_watch(&self, id: &str, message_id: &str, now: i64) -> Result<bool> {
        self.with_write(|conn| {
            Ok(conn.execute(
                "UPDATE thread_watches
                 SET status = 'done', matched_message_id = ?2, matched_at = ?3, updated_at = ?3
                 WHERE id = ?1 AND status = 'active'",
                params![id, message_id, now],
            )? == 1)
        })
    }

    /// Replies to `watch` already in the store, oldest first: messages in
    /// its thread (or, before the sent mail is threaded, with its subject
    /// from the people it waits for), newer than the follow-up, from
    /// someone other than the account, not auto-replies. Catches replies
    /// that arrived while the watch was paused, were filed away, or synced
    /// without notifying. The caller drops bot senders.
    pub fn stored_replies_for_watch(&self, watch: &ThreadWatch) -> Result<Vec<Message>> {
        let thread_id = self.fill_watch_thread(watch)?;
        let ids: Vec<String> = self.with_read(|conn| {
            let thread_filter = if thread_id.is_some() {
                "AND m.thread_id = ?2"
            } else {
                // Not threaded yet: candidates by date, matched below.
                "AND ?2 IS NULL"
            };
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT m.id FROM messages m
                 LEFT JOIN message_signals s ON s.message_id = m.id
                 WHERE m.account_id = ?1 {thread_filter} AND m.date >= ?3
                   AND m.is_deleted = 0 AND m.is_draft = 0
                   AND lower(trim(m.from_address)) <>
                       (SELECT lower(trim(email)) FROM accounts WHERE id = ?1)
                   AND (s.bits IS NULL OR (s.bits & 1) = 0)
                 ORDER BY m.date LIMIT 500"
            ))?;
            let rows = stmt
                .query_map(
                    params![watch.account_id, thread_id, watch.replies_from()],
                    |row| row.get(0),
                )?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            Ok(rows)
        })?;
        let watch = ThreadWatch {
            thread_id,
            ..watch.clone()
        };
        let mut messages: Vec<Message> = self
            .get_messages_batch(&ids)?
            .into_iter()
            .filter(|m| watch.answers(m))
            .collect();
        messages.sort_by_key(|m| m.date);
        Ok(messages)
    }

    /// The thread a follow-up waits in. Mail followed while sending has no
    /// thread yet: once its sent copy (or the message it was created from)
    /// is threaded, the watch takes that thread, so replies are found by
    /// thread from then on (also after a pause).
    pub fn fill_watch_thread(&self, watch: &ThreadWatch) -> Result<Option<String>> {
        if watch.thread_id.is_some() {
            return Ok(watch.thread_id.clone());
        }
        let anchor = watch
            .anchor_message_id
            .as_deref()
            .filter(|a| !a.starts_with("send:"));
        let thread = match anchor {
            Some(anchor) => self.get_message(anchor)?.and_then(|m| m.thread_id),
            None => match self.sent_copy_for_watch(watch)? {
                Some(id) => self.get_message(&id)?.and_then(|m| m.thread_id),
                None => None,
            },
        };
        if let Some(thread) = &thread {
            self.with_write(|conn| {
                conn.execute(
                    "UPDATE thread_watches SET thread_id = ?2 WHERE id = ?1 AND thread_id IS NULL",
                    params![watch.id, thread],
                )?;
                Ok(())
            })?;
        }
        Ok(thread)
    }

    /// Active watches past their deadline that have not been nudged yet.
    pub fn overdue_thread_watches(&self, now: i64) -> Result<Vec<ThreadWatch>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {WATCH_COLUMNS} FROM thread_watches
                 WHERE status = 'active' AND deadline IS NOT NULL AND deadline <= ?1 AND nudged_at IS NULL
                 ORDER BY deadline"
            ))?;
            let rows = stmt
                .query_map(params![now], row_to_watch)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    /// Claim the overdue nudge for `watch`: only while it is still active,
    /// not nudged, and its deadline is still `deadline` (the user may have
    /// extended it or a reply completed it meanwhile). `true` when claimed.
    pub fn claim_thread_watch_nudge(&self, id: &str, deadline: i64, now: i64) -> Result<bool> {
        self.with_write(|conn| {
            Ok(conn.execute(
                "UPDATE thread_watches SET nudged_at = ?3, updated_at = ?3
                 WHERE id = ?1 AND status = 'active' AND nudged_at IS NULL AND deadline = ?2",
                params![id, deadline, now],
            )? == 1)
        })
    }

    /// Delete finished (done / cancelled) follow-ups last changed before
    /// `before`.
    pub fn prune_thread_watches(&self, before: i64) -> Result<usize> {
        self.with_write(|conn| {
            Ok(conn.execute(
                "DELETE FROM thread_watches WHERE status IN ('done', 'cancelled') AND updated_at < ?1",
                params![before],
            )?)
        })
    }

    /// Insert an event unless one with the same `dedupe_key` exists.
    /// Returns the new event, or `None` for a duplicate.
    pub fn insert_agent_event(
        &self,
        input: &NewAgentEvent,
        now: i64,
    ) -> Result<Option<AgentEvent>> {
        let event = AgentEvent {
            id: new_id(),
            kind: input.kind.clone(),
            dedupe_key: input.dedupe_key.clone(),
            account_id: input.account_id.clone(),
            message_id: input.message_id.clone(),
            thread_id: input.thread_id.clone(),
            watch_id: input.watch_id.clone(),
            conversation_id: input.conversation_id.clone(),
            payload: input.payload.clone(),
            created_at: now,
            read_at: None,
            dismissed_at: None,
            push_state: if input.push {
                "pending".into()
            } else {
                "in_app".into()
            },
            pushed_at: None,
            resolution: None,
        };
        let inserted = self.with_write(|conn| {
            Ok(conn.execute(
                &format!(
                    "INSERT OR IGNORE INTO agent_events ({EVENT_COLUMNS})
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, NULL, ?11, NULL, NULL)"
                ),
                params![
                    event.id,
                    event.kind,
                    event.dedupe_key,
                    event.account_id,
                    event.message_id,
                    event.thread_id,
                    event.watch_id,
                    event.conversation_id,
                    serde_json::to_string(&event.payload).unwrap_or_else(|_| "{}".into()),
                    event.created_at,
                    event.push_state
                ],
            )? == 1)
        })?;
        Ok(inserted.then_some(event))
    }

    pub fn agent_event_exists(&self, dedupe_key: &str) -> Result<bool> {
        self.with_read(|conn| {
            Ok(conn
                .prepare_cached("SELECT 1 FROM agent_events WHERE dedupe_key = ?1")?
                .exists(params![dedupe_key])?)
        })
    }

    /// Feed entries, newest first, skipping dismissed ones.
    pub fn list_agent_events(&self, limit: u32, before: Option<i64>) -> Result<Vec<AgentEvent>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {EVENT_COLUMNS} FROM agent_events
                 WHERE dismissed_at IS NULL AND created_at < ?2
                 ORDER BY created_at DESC LIMIT ?1"
            ))?;
            let rows = stmt
                .query_map(
                    params![limit.min(500), before.unwrap_or(i64::MAX)],
                    row_to_event,
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    pub fn count_unread_agent_events(&self) -> Result<u32> {
        self.with_read(|conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM agent_events WHERE read_at IS NULL AND dismissed_at IS NULL",
                [],
                |row| row.get(0),
            )?;
            Ok(count.clamp(0, u32::MAX as i64) as u32)
        })
    }

    /// Mark events created up to `up_to` (the newest one the user saw)
    /// as read; later ones stay unread.
    pub fn mark_agent_events_read(&self, up_to: i64, now: i64) -> Result<usize> {
        self.with_write(|conn| {
            Ok(conn.execute(
                "UPDATE agent_events SET read_at = ?1 WHERE read_at IS NULL AND created_at <= ?2",
                params![now, up_to],
            )?)
        })
    }

    pub fn dismiss_agent_event(&self, id: &str, now: i64) -> Result<()> {
        self.with_write(|conn| {
            conn.execute(
                "UPDATE agent_events SET dismissed_at = ?2, read_at = COALESCE(read_at, ?2),
                     push_state = CASE WHEN push_state = 'pending' THEN 'in_app' ELSE push_state END
                 WHERE id = ?1",
                params![id, now],
            )?;
            Ok(())
        })
    }

    /// Inbox messages from others, received in `[since, until]`, that are
    /// the latest message of their thread (nobody, including the user,
    /// has written since). Newest first. The caller decides whether each
    /// one actually asks for a reply.
    pub fn awaiting_reply_candidates(
        &self,
        account_id: &str,
        account_email: &str,
        since: i64,
        until: i64,
        limit: u32,
    ) -> Result<Vec<String>> {
        let email = account_email.trim().to_lowercase();
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT m.id FROM messages m
                 WHERE m.account_id = ?1 AND m.is_deleted = 0 AND m.is_draft = 0
                   AND m.date >= ?3 AND m.date <= ?4
                   AND lower(trim(m.from_address)) <> ?2
                   AND EXISTS (
                       SELECT 1 FROM message_folders mf JOIN folders f ON f.id = mf.folder_id
                       WHERE mf.message_id = m.id AND f.role = 'inbox')
                   AND (m.thread_id IS NULL OR NOT EXISTS (
                       SELECT 1 FROM messages later
                       WHERE later.thread_id = m.thread_id AND later.account_id = m.account_id
                         AND later.is_deleted = 0
                         AND later.is_draft = 0 AND later.id <> m.id
                         AND (later.date > m.date OR (later.date = m.date AND later.id > m.id))))
                 ORDER BY m.date DESC LIMIT ?5",
            )?;
            let ids = stmt
                .query_map(
                    params![account_id, email, since, until, limit.min(500)],
                    |row| row.get(0),
                )?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            Ok(ids)
        })
    }

    /// Whether the mail no longer waits for the user: anyone (the user
    /// included) wrote in its thread after it (by date), or it left the
    /// inbox (archived, moved, deleted).
    pub fn message_answered_or_gone(&self, message_id: &str) -> Result<bool> {
        self.with_read(|conn| {
            let row: Option<(String, Option<String>, i64, i64)> = conn
                .query_row(
                    "SELECT account_id, thread_id, date, is_deleted FROM messages WHERE id = ?1",
                    params![message_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((account_id, thread_id, date, deleted)) = row else {
                return Ok(true);
            };
            if deleted != 0 {
                return Ok(true);
            }
            let in_inbox = conn
                .prepare_cached(
                    "SELECT 1 FROM message_folders mf JOIN folders f ON f.id = mf.folder_id
                     WHERE mf.message_id = ?1 AND f.role = 'inbox' LIMIT 1",
                )?
                .exists(params![message_id])?;
            if !in_inbox {
                return Ok(true);
            }
            let Some(thread_id) = thread_id else {
                return Ok(false);
            };
            Ok(conn
                .prepare_cached(
                    "SELECT 1 FROM messages WHERE thread_id = ?1 AND account_id = ?4 AND id <> ?2
                       AND is_deleted = 0 AND is_draft = 0 AND date > ?3 LIMIT 1",
                )?
                .exists(params![thread_id, message_id, date, account_id])?)
        })
    }

    /// Whether `address` wrote in the thread of `message_id` after it, or
    /// the message is gone (the user handled a deadline by replying).
    pub fn replied_by_after(&self, message_id: &str, address: &str) -> Result<bool> {
        self.with_read(|conn| {
            let row: Option<(String, Option<String>, i64, i64)> = conn
                .query_row(
                    "SELECT account_id, thread_id, date, is_deleted FROM messages WHERE id = ?1",
                    params![message_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((account_id, thread_id, date, deleted)) = row else {
                return Ok(true);
            };
            if deleted != 0 {
                return Ok(true);
            }
            let Some(thread_id) = thread_id else {
                return Ok(false);
            };
            Ok(conn
                .prepare_cached(
                    "SELECT 1 FROM messages WHERE thread_id = ?1 AND account_id = ?5 AND id <> ?2
                       AND is_deleted = 0 AND is_draft = 0 AND date > ?3
                       AND lower(trim(from_address)) = lower(trim(?4))
                     LIMIT 1",
                )?
                .exists(params![thread_id, message_id, date, address, account_id])?)
        })
    }

    /// The message to open for a follow-up: the reply that answered it, the
    /// message it was created from, the newest message of its thread, or
    /// (for mail followed while sending) the account's sent copy with the
    /// same subject to the same people.
    pub fn watch_link_message(&self, watch: &ThreadWatch) -> Result<Option<String>> {
        if let Some(reply) = &watch.matched_message_id {
            return Ok(Some(reply.clone()));
        }
        if let Some(anchor) = watch
            .anchor_message_id
            .as_deref()
            .filter(|a| !a.starts_with("send:"))
        {
            if self.get_message(anchor)?.is_some_and(|m| !m.is_deleted) {
                return Ok(Some(anchor.to_string()));
            }
        }
        if let Some(thread_id) = &watch.thread_id {
            let newest: Option<String> = self.with_read(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT id FROM messages WHERE thread_id = ?1 AND account_id = ?2
                           AND is_deleted = 0 AND is_draft = 0 ORDER BY date DESC LIMIT 1",
                        params![thread_id, watch.account_id],
                        |row| row.get(0),
                    )
                    .optional()?)
            })?;
            if newest.is_some() {
                return Ok(newest);
            }
        }
        self.sent_copy_for_watch(watch)
    }

    /// The account's sent copy of mail followed while sending: same
    /// subject, to the people it waits for, sent around or after the
    /// follow-up started. Newest first.
    fn sent_copy_for_watch(&self, watch: &ThreadWatch) -> Result<Option<String>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT m.id, m.subject, m.to_list, m.cc_list FROM messages m
                 JOIN accounts a ON a.id = m.account_id
                 WHERE m.account_id = ?1 AND m.is_deleted = 0 AND m.is_draft = 0
                   AND lower(trim(m.from_address)) = lower(trim(a.email))
                   AND m.date >= ?2
                 ORDER BY m.date DESC LIMIT 200",
            )?;
            let rows = stmt.query_map(
                params![watch.account_id, watch.created_at - 24 * 60 * 60],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )?;
            for row in rows {
                let (id, subject, to, cc) = row?;
                if subject_key(&subject) != watch.subject_key {
                    continue;
                }
                let recipients = format!("{to}{cc}").to_lowercase();
                if watch.participants.is_empty()
                    || watch
                        .participants
                        .iter()
                        .any(|p| recipients.contains(p.as_str()))
                {
                    return Ok(Some(id));
                }
            }
            Ok(None)
        })
    }

    /// Unread messages that notified (tier interrupt) since `since`, newest first.
    pub fn list_unread_interrupts(&self, since: i64, limit: u32) -> Result<Vec<String>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT l.message_id FROM notification_log l JOIN messages m ON m.id = l.message_id
                 WHERE l.tier = 'interrupt' AND l.created_at >= ?1 AND m.is_read = 0 AND m.is_deleted = 0
                 ORDER BY m.date DESC LIMIT ?2",
            )?;
            let ids = stmt
                .query_map(params![since, limit.min(50)], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            Ok(ids)
        })
    }

    /// Inbox messages of `account_ids` received since `since`, newest first.
    pub fn recent_inbox_messages(
        &self,
        account_ids: &[String],
        since: i64,
        unread_only: bool,
        limit: u32,
    ) -> Result<Vec<String>> {
        if account_ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = (0..account_ids.len())
            .map(|i| format!("?{}", i + 4))
            .collect::<Vec<_>>()
            .join(", ");
        self.with_read(|conn| {
            let sql = format!(
                "SELECT m.id FROM messages m
                 WHERE m.is_deleted = 0 AND m.is_draft = 0 AND m.date >= ?1
                   AND (?2 = 0 OR m.is_read = 0)
                   AND EXISTS (SELECT 1 FROM message_folders mf JOIN folders f ON f.id = mf.folder_id
                               WHERE mf.message_id = m.id AND f.role = 'inbox')
                   AND m.account_id IN ({placeholders})
                 ORDER BY m.date DESC LIMIT ?3"
            );
            let mut stmt = conn.prepare(&sql)?;
            let mut values: Vec<rusqlite::types::Value> = vec![
                since.into(),
                (unread_only as i64).into(),
                (limit.min(100) as i64).into(),
            ];
            values.extend(account_ids.iter().map(|id| rusqlite::types::Value::from(id.clone())));
            let ids = stmt
                .query_map(rusqlite::params_from_iter(values), |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            Ok(ids)
        })
    }

    /// Messages that notified (tier interrupt) since `since` and are still unread.
    pub fn count_unread_interrupts(&self, since: i64) -> Result<u32> {
        self.with_read(|conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM notification_log l JOIN messages m ON m.id = l.message_id
                 WHERE l.tier = 'interrupt' AND l.created_at >= ?1 AND m.is_read = 0 AND m.is_deleted = 0",
                params![since],
                |row| row.get(0),
            )?;
            Ok(count.clamp(0, u32::MAX as i64) as u32)
        })
    }

    /// Active / paused follow-ups waiting for a reply, oldest first.
    pub fn open_thread_watches(&self) -> Result<Vec<ThreadWatch>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {WATCH_COLUMNS} FROM thread_watches WHERE status IN ('active', 'paused')
                 ORDER BY created_at"
            ))?;
            let rows = stmt
                .query_map([], row_to_watch)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    /// Cancel follow-ups created for an outgoing send (`anchor`), e.g. when
    /// the send is undone.
    pub fn cancel_thread_watches_by_anchor(&self, anchor: &str, now: i64) -> Result<usize> {
        self.with_write(|conn| {
            Ok(conn.execute(
                "UPDATE thread_watches SET status = 'cancelled', updated_at = ?2
                 WHERE anchor_message_id = ?1 AND status IN ('active', 'paused')",
                params![anchor, now],
            )?)
        })
    }

    /// Events waiting for a desktop notification, oldest first.
    pub fn pending_agent_pushes(&self) -> Result<Vec<AgentEvent>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {EVENT_COLUMNS} FROM agent_events
                 WHERE push_state = 'pending' AND dismissed_at IS NULL ORDER BY created_at"
            ))?;
            let rows = stmt
                .query_map([], row_to_event)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    /// Mark events still waiting for a desktop notification as pushed
    /// (with `now`) or as in-app only. Events resolved or dismissed
    /// meanwhile are left alone. Returns the ids that changed: only those
    /// may be shown.
    pub fn set_agent_push_state(
        &self,
        ids: &[String],
        pushed: bool,
        now: i64,
    ) -> Result<Vec<String>> {
        self.with_write(|conn| {
            let mut stmt = conn.prepare_cached(
                "UPDATE agent_events SET push_state = ?2, pushed_at = ?3
                 WHERE id = ?1 AND push_state = 'pending' AND dismissed_at IS NULL
                   AND resolution_json IS NULL",
            )?;
            let mut changed = Vec::new();
            for id in ids {
                let rows = if pushed {
                    stmt.execute(params![id, "pushed", now])?
                } else {
                    stmt.execute(params![id, "in_app", Option::<i64>::None])?
                };
                if rows == 1 {
                    changed.push(id.clone());
                }
            }
            Ok(changed)
        })
    }

    /// Distinct desktop notifications sent since `since` (events pushed
    /// together count once) and the time of the latest.
    pub fn agent_push_stats(&self, since: i64) -> Result<(u32, Option<i64>)> {
        self.with_read(|conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(DISTINCT pushed_at) FROM agent_events WHERE pushed_at >= ?1",
                params![since],
                |row| row.get(0),
            )?;
            let last: Option<i64> =
                conn.query_row("SELECT MAX(pushed_at) FROM agent_events", [], |row| {
                    row.get(0)
                })?;
            Ok((count.clamp(0, u32::MAX as i64) as u32, last))
        })
    }

    pub fn get_agent_event(&self, id: &str) -> Result<Option<AgentEvent>> {
        self.with_read(|conn| {
            Ok(conn
                .query_row(
                    &format!("SELECT {EVENT_COLUMNS} FROM agent_events WHERE id = ?1"),
                    params![id],
                    row_to_event,
                )
                .optional()?)
        })
    }

    /// Events of `kind` the user hasn't answered (nor dismissed), oldest
    /// first; with `message_id`, only those about that message.
    pub fn open_agent_events(
        &self,
        kind: &str,
        message_id: Option<&str>,
    ) -> Result<Vec<AgentEvent>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT {EVENT_COLUMNS} FROM agent_events
                 WHERE kind = ?1 AND resolution_json IS NULL AND dismissed_at IS NULL
                   AND (?2 IS NULL OR message_id = ?2)
                 ORDER BY created_at"
            ))?;
            let rows = stmt
                .query_map(params![kind, message_id], row_to_event)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    /// Events of `kind` the user answered with `action` (e.g.
    /// `awaiting_reply` / `later`), oldest first.
    pub fn agent_events_resolved_as(&self, kind: &str, action: &str) -> Result<Vec<AgentEvent>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT {EVENT_COLUMNS} FROM agent_events
                 WHERE kind = ?1 AND resolution_json IS NOT NULL AND dismissed_at IS NULL
                   AND json_extract(resolution_json, '$.action') = ?2
                 ORDER BY created_at"
            ))?;
            let rows = stmt
                .query_map(params![kind, action], row_to_event)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    /// Replace an event's payload (e.g. a summary added later).
    pub fn set_agent_event_payload(&self, id: &str, payload: &serde_json::Value) -> Result<bool> {
        let json =
            serde_json::to_string(payload).map_err(|e| PebbleError::Internal(e.to_string()))?;
        self.with_write(|conn| {
            Ok(conn.execute(
                "UPDATE agent_events SET payload_json = ?2 WHERE id = ?1",
                params![id, json],
            )? == 1)
        })
    }

    /// Record the user's answer to an event (and mark it read).
    pub fn resolve_agent_event(
        &self,
        id: &str,
        resolution: &serde_json::Value,
        now: i64,
    ) -> Result<Option<AgentEvent>> {
        let json =
            serde_json::to_string(resolution).map_err(|e| PebbleError::Internal(e.to_string()))?;
        self.with_write(|conn| {
            conn.execute(
                "UPDATE agent_events SET resolution_json = ?2, read_at = COALESCE(read_at, ?3),
                     push_state = CASE WHEN push_state = 'pending' THEN 'in_app' ELSE push_state END
                 WHERE id = ?1",
                params![id, json, now],
            )?;
            Ok(())
        })?;
        self.get_agent_event(id)
    }

    pub fn prune_agent_events(&self, before: i64) -> Result<usize> {
        self.with_write(|conn| {
            Ok(conn.execute(
                "DELETE FROM agent_events WHERE created_at < ?1",
                params![before],
            )?)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pebble_core::EmailAddress;

    fn message(account: &str, from: &str, subject: &str, thread: Option<&str>) -> Message {
        Message {
            id: new_id(),
            account_id: account.into(),
            remote_id: new_id(),
            message_id_header: None,
            in_reply_to: None,
            references_header: None,
            thread_id: thread.map(str::to_string),
            subject: subject.into(),
            snippet: String::new(),
            from_address: from.into(),
            from_name: String::new(),
            to_list: vec![EmailAddress {
                name: None,
                address: "me@example.com".into(),
            }],
            cc_list: vec![],
            bcc_list: vec![],
            body_text: String::new(),
            body_html_raw: String::new(),
            has_attachments: false,
            is_read: false,
            is_starred: false,
            is_draft: false,
            date: 0,
            remote_version: None,
            is_deleted: false,
            deleted_at: None,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn watches_match_by_thread_or_subject_and_people() {
        let store = Store::open_in_memory().unwrap();
        let by_thread = store
            .create_thread_watch(
                &NewThreadWatch {
                    account_id: "a".into(),
                    thread_id: Some("t1".into()),
                    subject: "Lease renewal".into(),
                    ..Default::default()
                },
                10,
            )
            .unwrap();
        assert!(by_thread.matches(&message(
            "a",
            "landlord@x.example",
            "Something else",
            Some("t1")
        )));
        assert!(!by_thread.matches(&message(
            "b",
            "landlord@x.example",
            "Re: Lease renewal",
            Some("t1")
        )));

        let by_subject = store
            .create_thread_watch(
                &NewThreadWatch {
                    account_id: "a".into(),
                    subject: "Proposal".into(),
                    participants: vec!["Dana@Partner.example".into()],
                    ..Default::default()
                },
                10,
            )
            .unwrap();
        assert!(by_subject.matches(&message("a", "dana@partner.example", "RE: Proposal", None)));
        assert!(
            by_subject.matches(&message("a", "lee@partner.example", "Re: Proposal", None)),
            "a colleague at the same domain"
        );
        assert!(!by_subject.matches(&message("a", "x@elsewhere.example", "Re: Proposal", None)));
        assert!(!by_subject.matches(&message("a", "dana@partner.example", "Unrelated", None)));
        // Mail to a group address: any member's reply in the thread counts.
        let to_team = store
            .create_thread_watch(
                &NewThreadWatch {
                    account_id: "a".into(),
                    thread_id: Some("t-team".into()),
                    subject: "Launch".into(),
                    participants: vec!["team@corp.example".into()],
                    ..Default::default()
                },
                10,
            )
            .unwrap();
        assert!(to_team.matches(&message(
            "a",
            "alice@corp.example",
            "Re: Launch",
            Some("t-team")
        )));
        // A different known thread with the same subject is another conversation.
        assert!(!by_thread.matches(&message("a", "bob@x.example", "Lease renewal", Some("t2"))));
        // Subject matching needs participants.
        let anyone = store
            .create_thread_watch(
                &NewThreadWatch {
                    account_id: "a".into(),
                    subject: "Weekly sync".into(),
                    ..Default::default()
                },
                10,
            )
            .unwrap();
        assert!(!anyone.matches(&message("a", "bob@x.example", "Re: Weekly sync", None)));
        // Mail from before the follow-up started doesn't answer it.
        let later = store
            .create_thread_watch(
                &NewThreadWatch {
                    account_id: "a".into(),
                    thread_id: Some("t9".into()),
                    subject: "Later".into(),
                    ..Default::default()
                },
                10_000,
            )
            .unwrap();
        assert!(!later.matches(&message("a", "bob@x.example", "Later", Some("t9"))));
        assert!(store
            .create_thread_watch(
                &NewThreadWatch {
                    account_id: "a".into(),
                    ..Default::default()
                },
                1
            )
            .is_err());
    }

    #[test]
    fn watch_lifecycle_and_deadlines() {
        let store = Store::open_in_memory().unwrap();
        let input = NewThreadWatch {
            account_id: "a".into(),
            thread_id: Some("t1".into()),
            subject: "Visa".into(),
            deadline: Some(100),
            ..Default::default()
        };
        let first = store.create_thread_watch(&input, 10).unwrap();
        let second = store.create_thread_watch(&input, 11).unwrap();
        assert_eq!(
            store.get_thread_watch(&first.id).unwrap().unwrap().status,
            "cancelled",
            "one follow-up per thread"
        );
        assert_eq!(
            store.watch_for_thread("a", "t1").unwrap().unwrap().id,
            second.id
        );

        assert!(store.overdue_thread_watches(99).unwrap().is_empty());
        assert_eq!(store.overdue_thread_watches(100).unwrap().len(), 1);
        assert!(store
            .claim_thread_watch_nudge(&second.id, 100, 100)
            .unwrap());
        assert!(
            !store
                .claim_thread_watch_nudge(&second.id, 100, 101)
                .unwrap(),
            "claimed once"
        );
        assert!(
            store.overdue_thread_watches(200).unwrap().is_empty(),
            "nudged once"
        );

        store
            .update_thread_watch(&second.id, Some("paused"), None, 120)
            .unwrap();
        assert!(store.active_thread_watches("a").unwrap().is_empty());
        assert!(
            !store.complete_thread_watch(&second.id, "m", 130).unwrap(),
            "paused watches don't complete"
        );
        store
            .update_thread_watch(&second.id, Some("active"), Some(Some(500)), 140)
            .unwrap();
        let resumed = store.get_thread_watch(&second.id).unwrap().unwrap();
        assert_eq!((resumed.deadline, resumed.nudged_at), (Some(500), None));
        assert!(store.complete_thread_watch(&second.id, "m", 150).unwrap());
        assert!(!store.complete_thread_watch(&second.id, "m2", 160).unwrap());
        assert!(store
            .update_thread_watch(&second.id, Some("bogus"), None, 1)
            .is_err());
        assert_eq!(store.list_thread_watches(0).unwrap().len(), 2);
    }

    #[test]
    fn awaiting_reply_candidates_are_unanswered_inbox_mail_from_others() {
        use pebble_core::{Account, Folder, FolderRole, FolderType, ProviderType};
        let store = Store::open_in_memory().unwrap();
        let account = Account {
            id: "a".into(),
            email: "me@example.com".into(),
            display_name: "Me".into(),
            color: None,
            account_label: None,
            provider_display_name: None,
            provider: ProviderType::Imap,
            created_at: 0,
            updated_at: 0,
        };
        store.insert_account(&account).unwrap();
        let inbox = Folder {
            id: "inbox".into(),
            account_id: "a".into(),
            remote_id: "INBOX".into(),
            name: "Inbox".into(),
            folder_type: FolderType::Folder,
            role: Some(FolderRole::Inbox),
            parent_id: None,
            color: None,
            is_system: true,
            sort_order: 0,
        };
        store.insert_folder(&inbox).unwrap();
        let put = |from: &str, thread: &str, date: i64, folders: &[String]| {
            let mut m = message("a", from, "Question", Some(thread));
            m.date = date;
            store.insert_message(&m, folders).unwrap();
            m.id
        };
        let inbox_ids = vec!["inbox".to_string()];
        let waiting = put("ann@example.com", "t1", 100, &inbox_ids);
        put("bob@example.com", "t2", 100, &inbox_ids);
        put("me@example.com", "t2", 200, &[]);
        put("cat@example.com", "t3", 100, &[]);
        put("dan@example.com", "t4", 900, &inbox_ids);
        put("me@example.com", "t5", 100, &inbox_ids);

        let ids = store
            .awaiting_reply_candidates("a", "Me@Example.com", 0, 500, 10)
            .unwrap();
        assert_eq!(ids, vec![waiting]);
    }

    #[test]
    fn undoing_a_send_cancels_its_follow_up() {
        let store = Store::open_in_memory().unwrap();
        let input = NewThreadWatch {
            account_id: "a".into(),
            subject: "Proposal".into(),
            anchor_message_id: Some("send:job-1".into()),
            ..Default::default()
        };
        let first = store.create_thread_watch(&input, 1).unwrap();
        let second = store.create_thread_watch(&input, 2).unwrap();
        assert_eq!(
            store.get_thread_watch(&first.id).unwrap().unwrap().status,
            "cancelled"
        );
        assert_eq!(
            store
                .cancel_thread_watches_by_anchor("send:job-1", 3)
                .unwrap(),
            1
        );
        assert_eq!(
            store.get_thread_watch(&second.id).unwrap().unwrap().status,
            "cancelled"
        );
        assert!(store.open_thread_watches().unwrap().is_empty());
    }

    #[test]
    fn events_dedupe_and_read_state() {
        let store = Store::open_in_memory().unwrap();
        let event = NewAgentEvent {
            kind: "awaiting_reply".into(),
            dedupe_key: "awaiting:m1".into(),
            message_id: Some("m1".into()),
            payload: serde_json::json!({"days": 2}),
            ..Default::default()
        };
        let created = store.insert_agent_event(&event, 5).unwrap().unwrap();
        assert!(store.insert_agent_event(&event, 6).unwrap().is_none());
        assert!(store.agent_event_exists("awaiting:m1").unwrap());
        assert_eq!(store.count_unread_agent_events().unwrap(), 1);
        assert_eq!(
            store.mark_agent_events_read(4, 7).unwrap(),
            0,
            "newer than what the user saw"
        );
        store.mark_agent_events_read(5, 7).unwrap();
        assert_eq!(store.count_unread_agent_events().unwrap(), 0);
        assert_eq!(created.push_state, "in_app");
        let pushy = store
            .insert_agent_event(
                &NewAgentEvent {
                    dedupe_key: "awaiting:m2".into(),
                    push: true,
                    ..event.clone()
                },
                6,
            )
            .unwrap()
            .unwrap();
        assert_eq!(store.pending_agent_pushes().unwrap().len(), 1);
        assert_eq!(
            store
                .set_agent_push_state(std::slice::from_ref(&pushy.id), true, 100)
                .unwrap(),
            vec![pushy.id.clone()]
        );
        assert!(
            store
                .set_agent_push_state(std::slice::from_ref(&pushy.id), true, 101)
                .unwrap()
                .is_empty(),
            "only pending events change"
        );
        assert!(store.pending_agent_pushes().unwrap().is_empty());
        assert_eq!(store.agent_push_stats(50).unwrap(), (1, Some(100)));
        let resolved = store
            .resolve_agent_event(
                &pushy.id,
                &serde_json::json!({"action": "snooze", "days": 2}),
                120,
            )
            .unwrap()
            .unwrap();
        assert_eq!(resolved.resolution.unwrap()["days"], 2);
        assert_eq!(resolved.read_at, Some(120));
        store.dismiss_agent_event(&pushy.id, 8).unwrap();
        store.dismiss_agent_event(&created.id, 8).unwrap();
        assert!(store.list_agent_events(10, None).unwrap().is_empty());
        assert_eq!(store.prune_agent_events(6).unwrap(), 1);
    }

    fn account_with_inbox(store: &Store) {
        use pebble_core::{Account, Folder, FolderRole, FolderType, ProviderType};
        store
            .insert_account(&Account {
                id: "a".into(),
                email: "me@example.com".into(),
                display_name: "Me".into(),
                color: None,
                account_label: None,
                provider_display_name: None,
                provider: ProviderType::Imap,
                created_at: 0,
                updated_at: 0,
            })
            .unwrap();
        for (id, role) in [
            ("inbox", FolderRole::Inbox),
            ("archive", FolderRole::Archive),
        ] {
            store
                .insert_folder(&Folder {
                    id: id.into(),
                    account_id: "a".into(),
                    remote_id: id.into(),
                    name: id.into(),
                    folder_type: FolderType::Folder,
                    role: Some(role),
                    parent_id: None,
                    color: None,
                    is_system: true,
                    sort_order: 0,
                })
                .unwrap();
        }
    }

    fn put(store: &Store, m: Message) -> Message {
        store.insert_message(&m, &["inbox".to_string()]).unwrap();
        m
    }

    fn dated(mut m: Message, date: i64) -> Message {
        m.date = date;
        m
    }

    #[test]
    fn a_reply_does_not_complete_its_own_follow_up() {
        let store = Store::open_in_memory().unwrap();
        account_with_inbox(&store);
        let now = 1_000_000;
        // Replying a minute after their mail arrived.
        let theirs = put(
            &store,
            dated(
                message("a", "dana@partner.example", "Plan", Some("t1")),
                now - 60,
            ),
        );
        let watch = store
            .create_thread_watch_starting(
                &NewThreadWatch {
                    account_id: "a".into(),
                    thread_id: Some("t1".into()),
                    subject: "Plan".into(),
                    participants: vec!["dana@partner.example".into()],
                    anchor_message_id: Some("send:job".into()),
                    ..Default::default()
                },
                now,
                WatchStart {
                    after_date: Some(theirs.date),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(!watch.matches(&theirs));
        assert!(store.stored_replies_for_watch(&watch).unwrap().is_empty());
        let answer = put(
            &store,
            dated(
                message("a", "dana@partner.example", "Re: Plan", Some("t1")),
                now + 30,
            ),
        );
        assert!(watch.matches(&answer));
        assert_eq!(
            store.stored_replies_for_watch(&watch).unwrap()[0].id,
            answer.id
        );
    }

    #[test]
    fn a_scheduled_send_counts_replies_from_the_send_time() {
        let store = Store::open_in_memory().unwrap();
        account_with_inbox(&store);
        let now = 1_000_000;
        let watch = store
            .create_thread_watch_starting(
                &NewThreadWatch {
                    account_id: "a".into(),
                    thread_id: Some("t1".into()),
                    subject: "Plan".into(),
                    anchor_message_id: Some("send:job".into()),
                    ..Default::default()
                },
                now,
                WatchStart {
                    sends_at: Some(now + 3_600),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(watch.created_at, now + 3_600);
        put(
            &store,
            dated(
                message("a", "dana@partner.example", "Re: Plan", Some("t1")),
                now + 600,
            ),
        );
        assert!(store.stored_replies_for_watch(&watch).unwrap().is_empty());
    }

    #[test]
    fn an_unthreaded_follow_up_takes_its_sent_copys_thread() {
        let store = Store::open_in_memory().unwrap();
        account_with_inbox(&store);
        let now = 1_000_000;
        let watch = store
            .create_thread_watch(
                &NewThreadWatch {
                    account_id: "a".into(),
                    subject: "Invoice".into(),
                    participants: vec!["dana@partner.example".into()],
                    anchor_message_id: Some("send:job".into()),
                    ..Default::default()
                },
                now,
            )
            .unwrap();
        // Paused while the reply came; the sent copy synced with a thread.
        store
            .update_thread_watch(&watch.id, Some("paused"), None, now + 1)
            .unwrap();
        let mut sent = message("a", "me@example.com", "Invoice", Some("t-sent"));
        sent.to_list = vec![EmailAddress {
            name: None,
            address: "dana@partner.example".into(),
        }];
        put(&store, dated(sent, now + 5));
        // The reply comes from another address in the thread (no subject match).
        let reply = put(
            &store,
            dated(
                message("a", "billing@partner.example", "Paid", Some("t-sent")),
                now + 100,
            ),
        );
        let resumed = store
            .update_thread_watch(&watch.id, Some("active"), None, now + 200)
            .unwrap()
            .unwrap();
        assert_eq!(
            store.stored_replies_for_watch(&resumed).unwrap()[0].id,
            reply.id
        );
        assert_eq!(
            store
                .get_thread_watch(&watch.id)
                .unwrap()
                .unwrap()
                .thread_id
                .as_deref(),
            Some("t-sent"),
            "the thread is kept"
        );

        // Without a threaded sent copy: by subject and people.
        let other = store
            .create_thread_watch(
                &NewThreadWatch {
                    account_id: "a".into(),
                    subject: "Quote".into(),
                    participants: vec!["lee@shop.example".into()],
                    anchor_message_id: Some("send:job2".into()),
                    ..Default::default()
                },
                now,
            )
            .unwrap();
        let quote = put(
            &store,
            dated(
                message("a", "lee@shop.example", "Re: Quote", None),
                now + 50,
            ),
        );
        assert_eq!(
            store.stored_replies_for_watch(&other).unwrap()[0].id,
            quote.id
        );
    }

    #[test]
    fn free_mail_domains_need_the_exact_sender() {
        let store = Store::open_in_memory().unwrap();
        let watch = store
            .create_thread_watch(
                &NewThreadWatch {
                    account_id: "a".into(),
                    subject: "Invoice".into(),
                    participants: vec!["dana@gmail.com".into(), "kim@gmx.de".into()],
                    ..Default::default()
                },
                10,
            )
            .unwrap();
        assert!(watch.matches(&message("a", "Dana@Gmail.com", "Re: Invoice", None)));
        assert!(!watch.matches(&message("a", "stranger@gmail.com", "Re: Invoice", None)));
        assert!(!watch.matches(&message("a", "someone@gmx.de", "Re: Invoice", None)));
        assert!(is_shared_mail_domain("yahoo.co.jp"));
        assert!(!is_shared_mail_domain("partner.example"));
    }

    #[test]
    fn mail_that_left_the_inbox_or_was_answered_in_its_own_account_is_handled() {
        let store = Store::open_in_memory().unwrap();
        account_with_inbox(&store);
        let ask = put(
            &store,
            dated(message("a", "ann@x.example", "Q", Some("t1")), 100),
        );
        assert!(!store.message_answered_or_gone(&ask.id).unwrap());
        // The same thread id in another account doesn't answer it.
        store
            .insert_account(&pebble_core::Account {
                id: "b".into(),
                email: "me@other.example".into(),
                display_name: "Me".into(),
                color: None,
                account_label: None,
                provider_display_name: None,
                provider: pebble_core::ProviderType::Imap,
                created_at: 0,
                updated_at: 0,
            })
            .unwrap();
        let twin = dated(message("b", "me@other.example", "Re: Q", Some("t1")), 200);
        store.insert_message(&twin, &[]).unwrap();
        assert!(!store.message_answered_or_gone(&ask.id).unwrap());
        assert!(store
            .awaiting_reply_candidates("a", "me@example.com", 0, 500, 10)
            .unwrap()
            .contains(&ask.id));
        // Archived: no longer waiting.
        store.move_message_to_folder(&ask.id, "archive").unwrap();
        assert!(store.message_answered_or_gone(&ask.id).unwrap());
    }

    #[test]
    fn deadline_changes_and_nudges_only_touch_open_watches() {
        let store = Store::open_in_memory().unwrap();
        let watch = store
            .create_thread_watch(
                &NewThreadWatch {
                    account_id: "a".into(),
                    thread_id: Some("t1".into()),
                    subject: "Visa".into(),
                    deadline: Some(100),
                    ..Default::default()
                },
                10,
            )
            .unwrap();
        // The user extended the deadline after the worker read it.
        store
            .update_thread_watch(&watch.id, None, Some(Some(500)), 50)
            .unwrap();
        assert!(!store.claim_thread_watch_nudge(&watch.id, 100, 101).unwrap());
        // A reply completed it after the worker read it.
        assert!(store.complete_thread_watch(&watch.id, "m", 60).unwrap());
        assert!(!store.claim_thread_watch_nudge(&watch.id, 500, 501).unwrap());

        let cancelled = store
            .create_thread_watch(
                &NewThreadWatch {
                    account_id: "a".into(),
                    thread_id: Some("t2".into()),
                    subject: "Lease".into(),
                    deadline: Some(100),
                    ..Default::default()
                },
                10,
            )
            .unwrap();
        store
            .update_thread_watch(&cancelled.id, Some("cancelled"), None, 20)
            .unwrap();
        let after = store
            .update_thread_watch(&cancelled.id, Some("active"), Some(Some(900)), 30)
            .unwrap()
            .unwrap();
        assert_eq!(
            (after.status.as_str(), after.deadline),
            ("cancelled", Some(100))
        );

        assert_eq!(
            store.prune_thread_watches(25).unwrap(),
            1,
            "the cancelled one"
        );
        assert_eq!(
            store.prune_thread_watches(55).unwrap(),
            0,
            "the done one changed later"
        );
        assert!(store.get_thread_watch(&watch.id).unwrap().is_some());
        assert!(store.get_thread_watch(&cancelled.id).unwrap().is_none());
    }

    #[test]
    fn thread_merges_move_follow_ups() {
        let store = Store::open_in_memory().unwrap();
        account_with_inbox(&store);
        let m = put(
            &store,
            dated(message("a", "ann@x.example", "Q", Some("alias")), 5),
        );
        let watch = store
            .create_thread_watch(
                &NewThreadWatch {
                    account_id: "a".into(),
                    thread_id: Some("alias".into()),
                    subject: "Q".into(),
                    anchor_message_id: Some(m.id.clone()),
                    ..Default::default()
                },
                10,
            )
            .unwrap();
        store
            .merge_thread_aliases("a", &[("root".into(), vec!["alias".into()])])
            .unwrap();
        assert_eq!(
            store
                .get_thread_watch(&watch.id)
                .unwrap()
                .unwrap()
                .thread_id
                .as_deref(),
            Some("root")
        );
        store
            .assign_thread_ids("a", &[(m.id.clone(), "other".into())])
            .unwrap();
        assert_eq!(
            store
                .get_thread_watch(&watch.id)
                .unwrap()
                .unwrap()
                .thread_id
                .as_deref(),
            Some("other")
        );
    }

    #[test]
    fn events_are_found_by_id_kind_and_answer() {
        let store = Store::open_in_memory().unwrap();
        let new = |key: &str, kind: &str, message: &str| NewAgentEvent {
            kind: kind.into(),
            dedupe_key: key.into(),
            message_id: Some(message.into()),
            push: true,
            ..Default::default()
        };
        let first = store
            .insert_agent_event(&new("k1", "awaiting_reply", "m1"), 1)
            .unwrap()
            .unwrap();
        // Far more than any fixed window of recent events.
        for i in 0..600 {
            store
                .insert_agent_event(&new(&format!("b{i}"), "briefing", "x"), 2 + i)
                .unwrap();
        }
        store
            .insert_agent_event(&new("k2", "awaiting_reply", "m2"), 1_000)
            .unwrap();
        assert_eq!(
            store.get_agent_event(&first.id).unwrap().unwrap().id,
            first.id
        );
        assert_eq!(
            store
                .open_agent_events("awaiting_reply", None)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            store
                .open_agent_events("awaiting_reply", Some("m2"))
                .unwrap()
                .len(),
            1
        );
        store
            .resolve_agent_event(&first.id, &serde_json::json!({"action": "later"}), 5)
            .unwrap();
        assert_eq!(
            store
                .open_agent_events("awaiting_reply", None)
                .unwrap()
                .len(),
            1
        );
        let later = store
            .agent_events_resolved_as("awaiting_reply", "later")
            .unwrap();
        assert_eq!(later[0].id, first.id);
        // Resolved meanwhile: delivery must not push it.
        assert!(store
            .set_agent_push_state(std::slice::from_ref(&first.id), true, 9)
            .unwrap()
            .is_empty());
        // Dismissed events stop waiting for a push.
        let k2 = store
            .open_agent_events("awaiting_reply", None)
            .unwrap()
            .remove(0);
        store.dismiss_agent_event(&k2.id, 9).unwrap();
        assert!(store
            .pending_agent_pushes()
            .unwrap()
            .iter()
            .all(|e| e.id != k2.id));
    }
}
