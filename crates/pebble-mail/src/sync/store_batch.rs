use super::*;
use pebble_store::messages::{MessageBatchObserver, MessageWrite};

/// Bounds for one write transaction. Attachments count towards the bytes,
/// since they stay in memory until the batch is written.
pub(crate) const STORE_BATCH_MAX_MESSAGES: usize = 50;
pub(crate) const STORE_BATCH_MAX_BYTES: usize = 16 * 1024 * 1024;

/// A downloaded message waiting to be stored. `context` is whatever the
/// caller needs again once the outcome is known.
pub(crate) struct NewMessage<T> {
    pub(crate) message: Message,
    pub(crate) folder_ids: Vec<String>,
    pub(crate) attachments: Vec<AttachmentData>,
    /// See [`MessageWrite::remote_size`].
    pub(crate) remote_size: u32,
    pub(crate) context: T,
}

impl<T> NewMessage<T> {
    fn bytes(&self) -> usize {
        self.message.body_text.len()
            + self.message.body_html_raw.len()
            + self
                .attachments
                .iter()
                .map(|attachment| attachment.data.len())
                .sum::<usize>()
    }
}

/// The message as committed with its folders, or why it was not stored.
pub(crate) type StoreResult = std::result::Result<(Message, Vec<String>), String>;

/// What became of one [`NewMessage`].
pub(crate) struct StoreOutcome<T> {
    pub(crate) context: T,
    pub(crate) result: StoreResult,
}

/// Collects messages into batches of bounded count and size.
pub(crate) struct MessageBatcher<T> {
    messages: Vec<NewMessage<T>>,
    bytes: usize,
}

impl<T> MessageBatcher<T> {
    pub(crate) fn new() -> Self {
        Self {
            messages: Vec::new(),
            bytes: 0,
        }
    }

    /// Add `message`. Returns the messages collected before it when they
    /// have to be stored first because it no longer fits.
    pub(crate) fn push(&mut self, message: NewMessage<T>) -> Vec<NewMessage<T>> {
        let bytes = message.bytes();
        let full = self.messages.len() >= STORE_BATCH_MAX_MESSAGES
            || self.bytes.saturating_add(bytes) > STORE_BATCH_MAX_BYTES;
        let before = if full { self.take() } else { Vec::new() };
        self.messages.push(message);
        self.bytes += bytes;
        before
    }

    pub(crate) fn take(&mut self) -> Vec<NewMessage<T>> {
        self.bytes = 0;
        std::mem::take(&mut self.messages)
    }
}

/// Store `batch` in one transaction and return one outcome per message, in
/// order. A message that fails does not affect the others, and leaves no
/// attachment files. One that replaces a stored message removes the files it
/// had. When the transaction as a whole fails, no message is
/// stored and `observer` is left as it was.
///
/// Staging, writing and cleaning up run in one blocking task, so a sync
/// worker that is dropped half-way neither leaves staged files behind nor
/// deletes files that were committed.
pub(crate) async fn store_new_messages<T, O>(
    store: &Arc<Store>,
    attachments_root: &Path,
    batch: Vec<NewMessage<T>>,
    observer: &mut O,
) -> Vec<StoreOutcome<T>>
where
    O: MessageBatchObserver + Clone + Send + 'static,
{
    if batch.is_empty() {
        return Vec::new();
    }
    let mut contexts = Vec::with_capacity(batch.len());
    let mut messages = Vec::with_capacity(batch.len());
    for new in batch {
        contexts.push(new.context);
        messages.push((
            MessageWrite {
                message: new.message,
                folder_ids: new.folder_ids,
                attachments: Vec::new(),
                remote_size: new.remote_size,
            },
            new.attachments,
        ));
    }
    let count = contexts.len();
    let attachments_root = attachments_root.to_path_buf();
    let mut batch_observer = observer.clone();
    let stored = blocking_store(store, move |store| {
        let results = stage_and_store(store, &attachments_root, messages, &mut batch_observer)?;
        Ok((results, batch_observer))
    })
    .await;
    let results = match stored {
        Ok((results, batch_observer)) => {
            *observer = batch_observer;
            results
        }
        Err(error) => {
            let reason = error.to_string();
            (0..count).map(|_| Err(reason.clone())).collect()
        }
    };
    contexts
        .into_iter()
        .zip(results)
        .map(|(context, result)| StoreOutcome { context, result })
        .collect()
}

fn stage_and_store(
    store: &Store,
    attachments_root: &Path,
    messages: Vec<(MessageWrite, Vec<AttachmentData>)>,
    observer: &mut impl MessageBatchObserver,
) -> Result<Vec<StoreResult>> {
    let mut writes = Vec::with_capacity(messages.len());
    // For each of `writes`, the files its message had before.
    let mut replaced = Vec::with_capacity(messages.len());
    // One entry per message: why staging failed, or `None` when it is in `writes`.
    let mut staging_errors = Vec::with_capacity(messages.len());
    for (mut write, attachments) in messages {
        let previous = stored_attachment_files(store, attachments_root, &write.message.id);
        match stage_message_attachments(attachments_root, &write.message.id, attachments) {
            Ok(attachments) => {
                write.attachments = attachments;
                writes.push(write);
                replaced.push(previous);
                staging_errors.push(None);
            }
            Err(error) => staging_errors.push(Some(error.to_string())),
        }
    }

    let results = match store.replace_messages_with_attachments(&mut writes, observer) {
        Ok(results) => results,
        Err(error) => {
            for write in &writes {
                cleanup_staged_attachment_files(&write.attachments);
            }
            return Err(error);
        }
    };
    let mut written = writes.into_iter().zip(replaced).zip(results);
    Ok(staging_errors
        .into_iter()
        .filter_map(|staging_error| match staging_error {
            Some(error) => Some(Err(error)),
            None => written
                .next()
                .map(|((write, previous), result)| match result {
                    Ok(()) => {
                        remove_replaced_attachment_files(store, &previous);
                        Ok((write.message, write.folder_ids))
                    }
                    Err(error) => {
                        cleanup_staged_attachment_files(&write.attachments);
                        Err(error.to_string())
                    }
                }),
        })
        .collect())
}
