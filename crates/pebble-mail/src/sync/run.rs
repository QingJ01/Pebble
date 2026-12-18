use super::*;

impl SyncWorker {
    pub(super) fn spawn_idle_watcher(
        account_id: String,
        idle_provider: Arc<ImapMailProvider>,
        inbox_remote_id: String,
        configured_idle_wait_secs: u64,
        mut stop_rx: watch::Receiver<bool>,
        trigger_tx: mpsc::UnboundedSender<ImapWorkerTrigger>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let idle_wait = tokio::time::Duration::from_secs(
                crate::idle::recommended_idle_wait_secs(configured_idle_wait_secs),
            );
            let mut backoff = SyncBackoff::new();
            let mut connected = false;

            loop {
                if *stop_rx.borrow() {
                    break;
                }

                if backoff.is_circuit_open() {
                    let delay = backoff.current_delay();
                    warn!(
                        "IMAP IDLE watcher circuit open for account {} ({} failures), waiting {:?}",
                        account_id,
                        backoff.failure_count(),
                        delay
                    );
                    match tokio::time::timeout(delay, stop_rx.changed()).await {
                        Ok(Ok(())) if *stop_rx.borrow() => break,
                        _ => {}
                    }
                    continue;
                }

                if !connected {
                    match idle_provider.connect().await {
                        Ok(()) => {
                            connected = true;
                            backoff.record_success();
                        }
                        Err(e) => {
                            warn!(
                                "Failed to connect IMAP IDLE watcher for account {account_id}: {e}"
                            );
                            let delay = backoff.record_failure();
                            match tokio::time::timeout(delay, stop_rx.changed()).await {
                                Ok(Ok(())) if *stop_rx.borrow() => break,
                                _ => {}
                            }
                            continue;
                        }
                    }
                }

                let idle_result = tokio::select! {
                    result = idle_provider.inner().idle_wait(&inbox_remote_id, idle_wait) => Some(result),
                    changed = stop_rx.changed() => {
                        match changed {
                            Ok(()) if *stop_rx.borrow() => None,
                            _ => continue,
                        }
                    }
                };

                let Some(idle_result) = idle_result else {
                    break;
                };

                match idle_result {
                    Ok(crate::idle::IdleEvent::NewMail) => {
                        let _ = trigger_tx.send(ImapWorkerTrigger::ProviderPush);
                        backoff.record_success();
                    }
                    Ok(crate::idle::IdleEvent::Timeout) => {
                        debug!("IMAP IDLE timeout for account {account_id}; re-entering IDLE");
                        backoff.record_success();
                    }
                    Ok(crate::idle::IdleEvent::Error(e)) => {
                        warn!("IMAP IDLE watcher error for account {account_id}: {e}");
                        let _ = idle_provider.disconnect().await;
                        connected = false;
                        let delay = backoff.record_failure();
                        match tokio::time::timeout(delay, stop_rx.changed()).await {
                            Ok(Ok(())) if *stop_rx.borrow() => break,
                            _ => {}
                        }
                    }
                    Err(e) => {
                        warn!("IMAP IDLE watcher failed for account {account_id}: {e}");
                        let _ = idle_provider.disconnect().await;
                        connected = false;
                        let delay = backoff.record_failure();
                        match tokio::time::timeout(delay, stop_rx.changed()).await {
                            Ok(Ok(())) if *stop_rx.borrow() => break,
                            _ => {}
                        }
                    }
                }
            }

            let _ = idle_provider.disconnect().await;
            info!("IMAP IDLE watcher stopped for account {account_id}");
        })
    }

    /// Run the sync worker loop until the stop signal is received.
    pub async fn run(
        &self,
        config: SyncConfig,
        trigger_rx: Option<mpsc::UnboundedReceiver<SyncTrigger>>,
    ) {
        let mut stop_rx = self.stop_rx.clone();
        let mut trigger_rx = trigger_rx;
        let mut runtime = RealtimeRuntimeState::new(Duration::from_secs(60), Instant::now());

        // Connect and do initial sync. A long-running worker retries a
        // network failure with backoff: at login the network, DNS or a local
        // proxy is often not ready yet, and a worker that gave up here left
        // the account unsynced until the window was focused again, so mail
        // that arrived meanwhile never notified (#152). A rejected login,
        // or a one-shot sync, still ends the worker here.
        let mut connect_backoff = SyncBackoff::new();
        let startup = connect_until_ready(
            || self.provider.connect(),
            |error| {
                error!(
                    "Failed to connect for account {}: {}",
                    self.base.account_id, error
                );
                self.base
                    .emit_error("connection", &format!("Failed to connect: {}", error));
                self.base.emit_sync_error("connection", &error.to_string());
                if config.manual_only() || !is_retryable_startup_connect_error(error) {
                    return None;
                }
                let delay = connect_backoff.record_failure();
                info!(
                    "Retrying IMAP connection for account {} in {:?}",
                    self.base.account_id, delay
                );
                Some(delay)
            },
            &mut stop_rx,
            &mut trigger_rx,
            &mut runtime,
        )
        .await;
        match startup {
            StartupConnect::Connected => {}
            StartupConnect::GaveUp => return,
            StartupConnect::Stopped => {
                info!("Sync worker stopping for account {}", self.base.account_id);
                return;
            }
        }

        self.base.emit_sync_started("initial");
        let initial_sync_succeeded = match self.initial_sync().await {
            Ok(()) => {
                self.base.emit_sync_completed("initial");
                true
            }
            Err(e) => {
                error!(
                    "Initial sync failed for account {}: {}",
                    self.base.account_id, e
                );
                self.base
                    .emit_error("sync", &format!("Initial sync failed: {}", e));
                self.base.emit_sync_error("initial", &e.to_string());
                false
            }
        };
        self.base.rethread_legacy_threads_once().await;

        if config.manual_only() {
            info!("Manual sync completed for account {}", self.base.account_id);
            let _ = self.provider.disconnect().await;
            return;
        }

        let poll_policy = imap_poll_policy(&config);
        let reconcile_interval = tokio::time::Duration::from_secs(config.reconcile_interval_secs);

        let mut reconcile_ticker = tokio::time::interval_at(
            tokio::time::Instant::from_std(first_reconcile_deadline(
                Instant::now(),
                reconcile_interval,
            )),
            reconcile_interval,
        );
        reconcile_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        let supports_idle = self.provider.inner().supports_idle().await;
        if supports_idle {
            info!("IMAP IDLE supported for account {}", self.base.account_id);
            self.base
                .emit_runtime_status(SyncRuntimeStatus::ImapIdleAvailable);
        } else {
            info!(
                "IMAP IDLE not supported for account {}, using polling",
                self.base.account_id
            );
            self.base
                .emit_runtime_status(SyncRuntimeStatus::ImapPollingFallback);
        }

        let supports_condstore = self.provider.inner().supports_condstore().await;
        if supports_condstore {
            info!("CONDSTORE supported for account {}", self.base.account_id);
        } else {
            debug!(
                "CONDSTORE not supported for account {}",
                self.base.account_id
            );
        }
        // Read and star changes made in another client: neither IDLE nor the
        // inbox check (both only look for new UIDs) notices them, so with
        // CONDSTORE the Inbox's HIGHESTMODSEQ is compared on its own timer
        // (#120). Without CONDSTORE they wait for the full reconcile.
        let inbox_flag_check_interval =
            Duration::from_secs(config.inbox_flag_check_interval_secs.max(1));
        let mut inbox_flag_ticker = tokio::time::interval_at(
            tokio::time::Instant::now() + inbox_flag_check_interval,
            inbox_flag_check_interval,
        );
        inbox_flag_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        let mut last_exists: Option<crate::idle::MailboxUidState> = None;
        let mut backoff = SyncBackoff::new();
        let (idle_trigger_tx, mut idle_trigger_rx) = mpsc::unbounded_channel();
        let mut idle_watcher = None;

        if supports_idle {
            match self.base.store.list_folders(&self.base.account_id) {
                Ok(folders) => {
                    if let Some(inbox) = folders
                        .iter()
                        .find(|f| f.role == Some(pebble_core::FolderRole::Inbox))
                    {
                        idle_watcher = Some(Self::spawn_idle_watcher(
                            self.base.account_id.clone(),
                            Arc::clone(&self.idle_provider),
                            inbox.remote_id.clone(),
                            config.poll_interval_secs,
                            self.stop_rx.clone(),
                            idle_trigger_tx.clone(),
                        ));
                    } else {
                        warn!(
                            "IMAP IDLE supported for account {}, but no Inbox folder was available; using polling",
                            self.base.account_id
                        );
                    }
                }
                Err(e) => {
                    warn!(
                        "Failed to load folders before starting IMAP IDLE for account {}: {}; using polling",
                        self.base.account_id, e
                    );
                }
            }
        }
        drop(idle_trigger_tx);
        let mut idle_watcher_active = idle_watcher.is_some();
        // The inbox check below also runs while IDLE is active, less often:
        // a server that accepts IDLE but never reports new mail, or an IDLE
        // connection that died quietly, used to leave new mail waiting for
        // the 15-minute reconcile or for the window to be focused, and mail
        // synced while the window has focus does not notify (#152).
        let idle_check_interval = Duration::from_secs(config.idle_check_interval_secs);
        let mut polling_baseline_trusted = false;
        if can_seed_imap_polling_baseline_after_startup(initial_sync_succeeded) {
            polling_baseline_trusted = self.refresh_inbox_local_uid_baseline(&mut last_exists);
        }

        // When the next inbox check is due. It outlives each pass of the
        // loop: a timer made afresh every pass restarts whenever another
        // branch fires, so with the minute flag check an inbox check of a
        // minute or more never came.
        let mut inbox_check_at: Option<tokio::time::Instant> = None;
        loop {
            let next_poll_delay = imap_inbox_check_delay(
                &poll_policy,
                runtime.context(backoff.failure_count(), Instant::now()),
                idle_watcher_active.then_some(idle_check_interval),
            );
            let check_at =
                next_inbox_check_at(inbox_check_at, tokio::time::Instant::now(), next_poll_delay);
            inbox_check_at = Some(check_at);

            tokio::select! {
                _ = tokio::time::sleep_until(check_at) => {
                    inbox_check_at = None;
                    if backoff.is_circuit_open() {
                        warn!(
                            "Circuit open for account {} ({} consecutive failures); attempting half-open poll after scheduled delay",
                            self.base.account_id, backoff.failure_count()
                        );
                    }

                    if !polling_baseline_trusted {
                        match self.poll_new_messages().await {
                            Ok(()) => {
                                backoff.record_success();
                                polling_baseline_trusted =
                                    self.refresh_inbox_local_uid_baseline(&mut last_exists);
                            }
                            Err(e) => {
                                warn!("Catch-up poll before IMAP baseline refresh failed for account {}: {}", self.base.account_id, e);
                                self.base.emit_error("poll", &format!("Catch-up poll before IMAP baseline refresh failed: {}", e));
                                backoff.record_failure();
                            }
                        }
                        continue;
                    }

                    // Quick check if mailbox has changes before doing full poll
                    let folders = match self.base.store.list_folders(&self.base.account_id) {
                        Ok(f) => f,
                        Err(_) => {
                            backoff.record_failure();
                            continue;
                        }
                    };
                    if let Some(inbox) = folders.iter().find(|f| f.role == Some(pebble_core::FolderRole::Inbox)) {
                        match crate::idle::check_for_changes_with_idle(self.provider.inner(), &inbox.remote_id, &mut last_exists, false).await {
                            Ok(crate::idle::IdleEvent::NewMail) => {
                                if idle_watcher_active {
                                    info!(
                                        "Inbox check found new mail for account {} that IMAP IDLE did not report",
                                        self.base.account_id
                                    );
                                }
                                if let Err(e) = self.poll_new_messages().await {
                                    warn!("Poll error for account {}: {}", self.base.account_id, e);
                                    self.base.emit_error("poll", &format!("Poll error: {}", e));
                                    backoff.record_failure();
                                } else {
                                    backoff.record_success();
                                    polling_baseline_trusted =
                                        self.refresh_inbox_local_uid_baseline(&mut last_exists);
                                }
                            }
                            Ok(crate::idle::IdleEvent::Timeout) => {
                                debug!("No changes detected for account {}", self.base.account_id);
                                backoff.record_success();
                            }
                            Ok(crate::idle::IdleEvent::Error(e)) => {
                                warn!("IDLE check error for account {}: {}", self.base.account_id, e);
                                let _ = self.provider.disconnect().await;
                                let recovery_error = match self.provider.connect().await {
                                    Ok(()) => match self.poll_new_messages().await {
                                        Ok(()) => {
                                            polling_baseline_trusted = self
                                                .refresh_inbox_local_uid_baseline(&mut last_exists);
                                            None
                                        }
                                        Err(poll_error) => {
                                            warn!(
                                                "Poll after idle check reconnect failed for account {}: {}",
                                                self.base.account_id, poll_error
                                            );
                                            idle_check_recovery_user_error(
                                                None,
                                                Some(poll_error.to_string()),
                                            )
                                        }
                                    },
                                    Err(reconnect_error) => {
                                        warn!(
                                            "Reconnect after idle check failed for account {}: {}",
                                            self.base.account_id, reconnect_error
                                        );
                                        idle_check_recovery_user_error(
                                            Some(reconnect_error.to_string()),
                                            None,
                                        )
                                    }
                                };
                                if let Some((error_type, message)) = recovery_error {
                                    self.base.emit_error(error_type, &message);
                                    backoff.record_failure();
                                } else {
                                    backoff.record_success();
                                }
                            }
                            Err(e) => {
                                warn!("IDLE check failed for account {}: {}", self.base.account_id, e);
                                self.base.emit_error("idle", &format!("IDLE check failed: {}", e));
                                backoff.record_failure();
                            }
                        }
                    }
                }
                trigger = idle_trigger_rx.recv(), if idle_watcher_active => {
                    match trigger {
                        Some(ImapWorkerTrigger::ProviderPush) => {
                            runtime.record_trigger(SyncTrigger::ProviderPush, Instant::now());
                            if backoff.is_circuit_open() {
                                debug!(
                                    "Ignoring IMAP provider push while circuit is open for account {}",
                                    self.base.account_id
                                );
                                continue;
                            }

                            if let Err(e) = self.poll_new_messages().await {
                                warn!("Provider push poll error for account {}: {}", self.base.account_id, e);
                                self.base.emit_error("poll", &format!("Provider push poll error: {}", e));
                                backoff.record_failure();
                            } else {
                                backoff.record_success();
                                polling_baseline_trusted =
                                    self.refresh_inbox_local_uid_baseline(&mut last_exists);
                            }
                        }
                        None => {
                            warn!(
                                "IMAP IDLE watcher exited for account {}; falling back to polling",
                                self.base.account_id
                            );
                            idle_watcher_active = false;
                            let catch_up_succeeded = match self.poll_new_messages().await {
                                Ok(()) => {
                                    backoff.record_success();
                                    true
                                }
                                Err(e) => {
                                    warn!("Catch-up poll after IMAP IDLE watcher exit failed for account {}: {}", self.base.account_id, e);
                                    self.base.emit_error("poll", &format!("Catch-up poll after IMAP IDLE watcher exit failed: {}", e));
                                    backoff.record_failure();
                                    false
                                }
                            };
                            if can_refresh_imap_polling_baseline_after_idle_fallback(catch_up_succeeded) {
                                polling_baseline_trusted =
                                    self.refresh_inbox_local_uid_baseline(&mut last_exists);
                            } else {
                                polling_baseline_trusted = false;
                            }
                        }
                    }
                }
                trigger = recv_sync_trigger(&mut trigger_rx) => {
                    match trigger {
                        Some(trigger) => {
                            runtime.record_trigger(trigger, Instant::now());
                            if !trigger.should_sync_now() {
                                continue;
                            }
                            if backoff.is_circuit_open()
                                && !trigger.bypasses_circuit_backoff()
                            {
                                debug!(
                                    "Ignoring realtime trigger while circuit is open for account {}",
                                    self.base.account_id
                                );
                                continue;
                            }
                            if trigger == SyncTrigger::Manual {
                                // A refresh syncs everything, flags and
                                // deletions included (#120), and stands in
                                // for the next timed reconcile.
                                if self.full_sync_pass("manual").await {
                                    backoff.record_success();
                                    polling_baseline_trusted =
                                        self.refresh_inbox_local_uid_baseline(&mut last_exists);
                                } else {
                                    backoff.record_failure();
                                }
                                reconcile_ticker.reset();
                                inbox_flag_ticker.reset();
                                continue;
                            }
                            if let Err(e) = self.poll_new_messages().await {
                                warn!("Triggered poll error for account {}: {}", self.base.account_id, e);
                                self.base.emit_error("poll", &format!("Triggered poll error: {}", e));
                                backoff.record_failure();
                            } else {
                                backoff.record_success();
                                polling_baseline_trusted =
                                    self.refresh_inbox_local_uid_baseline(&mut last_exists);
                                // Coming back to the window, often from a
                                // webmail tab, shows what was read there.
                                if supports_condstore && trigger == SyncTrigger::WindowFocus {
                                    self.check_inbox_flags().await;
                                    inbox_flag_ticker.reset();
                                }
                            }
                        }
                        None => {
                            trigger_rx = None;
                        }
                    }
                }
                _ = reconcile_ticker.tick() => {
                    if self.full_sync_pass("reconcile").await {
                        backoff.record_success();
                        polling_baseline_trusted =
                            self.refresh_inbox_local_uid_baseline(&mut last_exists);
                    } else {
                        backoff.record_failure();
                    }
                }
                _ = inbox_flag_ticker.tick(), if supports_condstore => {
                    if !backoff.is_circuit_open() {
                        self.check_inbox_flags().await;
                    }
                }
                Ok(()) = stop_rx.changed() => {
                    if *stop_rx.borrow() {
                        info!("Sync worker stopping for account {}", self.base.account_id);
                        break;
                    }
                }
            }
        }

        if let Some(handle) = idle_watcher.take() {
            handle.abort();
        }
        let _ = self.provider.disconnect().await;
        let _ = self.idle_provider.disconnect().await;
    }

    /// One full pass, reported as a single sync phase: new mail in every
    /// folder, then flags and deletions of every folder. Returns whether the
    /// new-mail poll succeeded; folder reconcile errors are reported here.
    async fn full_sync_pass(&self, phase: &str) -> bool {
        let (error_type, label) = if phase == "reconcile" {
            ("reconcile", "Reconcile poll error")
        } else {
            ("poll", "Refresh error")
        };
        self.base.emit_sync_started(phase);
        if let Err(e) = self.poll_new_messages_inner(ImapPollScope::Full).await {
            warn!("{label} for account {}: {}", self.base.account_id, e);
            self.base.emit_error(error_type, &format!("{label}: {e}"));
            self.base.emit_sync_error(phase, &e.to_string());
            return false;
        }
        let folders = match self.base.store.list_folders(&self.base.account_id) {
            Ok(folders) => folders,
            Err(e) => {
                warn!("Reconcile list folders error: {}", e);
                self.base
                    .emit_error("reconcile", &format!("List folders error: {}", e));
                self.base.emit_sync_error(phase, &e.to_string());
                return true;
            }
        };
        let mut reconcile_failed = false;
        for folder in &folders {
            if let Err(e) = self.reconcile_folder(folder).await {
                warn!("Reconcile folder {} error: {}", folder.name, e);
                self.base.emit_error(
                    "reconcile",
                    &format!("Reconcile {} error: {}", folder.name, e),
                );
                reconcile_failed = true;
            }
        }
        if reconcile_failed {
            self.base
                .emit_sync_error(phase, "One or more folders failed to reconcile");
        } else {
            self.base.emit_sync_completed(phase);
        }
        true
    }

    /// The Inbox flag check (#120). A failure is only logged: the inbox
    /// check and the full reconcile own reconnecting and error reporting.
    async fn check_inbox_flags(&self) {
        match self.sync_inbox_flags().await {
            Ok(true) => debug!(
                "Inbox flags changed elsewhere for account {}; reconciled",
                self.base.account_id
            ),
            Ok(false) => {}
            Err(e) => warn!(
                "Inbox flag check failed for account {}: {}",
                self.base.account_id, e
            ),
        }
    }
}

/// How the first connection of an IMAP worker ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StartupConnect {
    Connected,
    /// `on_failure` declined to retry (a rejected login, a one-shot sync).
    GaveUp,
    Stopped,
}

/// Connect, retrying after each failure for as long as `on_failure` returns
/// a delay. A trigger that asks to sync now (window focus, network back,
/// Sync now) cuts the wait short; the stop signal ends it.
pub(super) async fn connect_until_ready<Fut>(
    mut connect: impl FnMut() -> Fut,
    mut on_failure: impl FnMut(&PebbleError) -> Option<Duration>,
    stop_rx: &mut watch::Receiver<bool>,
    trigger_rx: &mut Option<mpsc::UnboundedReceiver<SyncTrigger>>,
    runtime: &mut RealtimeRuntimeState,
) -> StartupConnect
where
    Fut: std::future::Future<Output = Result<()>>,
{
    loop {
        if *stop_rx.borrow() {
            return StartupConnect::Stopped;
        }
        let error = match connect().await {
            Ok(()) => return StartupConnect::Connected,
            Err(error) => error,
        };
        let Some(delay) = on_failure(&error) else {
            return StartupConnect::GaveUp;
        };
        let retry_at = tokio::time::Instant::now() + delay;
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(retry_at) => break,
                Ok(()) = stop_rx.changed() => {
                    if *stop_rx.borrow() {
                        return StartupConnect::Stopped;
                    }
                }
                trigger = recv_sync_trigger(trigger_rx) => match trigger {
                    Some(trigger) => {
                        runtime.record_trigger(trigger, Instant::now());
                        if trigger.should_sync_now() {
                            break;
                        }
                    }
                    None => *trigger_rx = None,
                },
            }
        }
    }
}
