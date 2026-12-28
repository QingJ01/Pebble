use super::*;

/// Threads new messages as they are written; see [`MessageBatchObserver`].
#[derive(Clone)]
struct OutlookThreads {
    /// `message_id_header -> thread_id`
    mappings: HashMap<String, String>,
}

impl OutlookThreads {
    fn record(&mut self, message: &Message) {
        if let (Some(mid), Some(tid)) = (&message.message_id_header, &message.thread_id) {
            self.mappings.insert(mid.clone(), tid.clone());
        }
    }
}

impl MessageBatchObserver for OutlookThreads {
    fn before_write(&mut self, message: &mut Message) {
        // Prefer Graph's conversationId so arrival order cannot split a
        // conversation; fall back to header threading without one.
        message.thread_id = Some(
            provider_thread_id(OUTLOOK_THREAD_NAMESPACE, message.thread_id.as_deref())
                .unwrap_or_else(|| compute_thread_id(message, &self.mappings)),
        );
    }

    fn after_write(&mut self, message: &Message) {
        self.record(message);
    }
}

/// Attachment downloads at a time. Graph serves at most four requests at once
/// for one app and mailbox; this leaves one for what the user does meanwhile.
const CONCURRENT_ATTACHMENT_DOWNLOADS: usize = 3;

/// The attachments of a message in a delta page.
enum RemoteAttachments {
    /// The stored files are still the message's attachments.
    Unchanged,
    Files(Vec<crate::parser::AttachmentData>),
}

/// Whether the stored attachments are the ones the server lists.
fn same_attachments(stored: &[Attachment], remote: &[crate::parser::AttachmentMeta]) -> bool {
    let mut stored: Vec<_> = stored
        .iter()
        .map(|a| {
            (
                a.filename.as_str(),
                a.mime_type.as_str(),
                a.size,
                a.is_inline,
            )
        })
        .collect();
    let mut remote: Vec<_> = remote
        .iter()
        .map(|a| {
            let size = i64::try_from(a.size).unwrap_or(i64::MAX);
            (a.filename.as_str(), a.mime_type.as_str(), size, a.is_inline)
        })
        .collect();
    stored.sort_unstable();
    remote.sort_unstable();
    stored == remote
}

impl OutlookSyncWorker {
    #[cfg(test)]
    pub(super) async fn persist_folder_messages_with_attachment_fetch<F, Fut>(
        &self,
        folder: &Folder,
        messages: Vec<Message>,
        notify_new: bool,
        fetch_attachments: F,
    ) -> u32
    where
        F: Fn(String) -> Fut,
        Fut: Future<Output = Result<Vec<crate::parser::AttachmentData>>>,
    {
        self.persist_folder_messages_with(
            folder,
            messages,
            notify_new,
            |_| async { Ok(None) },
            fetch_attachments,
        )
        .await
    }

    /// Whether `message` still has the attachments that are stored for it.
    /// Most changes to a message are to its read state or flag.
    async fn attachments_are_unchanged<L, LFut>(
        &self,
        message: &Message,
        local_id: &str,
        list_attachments: &L,
    ) -> bool
    where
        L: Fn(String) -> LFut,
        LFut: Future<Output = Result<Option<Vec<crate::parser::AttachmentMeta>>>>,
    {
        let store = &self.base.store;
        let Ok(Some(current)) = store.get_message(local_id) else {
            return false;
        };
        if message.is_draft || current.is_draft {
            return false;
        }
        let Ok(stored) = store.list_attachments_by_message(local_id) else {
            return false;
        };
        // The Graph metadata projection omits Content-ID. Only reuse inline
        // files for an unchanged body whose references we can still resolve.
        let Some(mut cids) = crate::provider::outlook::inline_image_cids(&message.body_html_raw)
        else {
            return false;
        };
        if !cids.is_empty() {
            if current.body_html_raw != message.body_html_raw {
                return false;
            }
            for id in stored.iter().filter_map(|a| a.content_id.as_deref()) {
                cids.remove(&pebble_core::normalize_cid(id));
            }
            if !cids.is_empty() {
                return false;
            }
        }
        let on_disk = |attachment: &Attachment| {
            let path = attachment.local_path.as_deref();
            path.is_some_and(|path| {
                std::path::Path::new(path).is_file()
                    && (attachment.content_id.is_none() || std::fs::File::open(path).is_ok())
            })
        };
        if !stored.iter().all(on_disk) {
            return false;
        }
        match list_attachments(message.remote_id.clone()).await {
            Ok(Some(remote)) => same_attachments(&stored, &remote),
            Ok(None) => false,
            Err(e) => {
                debug!(
                    "Could not compare the attachments of Outlook message {}: {e}",
                    message.remote_id
                );
                false
            }
        }
    }

    pub(super) async fn persist_folder_messages_with<L, LFut, F, Fut>(
        &self,
        folder: &Folder,
        messages: Vec<Message>,
        notify_new: bool,
        list_attachments: L,
        fetch_attachments: F,
    ) -> u32
    where
        L: Fn(String) -> LFut,
        LFut: Future<Output = Result<Option<Vec<crate::parser::AttachmentMeta>>>>,
        F: Fn(String) -> Fut,
        Fut: Future<Output = Result<Vec<crate::parser::AttachmentData>>>,
    {
        let remote_ids: Vec<String> = messages.iter().map(|m| m.remote_id.clone()).collect();
        let account_id = self.base.account_id.clone();
        let existing = match blocking_store(&self.base.store, move |store| {
            store.get_existing_message_map_by_remote_ids(&account_id, &remote_ids)
        })
        .await
        {
            Ok(existing) => existing,
            Err(e) => {
                warn!("Failed to look up existing Outlook messages: {e}");
                return u32::try_from(messages.len()).unwrap_or(u32::MAX);
            }
        };
        // Existing messages with queued local operations keep their local
        // flags and folder membership until the operation reaches Graph.
        let pending = match message_ids_with_pending_local_changes(
            &self.base.store,
            &self.base.account_id,
            existing.values().cloned().collect(),
        )
        .await
        {
            Ok(pending) => pending,
            Err(e) => {
                warn!("Failed to look up pending Outlook operations: {e}");
                return u32::try_from(messages.len()).unwrap_or(u32::MAX);
            }
        };

        let ref_ids: Vec<String> = {
            let mut refs = std::collections::HashSet::new();
            for msg in &messages {
                if let Some(irt) = &msg.in_reply_to {
                    for id in irt.split_whitespace() {
                        refs.insert(id.trim().to_string());
                    }
                }
                if let Some(r) = &msg.references_header {
                    for id in r.split_whitespace() {
                        refs.insert(id.trim().to_string());
                    }
                }
            }
            refs.into_iter().collect()
        };

        let account_id = self.base.account_id.clone();
        let mappings = blocking_store(&self.base.store, move |store| {
            Ok(store
                .get_thread_mappings_for_refs(&account_id, &ref_ids)
                .unwrap_or_default())
        })
        .await
        .unwrap_or_default();
        let mut threads = OutlookThreads { mappings };
        let mut failure_count = 0;
        let mut batcher = MessageBatcher::new();

        // One entry per message with attachments, in the order of the page.
        // It runs ahead while the loop below waits for the next entry.
        let (existing_ids, list_attachments, fetch_attachments) =
            (&existing, &list_attachments, &fetch_attachments);
        let downloads = messages
            .iter()
            .filter(|msg| msg.has_attachments)
            .map(|msg| async move {
                if let Some(local_id) = existing_ids.get(&msg.remote_id) {
                    if self
                        .attachments_are_unchanged(msg, local_id, list_attachments)
                        .await
                    {
                        return Ok(RemoteAttachments::Unchanged);
                    }
                }
                fetch_attachments(msg.remote_id.clone())
                    .await
                    .map(RemoteAttachments::Files)
            })
            .collect::<Vec<_>>();
        let mut downloads = std::pin::pin!(
            futures::stream::iter(downloads).buffered(CONCURRENT_ATTACHMENT_DOWNLOADS)
        );

        for msg in &messages {
            // Updates are written one by one, and attachments come over the
            // network. Store what is ready first, to keep the order and not
            // to hold messages back during a download.
            if msg.has_attachments || existing.contains_key(&msg.remote_id) {
                failure_count += self
                    .store_new_batch(batcher.take(), &mut threads, notify_new)
                    .await;
            }
            let remote_attachments = if msg.has_attachments {
                match downloads.next().await {
                    Some(Ok(attachments)) => attachments,
                    Some(Err(e)) => {
                        failure_count += 1;
                        warn!(
                            "Failed to fetch attachments of Outlook message {}: {e}",
                            msg.remote_id
                        );
                        continue;
                    }
                    None => unreachable!("one download per message with attachments"),
                }
            } else {
                RemoteAttachments::Files(Vec::new())
            };
            if let Some(local_id) = existing.get(&msg.remote_id) {
                let current = match self.base.store.get_message(local_id) {
                    Ok(Some(current)) => current,
                    Ok(None) => {
                        failure_count += 1;
                        warn!(
                            "Existing Outlook message {} disappeared before update",
                            msg.remote_id
                        );
                        continue;
                    }
                    Err(e) => {
                        failure_count += 1;
                        warn!("Failed to load Outlook message {}: {e}", msg.remote_id);
                        continue;
                    }
                };
                let attachments = match self.base.store.list_attachments_by_message(local_id) {
                    Ok(attachments) => attachments,
                    Err(e) => {
                        failure_count += 1;
                        warn!(
                            "Failed to load attachments before updating Outlook message {}: {e}",
                            msg.remote_id
                        );
                        continue;
                    }
                };

                let mut updated = msg.clone();
                updated.id = local_id.clone();
                updated.created_at = current.created_at;
                updated.thread_id =
                    provider_thread_id(OUTLOOK_THREAD_NAMESPACE, msg.thread_id.as_deref())
                        .or(current.thread_id.clone());
                let folder_ids = if pending.contains(local_id) {
                    updated.is_read = current.is_read;
                    updated.is_starred = current.is_starred;
                    match self.base.store.get_message_folder_ids(local_id) {
                        Ok(folder_ids) => folder_ids,
                        Err(e) => {
                            failure_count += 1;
                            warn!(
                                "Failed to load folders of Outlook message {}: {e}",
                                msg.remote_id
                            );
                            continue;
                        }
                    }
                } else {
                    vec![folder.id.clone()]
                };
                // Files written below are removed again if the update fails;
                // files that were there before must stay.
                let mut staged = Vec::new();
                let replacement_attachments = match remote_attachments {
                    RemoteAttachments::Unchanged => attachments.clone(),
                    RemoteAttachments::Files(files) => {
                        match stage_message_attachments_async(
                            self.base.attachments_dir.clone(),
                            local_id.clone(),
                            files,
                        )
                        .await
                        {
                            Ok(attachments) => {
                                staged.clone_from(&attachments);
                                attachments
                            }
                            Err(e) => {
                                failure_count += 1;
                                warn!(
                                    "Failed to stage Outlook attachments for existing message {}: {e}",
                                    msg.remote_id
                                );
                                continue;
                            }
                        }
                    }
                };
                if let Err(e) = self.base.store.replace_message_with_attachments(
                    &updated,
                    &folder_ids,
                    &replacement_attachments,
                ) {
                    cleanup_staged_attachment_files(&staged);
                    failure_count += 1;
                    warn!("Failed to update Outlook message {}: {e}", msg.remote_id);
                    continue;
                }

                for attachment in &attachments {
                    let Some(path) = attachment.local_path.as_deref() else {
                        continue;
                    };
                    match self.base.store.is_attachment_local_path_referenced(path) {
                        Ok(false) => {
                            if let Err(e) = std::fs::remove_file(path) {
                                if e.kind() != std::io::ErrorKind::NotFound {
                                    warn!(
                                        "Failed to remove obsolete Outlook attachment {path}: {e}"
                                    );
                                }
                            }
                        }
                        Ok(true) => {}
                        Err(e) => {
                            warn!("Failed to check Outlook attachment path reference {path}: {e}")
                        }
                    }
                }

                threads.record(&updated);
                // Update of an already-stored message: re-index only; never
                // surface as new mail or re-run user rules on it.
                let updated_id = updated.id.clone();
                self.base.emit_message(StoredMessage {
                    message: updated,
                    folder_ids: folder_ids.clone(),
                    notify: false,
                    reconciliation: true,
                    signals: Default::default(),
                });
                self.base.emit_list_refresh(folder_ids, vec![updated_id]);
                continue;
            }

            let attachments = match remote_attachments {
                RemoteAttachments::Files(files) => files,
                RemoteAttachments::Unchanged => unreachable!("a new message has no stored files"),
            };
            let ready = batcher.push(NewMessage {
                message: msg.clone(),
                folder_ids: vec![folder.id.clone()],
                attachments,
                remote_size: 0,
                context: (),
            });
            failure_count += self.store_new_batch(ready, &mut threads, notify_new).await;
        }
        failure_count += self
            .store_new_batch(batcher.take(), &mut threads, notify_new)
            .await;

        failure_count
    }

    /// Write one batch of new messages and announce what was committed.
    /// Returns the number of messages that failed.
    async fn store_new_batch(
        &self,
        batch: Vec<NewMessage<()>>,
        threads: &mut OutlookThreads,
        notify_new: bool,
    ) -> u32 {
        let mut failure_count = 0;
        for stored in
            store_new_messages(&self.base.store, &self.base.attachments_dir, batch, threads).await
        {
            match stored.result {
                Ok((message, folder_ids)) => self.base.emit_message(StoredMessage {
                    message,
                    folder_ids,
                    notify: notify_new,
                    reconciliation: false,
                    signals: Default::default(),
                }),
                Err(e) => {
                    warn!("Failed to store Outlook message atomically: {e}");
                    failure_count += 1;
                }
            }
        }
        failure_count
    }

    pub(super) async fn save_outlook_folder_state(
        &self,
        folder: &Folder,
        state: String,
    ) -> Result<()> {
        let account_id = self.base.account_id.clone();
        let folder_id = folder.id.clone();
        blocking_store(&self.base.store, move |store| {
            store.set_folder_sync_state(&account_id, &folder_id, &state)
        })
        .await
    }
}
