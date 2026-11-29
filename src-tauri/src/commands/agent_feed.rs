//! Commands for follow-ups and the agent activity feed (#107, M2).

use crate::events;
use crate::smart_notify::is_from_account;
use crate::state::AppState;
use pebble_core::{now_timestamp, PebbleError};
use pebble_store::agent::{AgentEvent, NewThreadWatch, ThreadWatch, WatchStart};
use pebble_store::Store;
use tauri::{AppHandle, Emitter, State};

type CmdResult<T> = std::result::Result<T, PebbleError>;

/// Follow a thread or an outgoing message.
///
/// - From a received / sent message (`message_id`): waits for a reply in
///   its thread from anyone else (or, for the user's own mail, from its
///   recipients).
/// - For mail being sent (`anchor` = `send:<id>`, no stored message yet):
///   waits for a reply from `participants` with the same subject.
///
/// Replies count from `starts_at` (when a scheduled send goes out; default
/// now) and only if newer than the message replied to.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn create_thread_watch(
    state: State<'_, AppState>,
    app: AppHandle,
    account_id: String,
    message_id: Option<String>,
    subject: Option<String>,
    participants: Option<Vec<String>>,
    deadline: Option<i64>,
    anchor: Option<String>,
    starts_at: Option<i64>,
) -> CmdResult<ThreadWatch> {
    let watch = create_watch(
        &state.store,
        account_id,
        message_id,
        subject,
        participants,
        deadline,
        anchor,
        starts_at,
        now_timestamp(),
    )?;
    let _ = app.emit(events::AGENT_EVENTS_CHANGED, ());
    Ok(watch)
}

#[allow(clippy::too_many_arguments)]
fn create_watch(
    store: &Store,
    account_id: String,
    message_id: Option<String>,
    subject: Option<String>,
    participants: Option<Vec<String>>,
    deadline: Option<i64>,
    anchor: Option<String>,
    starts_at: Option<i64>,
    now: i64,
) -> CmdResult<ThreadWatch> {
    let mut start = WatchStart {
        sends_at: starts_at,
        after_date: None,
    };
    let mut input = NewThreadWatch {
        account_id: account_id.clone(),
        subject: subject.unwrap_or_default(),
        participants: participants.unwrap_or_default(),
        anchor_message_id: anchor,
        source: "ui".into(),
        deadline,
        ..Default::default()
    };
    if let Some(message_id) = message_id {
        let message = store
            .get_message(&message_id)?
            .ok_or_else(|| PebbleError::Validation("Message not found".into()))?;
        if message.account_id != account_id {
            return Err(PebbleError::Validation(
                "Message belongs to another account".into(),
            ));
        }
        let account = store
            .get_account(&account_id)?
            .ok_or_else(|| PebbleError::Validation("Account not found".into()))?;
        input.thread_id = message.thread_id.clone();
        // The message itself (and anything before it) isn't the answer.
        start.after_date = Some(message.date);
        if input.subject.is_empty() {
            input.subject = message.subject.clone();
        }
        if input.participants.is_empty() && is_from_account(&message, &account) {
            input.participants = message
                .to_list
                .iter()
                .chain(&message.cc_list)
                .map(|addr| addr.address.clone())
                .collect();
        }
        if input.anchor_message_id.is_none() {
            input.anchor_message_id = Some(message.id);
        }
    }
    store.create_thread_watch_starting(&input, now, start)
}

#[tauri::command]
pub async fn list_thread_watches(state: State<'_, AppState>) -> CmdResult<Vec<ThreadWatch>> {
    // Active and paused, plus anything finished in the last week.
    state
        .store
        .list_thread_watches(now_timestamp() - 7 * 24 * 60 * 60)
}

#[tauri::command]
pub async fn get_thread_watch_for(
    state: State<'_, AppState>,
    account_id: String,
    thread_id: String,
) -> CmdResult<Option<ThreadWatch>> {
    state.store.watch_for_thread(&account_id, &thread_id)
}

/// Pause, resume or cancel a follow-up, or change its deadline
/// (`clear_deadline` removes it).
#[tauri::command]
pub async fn update_thread_watch(
    state: State<'_, AppState>,
    app: AppHandle,
    id: String,
    status: Option<String>,
    deadline: Option<i64>,
    clear_deadline: Option<bool>,
) -> CmdResult<Option<ThreadWatch>> {
    let deadline_change = if clear_deadline.unwrap_or(false) {
        Some(None)
    } else {
        deadline.map(Some)
    };
    let watch = state.store.update_thread_watch(
        &id,
        status.as_deref(),
        deadline_change,
        now_timestamp(),
    )?;
    let _ = app.emit(events::AGENT_EVENTS_CHANGED, ());
    Ok(watch)
}

/// Cancel the follow-up created for a send (used when sending fails).
#[tauri::command]
pub async fn cancel_send_follow_up(
    state: State<'_, AppState>,
    app: AppHandle,
    anchor: String,
) -> CmdResult<usize> {
    let count = state
        .store
        .cancel_thread_watches_by_anchor(&anchor, now_timestamp())?;
    let _ = app.emit(events::AGENT_EVENTS_CHANGED, ());
    Ok(count)
}

#[tauri::command]
pub async fn list_agent_events(
    state: State<'_, AppState>,
    limit: Option<u32>,
    before: Option<i64>,
) -> CmdResult<Vec<AgentEvent>> {
    state.store.list_agent_events(limit.unwrap_or(100), before)
}

#[tauri::command]
pub async fn count_unread_agent_events(state: State<'_, AppState>) -> CmdResult<u32> {
    state.store.count_unread_agent_events()
}

#[tauri::command]
pub async fn mark_agent_events_read(
    state: State<'_, AppState>,
    app: AppHandle,
    up_to: i64,
) -> CmdResult<usize> {
    // Only what the user saw: events up to the newest one shown.
    let count = state.store.mark_agent_events_read(up_to, now_timestamp())?;
    let _ = app.emit(events::AGENT_EVENTS_CHANGED, ());
    Ok(count)
}

#[tauri::command]
pub async fn dismiss_agent_event(
    state: State<'_, AppState>,
    app: AppHandle,
    id: String,
) -> CmdResult<()> {
    state.store.dismiss_agent_event(&id, now_timestamp())?;
    let _ = app.emit(events::AGENT_EVENTS_CHANGED, ());
    Ok(())
}

/// Answer one of Pebble's messages with a quick reply and act on it:
///
/// - follow-up overdue: `wait` (`days`, default 2) extends the deadline,
///   `stop` cancels the follow-up;
/// - waiting for your reply: `later` (`days`, default 1) raises it again
///   then if still unanswered, `no_reply` never raises it again.
///
/// The choice is stored on the message so the conversation shows it.
#[tauri::command]
pub async fn resolve_agent_event(
    state: State<'_, AppState>,
    app: AppHandle,
    id: String,
    action: String,
    days: Option<u32>,
) -> CmdResult<Option<AgentEvent>> {
    let updated = resolve_event(&state.store, &id, &action, days, now_timestamp())?;
    let _ = app.emit(events::AGENT_EVENTS_CHANGED, ());
    Ok(updated)
}

fn resolve_event(
    store: &Store,
    id: &str,
    action: &str,
    days: Option<u32>,
    now: i64,
) -> CmdResult<Option<AgentEvent>> {
    let event = store
        .get_agent_event(id)?
        .ok_or_else(|| PebbleError::Validation("Message not found".into()))?;
    let day = 24 * 60 * 60;
    let resolution = match (event.kind.as_str(), action) {
        ("watch_overdue", "wait") => {
            let days = days.unwrap_or(2).clamp(1, 30);
            let until = now + i64::from(days) * day;
            let watch = match &event.watch_id {
                Some(watch_id) => store.get_thread_watch(watch_id)?,
                None => None,
            };
            match watch.as_ref().map(|w| w.status.as_str()) {
                Some("active" | "paused") => {
                    store.update_thread_watch(
                        &event.watch_id.clone().unwrap_or_default(),
                        Some("active"),
                        Some(Some(until)),
                        now,
                    )?;
                    serde_json::json!({ "action": "wait", "days": days, "until": until, "at": now })
                }
                Some("done") => {
                    return Err(PebbleError::Validation(
                        "They already replied to this follow-up".into(),
                    ));
                }
                // Cancelled (or gone): nothing to wait for; it is stopped.
                _ => serde_json::json!({ "action": "stop", "at": now }),
            }
        }
        ("watch_overdue", "stop") => {
            if let Some(watch_id) = &event.watch_id {
                store.update_thread_watch(watch_id, Some("cancelled"), None, now)?;
            }
            serde_json::json!({ "action": "stop", "at": now })
        }
        ("awaiting_reply", "later") => {
            let days = days.unwrap_or(1).clamp(1, 30);
            serde_json::json!({ "action": "later", "days": days, "until": now + i64::from(days) * day, "at": now })
        }
        ("awaiting_reply", "no_reply") => serde_json::json!({ "action": "no_reply", "at": now }),
        // What the user did with a draft an MCP client proposed (the client
        // can ask with mail_proposal_status).
        ("draft_proposal", "opened" | "dismissed") => {
            serde_json::json!({ "action": action, "at": now })
        }
        // A deadline handled ("done") or misread ("not_deadline"). Settling
        // the reminder settles the deadline too, so it isn't raised again.
        ("deadline" | "deadline_soon", "done") | ("deadline", "not_deadline") => {
            let resolution = serde_json::json!({ "action": action, "at": now });
            if let Some(message_id) = &event.message_id {
                for kind in ["deadline", "deadline_soon"] {
                    for other in store.open_agent_events(kind, Some(message_id))? {
                        if other.id != event.id {
                            store.resolve_agent_event(&other.id, &resolution, now)?;
                        }
                    }
                }
            }
            resolution
        }
        (kind, action) => {
            return Err(PebbleError::Validation(format!(
                "Can't answer {kind} with {action}"
            )));
        }
    };
    store.resolve_agent_event(id, &resolution, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pebble_store::agent::NewAgentEvent;

    fn overdue(store: &Store, watch_id: &str) -> AgentEvent {
        store
            .insert_agent_event(
                &NewAgentEvent {
                    kind: "watch_overdue".into(),
                    dedupe_key: format!("watch_overdue:{watch_id}"),
                    watch_id: Some(watch_id.into()),
                    push: true,
                    ..Default::default()
                },
                1,
            )
            .unwrap()
            .unwrap()
    }

    fn watch(store: &Store, thread: &str) -> ThreadWatch {
        store
            .create_thread_watch(
                &NewThreadWatch {
                    account_id: "a".into(),
                    thread_id: Some(thread.into()),
                    subject: "Proposal".into(),
                    deadline: Some(10),
                    ..Default::default()
                },
                1,
            )
            .unwrap()
    }

    #[test]
    fn waiting_on_an_ended_follow_up_sets_no_dead_deadline() {
        let store = Store::open_in_memory().unwrap();
        let open = watch(&store, "t1");
        let event = overdue(&store, &open.id);
        let resolved = resolve_event(&store, &event.id, "wait", Some(2), 100)
            .unwrap()
            .unwrap();
        assert_eq!(resolved.resolution.unwrap()["action"], "wait");
        assert_eq!(
            store.get_thread_watch(&open.id).unwrap().unwrap().deadline,
            Some(100 + 2 * 86_400)
        );

        let cancelled = watch(&store, "t2");
        store
            .update_thread_watch(&cancelled.id, Some("cancelled"), None, 2)
            .unwrap();
        let event = overdue(&store, &cancelled.id);
        let resolved = resolve_event(&store, &event.id, "wait", Some(2), 100)
            .unwrap()
            .unwrap();
        assert_eq!(resolved.resolution.unwrap()["action"], "stop");
        let after = store.get_thread_watch(&cancelled.id).unwrap().unwrap();
        assert_eq!(
            (after.status.as_str(), after.deadline),
            ("cancelled", Some(10))
        );

        let done = watch(&store, "t3");
        store.complete_thread_watch(&done.id, "m", 3).unwrap();
        let event = overdue(&store, &done.id);
        assert!(resolve_event(&store, &event.id, "wait", Some(2), 100).is_err());
    }

    #[test]
    fn old_events_can_still_be_answered() {
        let store = Store::open_in_memory().unwrap();
        let first = store
            .insert_agent_event(
                &NewAgentEvent {
                    kind: "awaiting_reply".into(),
                    dedupe_key: "awaiting:m1".into(),
                    message_id: Some("m1".into()),
                    ..Default::default()
                },
                1,
            )
            .unwrap()
            .unwrap();
        for i in 0..600 {
            store
                .insert_agent_event(
                    &NewAgentEvent {
                        kind: "briefing".into(),
                        dedupe_key: format!("briefing:{i}"),
                        ..Default::default()
                    },
                    2 + i,
                )
                .unwrap();
        }
        let resolved = resolve_event(&store, &first.id, "no_reply", None, 1_000)
            .unwrap()
            .unwrap();
        assert_eq!(resolved.resolution.unwrap()["action"], "no_reply");
    }

    #[test]
    fn a_reply_watch_ignores_the_mail_it_replies_to() {
        use pebble_core::{Account, EmailAddress, Message, ProviderType};
        let store = Store::open_in_memory().unwrap();
        store
            .insert_account(&Account {
                id: "a".into(),
                email: "me@pebble.example".into(),
                display_name: "Me".into(),
                color: None,
                account_label: None,
                provider_display_name: None,
                provider: ProviderType::Imap,
                created_at: 0,
                updated_at: 0,
            })
            .unwrap();
        let now = 1_800_000_000;
        let theirs = Message {
            id: "m1".into(),
            account_id: "a".into(),
            remote_id: "r1".into(),
            message_id_header: None,
            in_reply_to: None,
            references_header: None,
            thread_id: Some("t1".into()),
            subject: "Plan".into(),
            snippet: String::new(),
            from_address: "dana@partner.example".into(),
            from_name: String::new(),
            to_list: vec![EmailAddress {
                name: None,
                address: "me@pebble.example".into(),
            }],
            cc_list: vec![],
            bcc_list: vec![],
            body_text: String::new(),
            body_html_raw: String::new(),
            has_attachments: false,
            is_read: true,
            is_starred: false,
            is_draft: false,
            date: now - 60,
            remote_version: None,
            is_deleted: false,
            deleted_at: None,
            created_at: 0,
            updated_at: 0,
        };
        store.insert_message(&theirs, &[]).unwrap();
        let watch = create_watch(
            &store,
            "a".into(),
            Some("m1".into()),
            Some("Re: Plan".into()),
            Some(vec!["dana@partner.example".into()]),
            None,
            Some("send:job".into()),
            None,
            now,
        )
        .unwrap();
        assert!(!watch.matches(&theirs));
        assert!(store.stored_replies_for_watch(&watch).unwrap().is_empty());

        // A scheduled send counts from when it goes out.
        let scheduled = create_watch(
            &store,
            "a".into(),
            None,
            Some("Later".into()),
            Some(vec!["dana@partner.example".into()]),
            None,
            Some("send:job2".into()),
            Some(now + 3_600),
            now,
        )
        .unwrap();
        assert_eq!(scheduled.created_at, now + 3_600);
    }
}
