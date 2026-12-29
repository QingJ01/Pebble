use super::batch::{insert_attachment_rows, mark_attachments_checked};
use super::*;

/// A message whose body is still to be downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingBody {
    pub message_id: String,
    /// Headers that tell whether a downloaded message is this one.
    pub message_id_header: Option<String>,
    pub from_address: String,
    pub subject: String,
    pub date: i64,
    pub body_state: BodyState,
    /// The folder the message is in now, with its id there. Until a queued
    /// move reaches the server, the two do not belong together.
    pub folder_id: Option<String>,
    pub remote_id: String,
    /// Where the message was when its headers were stored.
    pub listed_folder_id: Option<String>,
    pub listed_uid: Option<u32>,
    pub size: u32,
    pub attempts: i64,
}

/// The content of a message that so far was stored without one. Attachment
/// files must already be on disk.
#[derive(Debug, Clone)]
pub struct BodyWrite {
    pub message_id: String,
    pub snippet: String,
    pub body_text: String,
    pub body_html_raw: String,
    pub has_attachments: bool,
    pub attachments: Vec<Attachment>,
}

const PENDING_BODY_SELECT: &str = "SELECT m.id, m.message_id_header, m.from_address, m.subject,
         m.date, m.body_state,
         (SELECT mf.folder_id FROM message_folders mf WHERE mf.message_id = m.id LIMIT 1),
         m.remote_id, p.folder_id, p.uid, COALESCE(p.size, 0), COALESCE(p.attempts, 0)
     FROM messages m LEFT JOIN pending_bodies p ON p.message_id = m.id";

fn row_to_pending_body(row: &Row) -> rusqlite::Result<PendingBody> {
    Ok(PendingBody {
        message_id: row.get(0)?,
        message_id_header: row.get(1)?,
        from_address: row.get(2)?,
        subject: row.get(3)?,
        date: row.get(4)?,
        body_state: BodyState::from_db(row.get_ref(5)?.as_str()?),
        folder_id: row.get(6)?,
        remote_id: row.get(7)?,
        listed_folder_id: row.get(8)?,
        listed_uid: row.get(9)?,
        size: row.get(10)?,
        attempts: row.get(11)?,
    })
}

/// Remember where the body of a message stored without one is to be found.
pub(super) fn queue_pending_body(conn: &rusqlite::Connection, write: &MessageWrite) -> Result<()> {
    if write.message.body_state.is_complete() {
        return Ok(());
    }
    let (Some(folder_id), Ok(uid)) = (
        write.folder_ids.first(),
        write.message.remote_id.parse::<u32>(),
    ) else {
        return Err(PebbleError::Internal(format!(
            "Message {} has no body and no place to download it from",
            write.message.id
        )));
    };
    conn.prepare_cached(
        "INSERT OR REPLACE INTO pending_bodies (message_id, folder_id, uid, size)
         VALUES (?1, ?2, ?3, ?4)",
    )?
    .execute(params![write.message.id, folder_id, uid, write.remote_size])?;
    Ok(())
}

/// Returns false when the message is gone or already has its body.
fn write_body(conn: &rusqlite::Connection, body: &BodyWrite, now: i64) -> Result<bool> {
    let changed = conn
        .prepare_cached(
            "UPDATE messages
             SET snippet = ?2, has_attachments = ?3, body_state = 'complete', updated_at = ?4
             WHERE id = ?1 AND body_state <> 'complete'",
        )?
        .execute(params![
            body.message_id,
            body.snippet,
            body.has_attachments as i32,
            now
        ])?;
    if changed == 0 {
        return Ok(false);
    }
    write_body_text(conn, &body.message_id, &body.body_text, &body.body_html_raw)?;
    insert_attachment_rows(conn, &body.message_id, &body.attachments)?;
    if body.has_attachments {
        mark_attachments_checked(conn, &body.message_id)?;
    }
    conn.prepare_cached("DELETE FROM pending_bodies WHERE message_id = ?1")?
        .execute(params![body.message_id])?;
    // The search document lacks the body until it is written again.
    conn.prepare_cached(
        "INSERT OR REPLACE INTO search_pending (message_id, operation, created_at)
         SELECT id, 'index', ?2 FROM messages
         WHERE id = ?1 AND is_deleted = 0 AND NOT EXISTS (
             SELECT 1 FROM search_pending WHERE message_id = ?1 AND operation = 'remove')",
    )?
    .execute(params![body.message_id, now])?;
    Ok(true)
}

impl Store {
    /// Add downloaded bodies to messages stored without one, in one
    /// transaction. Nothing else about a message changes, so flags, folders
    /// and threads set in the meantime stay.
    ///
    /// The result holds one entry per body, in order: `false` means that the
    /// message is gone or already had its body, and nothing was written.
    pub fn complete_message_bodies(&self, batch: &[BodyWrite]) -> Result<Vec<Result<bool>>> {
        if batch.is_empty() {
            return Ok(Vec::new());
        }
        self.with_write(|conn| {
            let tx = rusqlite::Transaction::new_unchecked(
                conn,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            let now = pebble_core::now_timestamp();
            let mut results = Vec::with_capacity(batch.len());
            for body in batch {
                tx.prepare_cached("SAVEPOINT body_write")?.execute([])?;
                let result = write_body(&tx, body, now);
                if result.is_err() {
                    // See `replace_messages_with_attachments`.
                    if tx.is_autocommit() {
                        return result.map(|_| Vec::new());
                    }
                    tx.prepare_cached("ROLLBACK TO body_write")?.execute([])?;
                }
                tx.prepare_cached("RELEASE body_write")?.execute([])?;
                results.push(result);
            }
            tx.commit()?;
            Ok(results)
        })
    }

    /// Up to `limit` live messages of an account whose body is missing and
    /// may be asked for at `now`, newest first.
    pub fn list_pending_bodies(
        &self,
        account_id: &str,
        now: i64,
        limit: u32,
    ) -> Result<Vec<PendingBody>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare_cached(&format!(
                "{PENDING_BODY_SELECT}
                 WHERE m.account_id = ?1 AND m.body_state <> 'complete' AND m.is_deleted = 0
                   AND COALESCE(p.next_attempt_at, 0) <= ?2
                 ORDER BY m.date DESC, m.id DESC LIMIT ?3"
            ))?;
            let rows = stmt.query_map(params![account_id, now, limit], row_to_pending_body)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// `None` when the message is gone or has its body.
    pub fn get_pending_body(&self, message_id: &str) -> Result<Option<PendingBody>> {
        self.with_read(|conn| {
            Ok(conn
                .prepare_cached(&format!(
                    "{PENDING_BODY_SELECT} WHERE m.id = ?1 AND m.body_state <> 'complete'"
                ))?
                .query_row(params![message_id], row_to_pending_body)
                .optional()?)
        })
    }

    /// When the next missing body of an account may be asked for; `None`
    /// when no body is missing.
    pub fn next_pending_body_at(&self, account_id: &str) -> Result<Option<i64>> {
        self.with_read(|conn| {
            Ok(conn
                .prepare_cached(
                    "SELECT MIN(COALESCE(p.next_attempt_at, 0))
                     FROM messages m LEFT JOIN pending_bodies p ON p.message_id = m.id
                     WHERE m.account_id = ?1 AND m.body_state <> 'complete' AND m.is_deleted = 0",
                )?
                .query_row(params![account_id], |row| row.get(0))?)
        })
    }

    /// Record a failed download of one body. `state` is `HeaderOnly` or
    /// `Failed`; either way the body is asked for again at `next_attempt_at`.
    pub fn record_body_failure(
        &self,
        message_id: &str,
        state: BodyState,
        next_attempt_at: i64,
        error: &str,
    ) -> Result<()> {
        debug_assert!(!state.is_complete());
        self.with_write(|conn| {
            let tx = conn.unchecked_transaction()?;
            let changed = tx.execute(
                "UPDATE messages SET body_state = ?2 WHERE id = ?1 AND body_state <> 'complete'",
                params![message_id, state.as_str()],
            )?;
            if changed > 0 {
                tx.execute(
                    "UPDATE pending_bodies
                     SET attempts = attempts + 1, next_attempt_at = ?2, last_error = ?3
                     WHERE message_id = ?1",
                    params![message_id, next_attempt_at, error],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }
}
