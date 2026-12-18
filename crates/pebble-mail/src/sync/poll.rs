use super::*;

impl SyncWorker {
    /// Poll all folders for new messages since the highest known UID.
    pub async fn poll_new_messages(&self) -> Result<()> {
        self.poll_new_messages_for_scope("poll", ImapPollScope::Realtime)
            .await
    }

    pub(super) async fn poll_new_messages_for_scope(
        &self,
        phase: &str,
        scope: ImapPollScope,
    ) -> Result<()> {
        self.base.emit_sync_started(phase);
        let result = self.poll_new_messages_inner(scope).await;
        match &result {
            Ok(()) => self.base.emit_sync_completed(phase),
            Err(e) => self.base.emit_sync_error(phase, &e.to_string()),
        }
        result
    }

    pub(super) async fn poll_new_messages_inner(&self, scope: ImapPollScope) -> Result<()> {
        let folders = self.base.store.list_folders(&self.base.account_id)?;
        if folders.is_empty() {
            return Ok(());
        }

        let mut first_recovered_error = None;
        for folder in folders
            .iter()
            .filter(|folder| should_poll_imap_folder_for_scope(folder, scope))
        {
            if let Some(e) = self.poll_imap_folder_with_reconnect(folder).await {
                if first_recovered_error.is_none() {
                    first_recovered_error = Some(e);
                }
            }
        }

        if let Some(e) = first_recovered_error {
            return Err(e);
        }

        Ok(())
    }

    pub(super) async fn poll_imap_folder_with_reconnect(
        &self,
        folder: &pebble_core::Folder,
    ) -> Option<PebbleError> {
        match self.poll_imap_folder_once(folder).await {
            Ok(()) => None,
            Err(e) if is_missing_imap_mailbox_error(&e) => {
                debug!(
                    "Skipping unavailable IMAP folder {} ({}) for account {}: {}",
                    folder.name, folder.remote_id, self.base.account_id, e
                );
                None
            }
            Err(e) if is_retryable_imap_connection_error(&e) => {
                warn!(
                    "IMAP connection failed while polling folder {} account {}; reconnecting before retry: {}",
                    folder.name, self.base.account_id, e
                );
                let _ = self.provider.disconnect().await;
                match self.provider.connect().await {
                    Ok(()) => {
                        if let Err(retry_error) = self.poll_imap_folder_once(folder).await {
                            warn!(
                                "Poll retry failed for folder {} account {} after reconnect: {}",
                                folder.name, self.base.account_id, retry_error
                            );
                            self.base.emit_error(
                                "poll",
                                &format!(
                                    "Poll retry failed for folder {}: {}",
                                    folder.name, retry_error
                                ),
                            );
                            if is_retryable_imap_connection_error(&retry_error) {
                                return Some(retry_error);
                            }
                        }
                        None
                    }
                    Err(reconnect_error) => {
                        warn!(
                            "Reconnect failed while polling folder {} account {}: {}",
                            folder.name, self.base.account_id, reconnect_error
                        );
                        Some(reconnect_error)
                    }
                }
            }
            Err(e) => {
                warn!(
                    "Poll failed for folder {} account {}: {}",
                    folder.name, self.base.account_id, e
                );
                self.base.emit_error(
                    "poll",
                    &format!("Poll failed for folder {}: {}", folder.name, e),
                );
                None
            }
        }
    }

    pub(super) async fn poll_imap_folder_once(&self, folder: &pebble_core::Folder) -> Result<()> {
        if !should_attempt_imap_remote_folder(folder) {
            debug!(
                "Skipping local-only IMAP folder {} ({}) during poll",
                folder.name, folder.remote_id
            );
            return Ok(());
        }

        let (count, _) = self
            .sync_imap_folder_with_cursor(folder, Some(true))
            .await?;
        if count > 0 {
            info!(
                "Polled {} new messages from {} for account {}",
                count, folder.name, self.base.account_id
            );
        }
        Ok(())
    }

    /// Reconcile a folder: detect flag changes and server-side deletions.
    ///
    /// When the server supports CONDSTORE (RFC 4551), this method first checks
    /// the mailbox HIGHESTMODSEQ against the stored value. If they match, no
    /// flags have changed and the expensive full flag fetch is skipped entirely.
    /// When they differ (or on the first sync), a full flag fetch is performed
    /// and the new MODSEQ is persisted in the cursor.
    pub(super) async fn reconcile_folder(&self, folder: &pebble_core::Folder) -> Result<()> {
        match self.reconcile_folder_once(folder).await {
            Ok(()) => Ok(()),
            Err(e) if is_missing_imap_mailbox_error(&e) => {
                debug!(
                    "Skipping unavailable IMAP folder {} ({}) during reconcile for account {}: {}",
                    folder.name, folder.remote_id, self.base.account_id, e
                );
                Ok(())
            }
            Err(e) if is_retryable_imap_connection_error(&e) => {
                warn!(
                    "IMAP connection failed while reconciling folder {} account {}; reconnecting before retry: {}",
                    folder.name, self.base.account_id, e
                );
                let _ = self.provider.disconnect().await;
                self.provider.connect().await?;
                self.reconcile_folder_once(folder).await
            }
            Err(e) => Err(e),
        }
    }

    /// Read and star changes made in another client (#120). One SELECT
    /// tells whether anything in the Inbox changed since flags were last
    /// applied; only then is the Inbox reconciled, which with CONDSTORE
    /// fetches just the changed messages. Returns whether it reconciled.
    pub(super) async fn sync_inbox_flags(&self) -> Result<bool> {
        let account_id = self.base.account_id.clone();
        let folders = blocking_store(&self.base.store, move |store| {
            store.list_folders(&account_id)
        })
        .await?;
        let Some(inbox) = folders
            .into_iter()
            .find(|folder| folder.role == Some(pebble_core::FolderRole::Inbox))
        else {
            return Ok(false);
        };
        if Self::is_local_folder(&inbox) {
            return Ok(false);
        }
        let cursor = self.stored_imap_folder_cursor_async(&inbox).await?;
        let status = self
            .provider
            .inner()
            .get_mailbox_status(&inbox.remote_id)
            .await?;
        if !inbox_flags_may_have_changed(cursor.highest_modseq, status.highest_modseq) {
            return Ok(false);
        }
        self.reconcile_folder(&inbox).await?;
        Ok(true)
    }

    pub(super) async fn reconcile_folder_once(&self, folder: &pebble_core::Folder) -> Result<()> {
        // Skip local-only folders
        if Self::is_local_folder(folder) {
            return Ok(());
        }

        // Step 1: Get local state
        let account_id = self.base.account_id.clone();
        let folder_id = folder.id.clone();
        let local_state = blocking_store(&self.base.store, move |store| {
            store.list_remote_ids_by_folder(&account_id, &folder_id)
        })
        .await?;
        let cursor = self.stored_imap_folder_cursor_async(folder).await?;
        let account_id = self.base.account_id.clone();
        let folder_id = folder.id.clone();
        let tombstones = blocking_store(&self.base.store, move |store| {
            store.list_soft_deleted_imap_uids_by_folder(&account_id, &folder_id)
        })
        .await?;
        let recheck_tombstones = !cursor.tombstones_verified && !tombstones.is_empty();
        if !should_run_imap_deletion_diff(0, local_state.len()) && !recheck_tombstones {
            return Ok(());
        }
        let stored_modseq = cursor.highest_modseq.unwrap_or(0);

        // One SELECT gives UIDVALIDITY, HIGHESTMODSEQ, EXISTS and UIDNEXT.
        let status = self
            .provider
            .inner()
            .get_mailbox_status(&folder.remote_id)
            .await?;
        if imap_uidvalidity_changed(cursor.uidvalidity, status.uid_validity.map(u64::from)) {
            debug!(
                "UIDVALIDITY changed for {}; leaving reconcile to the next poll",
                folder.name
            );
            return Ok(());
        }

        // Step 2: flags. With CONDSTORE only messages changed since the
        // stored MODSEQ are fetched; otherwise flags for the local UIDs are
        // fetched using compressed UID ranges.
        let remote_flags: Option<(Vec<RemoteFlagState>, u64)> = match status.highest_modseq {
            Some(server_modseq) if reconcile::can_skip_reconcile(stored_modseq, server_modseq) => {
                debug!(
                    "CONDSTORE: HIGHESTMODSEQ unchanged ({}), skipping flag reconcile for {}",
                    server_modseq, folder.name
                );
                None
            }
            Some(server_modseq) if stored_modseq > 0 => {
                match self
                    .provider
                    .inner()
                    .fetch_flags_changed_since(&folder.remote_id, stored_modseq)
                    .await
                {
                    Ok((changed, _)) => {
                        debug!(
                            "CONDSTORE: {} flag changes since MODSEQ {} in {}",
                            changed.len(),
                            stored_modseq,
                            folder.name
                        );
                        Some((changed, server_modseq))
                    }
                    Err(e) => {
                        warn!(
                            "CHANGEDSINCE fetch failed for {}, falling back to a full flag fetch: {}",
                            folder.name, e
                        );
                        let uids = local_uids(&local_state);
                        let (flags, _) = self
                            .provider
                            .inner()
                            .fetch_flags_with_modseq(&folder.remote_id, &uids)
                            .await?;
                        Some((flags, server_modseq))
                    }
                }
            }
            server_modseq => {
                let uids = local_uids(&local_state);
                let (flags, _) = self
                    .provider
                    .inner()
                    .fetch_flags_with_modseq(&folder.remote_id, &uids)
                    .await?;
                Some((flags, server_modseq.unwrap_or(0)))
            }
        };

        let mut new_modseq = None;
        if let Some((remote_flags, server_modseq)) = remote_flags {
            // Step 3: Compute and apply flag diff, leaving messages with
            // queued local changes alone until they reach the server.
            let (flag_changes, deferred) = reconcile::flag_diff_deferring_recent(
                &local_state,
                &remote_flags,
                pebble_core::now_timestamp(),
            );
            let pending = message_ids_with_pending_local_changes(
                &self.base.store,
                &self.base.account_id,
                flag_changes.iter().map(|(id, _, _)| id.clone()).collect(),
            )
            .await?;
            let flag_changes: Vec<_> = flag_changes
                .into_iter()
                .filter(|(id, _, _)| !pending.contains(id))
                .collect();
            if !flag_changes.is_empty() {
                info!(
                    "Applying {} flag changes for folder {}",
                    flag_changes.len(),
                    folder.name
                );
                let changed_ids: Vec<String> =
                    flag_changes.iter().map(|(id, _, _)| id.clone()).collect();
                blocking_store(&self.base.store, move |store| {
                    store.bulk_update_flags(&flag_changes)
                })
                .await?;
                // Open lists and unread counts refresh now rather than at
                // the end of the pass (#120); the Inbox flag check has no
                // pass end at all.
                self.base
                    .emit_list_refresh(vec![folder.id.clone()], changed_ids);
            }
            // Advance MODSEQ only when every server change was applied, so
            // skipped messages (queued local changes, or touched in the last
            // minute) are looked at again on the next pass.
            if pending.is_empty() && deferred == 0 && server_modseq > 0 {
                new_modseq = Some(server_modseq);
            }
        }

        // Step 4: Detect deletions. Skipped when EXISTS/UIDNEXT prove that
        // nothing was expunged since the last verification; otherwise only
        // the local UIDs (plus soft-deleted ones, see below) are checked, in
        // compressed chunks.
        let mut new_baseline = None;
        let mut tombstones_verified = false;
        if recheck_tombstones
            || imap_deletion_check_needed(cursor.deletion_baseline, status.exists, status.uid_next)
        {
            let live_uids = local_uids(&local_state);
            let mut uids = live_uids.clone();
            uids.extend(tombstones.iter().map(|(_, uid)| *uid));
            uids.sort_unstable();
            uids.dedup();
            let mut server_uids = self
                .provider
                .inner()
                .existing_uids_among(&folder.remote_id, &uids)
                .await?;
            let local_remote_ids: Vec<(String, String)> = local_state
                .iter()
                .map(|(id, rid, _, _, _)| (id.clone(), rid.clone()))
                .collect();
            let mut deleted = reconcile::detect_deletions(&local_remote_ids, &server_uids);
            if imap_deletion_needs_second_look(deleted.len(), local_state.len(), status.exists) {
                // Every local message gone while the mailbox is not empty is
                // what a garbled server reply looks like. Ask again and keep
                // anything either answer saw.
                warn!(
                    "Reconcile of {} would remove all {} local messages while the server reports {} present; verifying again",
                    folder.name,
                    local_state.len(),
                    status.exists
                );
                let second = self
                    .provider
                    .inner()
                    .existing_uids_among(&folder.remote_id, &live_uids)
                    .await?;
                server_uids.extend(second);
                server_uids.sort_unstable();
                server_uids.dedup();
                deleted = reconcile::detect_deletions(&local_remote_ids, &server_uids);
            }

            // Soft-deleted messages whose UID the server still has were
            // removed by mistake; bring them back unless a local change for
            // them is still queued.
            let present: HashSet<u32> = server_uids.iter().copied().collect();
            let wrongly_deleted: Vec<String> = tombstones
                .iter()
                .filter(|(_, uid)| present.contains(uid))
                .map(|(id, _)| id.clone())
                .collect();
            let pending_restore = message_ids_with_pending_local_changes(
                &self.base.store,
                &self.base.account_id,
                wrongly_deleted.clone(),
            )
            .await?;
            let wrongly_deleted: Vec<String> = wrongly_deleted
                .into_iter()
                .filter(|id| !pending_restore.contains(id))
                .collect();
            if !wrongly_deleted.is_empty() {
                self.restore_wrongly_deleted(folder, &tombstones, wrongly_deleted)
                    .await?;
            }
            tombstones_verified = true;
            let pending = message_ids_with_pending_local_changes(
                &self.base.store,
                &self.base.account_id,
                deleted.clone(),
            )
            .await?;
            let deleted: Vec<String> = deleted
                .into_iter()
                .filter(|id| !pending.contains(id))
                .collect();
            if !deleted.is_empty() {
                info!(
                    "Soft-deleting {} server-removed messages from {}",
                    deleted.len(),
                    folder.name
                );
                blocking_store(&self.base.store, move |store| {
                    store.bulk_soft_delete(&deleted)
                })
                .await?;
            }
            if pending.is_empty() {
                new_baseline = status.uid_next.map(|uid_next| ImapDeletionBaseline {
                    exists: status.exists,
                    uid_next,
                });
            }
        } else if let Some(uid_next) = status.uid_next {
            new_baseline = Some(ImapDeletionBaseline {
                exists: status.exists,
                uid_next,
            });
        }

        // Step 5: Persist reconcile progress without touching fields owned by
        // polling (last_uid, backfill, retry list).
        let mark_tombstones_verified = tombstones_verified && !cursor.tombstones_verified;
        if new_modseq.is_some() || new_baseline.is_some() || mark_tombstones_verified {
            self.update_folder_cursor_reconcile_state(
                folder,
                new_modseq,
                new_baseline,
                mark_tombstones_verified,
            )
            .await?;
        }

        Ok(())
    }

    /// Bring back soft-deleted messages whose UID the server still has.
    ///
    /// Their flags may have changed while they were deleted, and the flag
    /// pass above only covers live rows (and may already have advanced
    /// MODSEQ past those changes), so the server's current flags are fetched
    /// and written with the restore. Restored messages are re-indexed for
    /// search, durably through `search_pending` and live through a
    /// reconciliation event.
    async fn restore_wrongly_deleted(
        &self,
        folder: &pebble_core::Folder,
        tombstones: &[(String, u32)],
        message_ids: Vec<String>,
    ) -> Result<()> {
        let wanted: HashSet<String> = message_ids.into_iter().collect();
        let uid_by_id: Vec<(String, u32)> = tombstones
            .iter()
            .filter(|(id, _)| wanted.contains(id))
            .cloned()
            .collect();
        let uids: Vec<u32> = uid_by_id.iter().map(|(_, uid)| *uid).collect();
        let (flags, _) = self
            .provider
            .inner()
            .fetch_flags_with_modseq(&folder.remote_id, &uids)
            .await?;
        let flags_by_uid: std::collections::HashMap<u32, (bool, bool)> = flags
            .into_iter()
            .map(|(uid, is_read, is_starred)| (uid, (is_read, is_starred)))
            .collect();
        // A UID missing from the FETCH was expunged since the search: leave
        // that message deleted.
        let restores: Vec<(String, bool, bool)> = uid_by_id
            .into_iter()
            .filter_map(|(id, uid)| {
                flags_by_uid
                    .get(&uid)
                    .map(|&(is_read, is_starred)| (id, is_read, is_starred))
            })
            .collect();
        if restores.is_empty() {
            return Ok(());
        }
        let restored = blocking_store(&self.base.store, move |store| {
            store.bulk_restore_soft_deleted(&restores)
        })
        .await?;
        if restored.is_empty() {
            return Ok(());
        }
        info!(
            "Restored {} messages in {} that the server still has",
            restored.len(),
            folder.name
        );
        let store = Arc::clone(&self.base.store);
        let reindex = tokio::task::spawn_blocking(move || -> Result<Vec<StoredMessage>> {
            let mut events = Vec::with_capacity(restored.len());
            for message_id in &restored {
                if let Some(message) = store.get_message(message_id)? {
                    events.push(StoredMessage {
                        folder_ids: store.get_message_folder_ids(message_id)?,
                        message,
                        notify: false,
                        reconciliation: true,
                        signals: Default::default(),
                    });
                }
            }
            Ok(events)
        })
        .await
        .map_err(|e| PebbleError::Internal(format!("spawn_blocking: {e}")))??;
        for event in reindex {
            self.base.emit_message(event);
        }
        Ok(())
    }

    /// Update the reconcile-owned parts of one folder cursor.
    pub(super) async fn update_folder_cursor_reconcile_state(
        &self,
        folder: &pebble_core::Folder,
        new_modseq: Option<u64>,
        new_baseline: Option<ImapDeletionBaseline>,
        tombstones_verified: bool,
    ) -> Result<()> {
        let mut cursor = self.stored_imap_folder_cursor_async(folder).await?;
        if let Some(modseq) = new_modseq {
            set_imap_cursor_modseq(&mut cursor, modseq);
        }
        if new_baseline.is_some() {
            cursor.deletion_baseline = new_baseline;
        }
        if tombstones_verified {
            cursor.tombstones_verified = true;
        }
        let state = serialize_imap_folder_cursor(&cursor).ok_or_else(|| {
            PebbleError::Internal("Failed to serialize IMAP folder sync cursor".to_string())
        })?;
        let account_id = self.base.account_id.clone();
        let folder_id = folder.id.clone();
        blocking_store(&self.base.store, move |store| {
            store.set_folder_sync_state(&account_id, &folder_id, &state)
        })
        .await
    }
}

/// Whether the Inbox flag check has to look closer. Without a HIGHESTMODSEQ
/// (no CONDSTORE, or a NOMODSEQ mailbox) there is nothing cheap to compare,
/// so flags wait for the full reconcile instead of being fetched every time.
pub(super) fn inbox_flags_may_have_changed(stored: Option<u64>, server: Option<u64>) -> bool {
    match server {
        Some(server) => !reconcile::can_skip_reconcile(stored.unwrap_or(0), server),
        None => false,
    }
}
