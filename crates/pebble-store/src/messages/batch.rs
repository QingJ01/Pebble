use super::*;

/// One message to write with [`Store::replace_messages_with_attachments`].
/// Attachment files must already be on disk.
#[derive(Debug, Clone)]
pub struct MessageWrite {
    pub message: Message,
    pub folder_ids: Vec<String>,
    pub attachments: Vec<Attachment>,
    /// Size of the whole message on the server, kept until its body is
    /// downloaded. Only used when `message.body_state` is not complete.
    pub remote_size: u32,
}

/// Follows a batch while it is written, so that a message can depend on the
/// earlier ones that were really stored (a reply on its parent's thread).
///
/// Calls happen inside the write transaction: keep them cheap and do not use
/// the store. When the whole batch fails, whatever was learned from
/// [`Self::after_write`] must be thrown away.
pub trait MessageBatchObserver {
    /// Last chance to change `message`; every earlier message of the batch
    /// has been written or has failed by now.
    fn before_write(&mut self, message: &mut Message);
    /// `message` was written. It is only durable once the batch commits.
    fn after_write(&mut self, message: &Message);
}

/// Insert or replace one message with its folders and attachment rows. The
/// caller owns the transaction (or savepoint) that makes this atomic.
pub(super) fn replace_message_rows(
    conn: &rusqlite::Connection,
    msg: &Message,
    folder_ids: &[String],
    attachments: &[Attachment],
) -> Result<()> {
    upsert_message_with_conn(conn, msg)?;

    conn.prepare_cached("DELETE FROM message_folders WHERE message_id = ?1")?
        .execute(params![msg.id])?;
    conn.prepare_cached("DELETE FROM attachments WHERE message_id = ?1")?
        .execute(params![msg.id])?;

    let mut insert_folder =
        conn.prepare_cached("INSERT INTO message_folders (message_id, folder_id) VALUES (?1, ?2)")?;
    for folder_id in folder_ids {
        insert_folder.execute(params![msg.id, folder_id])?;
    }
    insert_attachment_rows(conn, &msg.id, attachments)?;
    if msg.has_attachments && msg.body_state.is_complete() {
        mark_attachments_checked(conn, &msg.id)?;
    }
    Ok(())
}

/// The attachment rows of this message are all the server has: an image they
/// lack is no reason to download the message again.
pub(super) fn mark_attachments_checked(
    conn: &rusqlite::Connection,
    message_id: &str,
) -> Result<()> {
    // The message may have been deleted since it was looked at.
    conn.prepare_cached(
        "INSERT OR IGNORE INTO attachment_checks (message_id)
         SELECT id FROM messages WHERE id = ?1",
    )?
    .execute(params![message_id])?;
    Ok(())
}

pub(super) fn insert_attachment_rows(
    conn: &rusqlite::Connection,
    message_id: &str,
    attachments: &[Attachment],
) -> Result<()> {
    if attachments.is_empty() {
        return Ok(());
    }
    let mut insert_attachment = conn.prepare_cached(
        "INSERT INTO attachments (id, message_id, filename, mime_type, size, local_path, content_id, is_inline)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for attachment in attachments {
        insert_attachment.execute(params![
            attachment.id,
            message_id,
            attachment.filename,
            attachment.mime_type,
            attachment.size,
            attachment.local_path,
            attachment.content_id,
            attachment.is_inline as i32,
        ])?;
    }
    Ok(())
}

impl Store {
    /// [`Store::replace_message_with_attachments`] for many messages in one
    /// transaction, with a savepoint per message.
    ///
    /// `Ok` means the transaction committed; it holds one result per message,
    /// in order, and a message that failed left nothing behind. `Err` means
    /// that nothing of the batch was stored.
    pub fn replace_messages_with_attachments(
        &self,
        batch: &mut [MessageWrite],
        observer: &mut impl MessageBatchObserver,
    ) -> Result<Vec<Result<()>>> {
        if batch.is_empty() {
            return Ok(Vec::new());
        }
        self.with_write(|conn| {
            // Take the write lock up front: a busy database then fails the
            // batch once instead of making every message wait for it.
            let tx = rusqlite::Transaction::new_unchecked(
                conn,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            let mut results = Vec::with_capacity(batch.len());
            for write in batch.iter_mut() {
                observer.before_write(&mut write.message);
                tx.prepare_cached("SAVEPOINT message_write")?.execute([])?;
                let result = replace_message_rows(
                    &tx,
                    &write.message,
                    &write.folder_ids,
                    &write.attachments,
                )
                .and_then(|()| bodies::queue_pending_body(&tx, write));
                if let Err(error) = result {
                    // Errors such as a full disk make SQLite roll back the
                    // whole transaction. Going on would then write in
                    // autocommit mode and lose the earlier messages silently.
                    if tx.is_autocommit() {
                        return Err(error);
                    }
                    tx.prepare_cached("ROLLBACK TO message_write")?
                        .execute([])?;
                    tx.prepare_cached("RELEASE message_write")?.execute([])?;
                    results.push(Err(error));
                    continue;
                }
                tx.prepare_cached("RELEASE message_write")?.execute([])?;
                observer.after_write(&write.message);
                results.push(Ok(()));
            }
            tx.commit()?;
            Ok(results)
        })
    }
}
