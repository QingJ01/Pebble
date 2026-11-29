//! Model-assisted notifications (#107 §2.7).
//!
//! The sync stage records the rule decision for every new message at once
//! (so dedupe and the digest work as usual) and holds back the
//! notification of messages the rules couldn't place when the account has
//! model assist on. This module then asks the configured model about those
//! messages, in one request per batch, and settles each one:
//!
//! - the model may only choose between interrupting and the digest, never
//!   silence (see [`pebble_notify::apply_model_verdict`]);
//! - no model, a slow or failing one, a malformed answer, too many messages
//!   at once or the daily limit: the rule decision stands, logged as
//!   `model_fallback`;
//! - the daily limit counts every message sent to the model, whatever came
//!   back (an unsure or malformed answer, an error, a timeout);
//! - the model's "why" line is kept with the decision and shown as AI text,
//!   only when its verdict was used;
//! - an answer that comes back after the stale sweep settled the message
//!   changes nothing and never notifies.

use std::time::Duration;

use pebble_core::{now_timestamp, Message};
use pebble_notify::triage_model::{
    parse_response, received_label, redact_codes, system_prompt, usable_model_deadline,
    user_prompt, Correction, TriageAnswer, TriageItem, MAX_BATCH, MIN_CONFIDENCE,
};
use pebble_notify::{apply_model_verdict, Decision, Reason, Tier};
use pebble_store::Store;
use tauri::{AppHandle, Emitter, Manager};
use tracing::{info, warn};

use crate::agent::llm::{ChatMessage, OpenAiCompatible};
use crate::commands::agent_model::{chat_completions_url, load_config};
use crate::commands::indexing::{send_planned_notifications, NotifyItem};
use crate::commands::network::get_global_proxy_raw;
use crate::events;
use crate::smart_notify::{local_minute_of_day, tier_code, NotifyPrefsRecord, Triaged};
use crate::state::AppState;
use pebble_translate::TranslateService;

/// How long a batch may wait for the model.
const MODEL_TIMEOUT: Duration = Duration::from_secs(8);
/// Model decisions per day; beyond it the rules decide until midnight.
const DAILY_LIMIT: u32 = 300;
/// Corrections included as examples.
const EXAMPLES: u32 = 8;

/// A message waiting for the model.
#[derive(Debug, Clone)]
pub struct ModelCandidate {
    /// The rule decision, already logged.
    pub triaged: Triaged,
    pub prefs: NotifyPrefsRecord,
    pub message: Message,
    pub to_me: bool,
    pub known_contact: bool,
    pub times_user_wrote: u32,
    pub automated: bool,
    /// What the notification shows if it interrupts.
    pub notify: NotifyItem,
    /// The rules already found a deadline in it.
    pub has_deadline: bool,
}

fn body_for_model(message: &Message) -> String {
    let text = if message.body_text.trim().is_empty() {
        pebble_core::strip_html_for_snippet(&message.body_html_raw)
    } else {
        message.body_text.clone()
    };
    pebble_notify::triage_model::prepare_body(&text)
}

pub fn triage_items(candidates: &[ModelCandidate]) -> Vec<TriageItem> {
    candidates
        .iter()
        .enumerate()
        .map(|(i, c)| TriageItem {
            id: (i + 1).to_string(),
            from: c.message.from_address.clone(),
            from_name: c.message.from_name.clone(),
            subject: redact_codes(&c.message.subject),
            to_me: c.to_me,
            known_contact: c.known_contact,
            times_user_wrote: c.times_user_wrote,
            automated: c.automated,
            received: received_label(crate::deadlines::local_naive(c.message.date)),
            body: c.prefs.model_send_body.then(|| body_for_model(&c.message)),
        })
        .collect()
}

/// The decision for one candidate given the model's answer (if any).
pub fn settle(candidate: &ModelCandidate, answer: Option<&TriageAnswer>, minute: u16) -> Decision {
    match answer {
        Some(answer) => apply_model_verdict(
            &candidate.triaged.decision,
            &answer.verdict,
            &candidate.prefs.to_prefs(),
            minute,
            MIN_CONFIDENCE,
        ),
        None => Decision {
            reason: Reason::ModelFallback,
            model_candidate: false,
            ..candidate.triaged.decision.clone()
        },
    }
}

/// What is stored with a settled decision: the model's "why" line and
/// confidence, only when its verdict decided (an unsure answer leaves the
/// rule decision, which must not carry AI text).
pub fn model_explanation(
    decision: &Decision,
    answer: Option<&TriageAnswer>,
) -> (Option<String>, Option<f32>) {
    match (answer, &decision.reason) {
        (Some(answer), Reason::Model(_)) => {
            (answer.verdict.why.clone(), Some(answer.verdict.confidence))
        }
        _ => (None, None),
    }
}

/// Store the decision for one held message. `Some` when it was settled
/// now; `None` when it was settled already (the stale sweep got there
/// first) or the store failed, so it must not notify.
pub fn settle_held(
    store: &Store,
    candidate: &ModelCandidate,
    answer: Option<&TriageAnswer>,
    minute: u16,
) -> Option<Decision> {
    let decision = settle(candidate, answer, minute);
    let (why, confidence) = model_explanation(&decision, answer);
    match store.update_notification_decision(
        &candidate.triaged.account_id,
        &candidate.triaged.message_key,
        tier_code(decision.tier),
        &decision.reason.code(),
        why.as_deref(),
        confidence,
    ) {
        Ok(true) => Some(decision),
        Ok(false) => None,
        Err(e) => {
            warn!("Failed to store model decision: {e}");
            None
        }
    }
}

/// Count `count` messages against today's limit before they are sent.
/// `Err` when they would go over it (nothing is counted then).
pub fn reserve_model_usage(store: &Store, count: usize, day_start: i64) -> Result<(), String> {
    let used = store
        .model_usage_since(day_start)
        .map_err(|e| format!("couldn't read the daily count: {e}"))?;
    if used as usize + count > DAILY_LIMIT as usize {
        return Err("daily limit reached".into());
    }
    store
        .add_model_usage(day_start, count as u32)
        .map_err(|e| format!("couldn't count the request: {e}"))
}

fn local_midnight_ts() -> i64 {
    let midnight = chrono::Local::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .unwrap_or_default();
    crate::deadlines::local_ts(midnight).unwrap_or_else(|| now_timestamp() - 86_400)
}

/// Recent corrections from the accounts in this batch only (all of them
/// have AI help on and allowed), so mail from other accounts, Gmail
/// included, never reaches the model this way.
fn corrections(store: &Store, candidates: &[ModelCandidate]) -> Vec<Correction> {
    let mut accounts: Vec<String> = candidates
        .iter()
        .map(|c| c.triaged.account_id.clone())
        .collect();
    accounts.sort();
    accounts.dedup();
    store
        .recent_notify_feedback(&accounts, EXAMPLES)
        .unwrap_or_default()
        .into_iter()
        .map(|(sender, subject, important)| Correction {
            sender,
            // One line: a correction's subject is mail content too.
            subject: redact_codes(&subject)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(80)
                .collect(),
            important,
        })
        .collect()
}

/// Ask the model. `Err` means "use the rules" (with the reason logged).
async fn ask_model(
    state: &AppState,
    candidates: &[ModelCandidate],
) -> Result<std::collections::HashMap<String, TriageAnswer>, String> {
    if candidates.len() > MAX_BATCH {
        return Err(format!("{} messages at once", candidates.len()));
    }
    let config = load_config(state)
        .map_err(|e| e.to_string())?
        .filter(|c| !c.endpoint.is_empty() && !c.model.is_empty())
        .ok_or("no model set up")?;
    let url = chat_completions_url(&config.endpoint).map_err(|e| e.to_string())?;
    let proxy = get_global_proxy_raw(&state.crypto, &state.store).map_err(|e| e.to_string())?;
    let client =
        TranslateService::http_client_with_proxy(proxy.as_ref()).map_err(|e| e.to_string())?;
    let llm = OpenAiCompatible {
        client,
        url,
        model: config.model,
        api_key: config.api_key,
    };
    let items = triage_items(candidates);
    let ids: Vec<String> = items.iter().map(|item| item.id.clone()).collect();
    let now_local = chrono::Local::now()
        .format("%Y-%m-%d %H:%M (%A)")
        .to_string();
    let messages = vec![
        ChatMessage::system(system_prompt(&now_local)),
        ChatMessage::user(user_prompt(&items, &corrections(&state.store, candidates))),
    ];
    // Counted before sending, so failed, unsure and malformed answers
    // count too.
    reserve_model_usage(&state.store, candidates.len(), local_midnight_ts())?;
    let reply = tokio::time::timeout(MODEL_TIMEOUT, llm.complete_quick(&messages))
        .await
        .map_err(|_| "the model didn't answer in time".to_string())?
        .map_err(|e| e.to_string())?;
    parse_response(reply.content.as_deref().unwrap_or_default(), &ids)
}

/// Settle the held messages of one flush and show the ones that interrupt.
pub async fn refine(app: AppHandle, candidates: Vec<ModelCandidate>) {
    if candidates.is_empty() {
        return;
    }
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let answers = match ask_model(&state, &candidates).await {
        Ok(answers) => answers,
        Err(reason) => {
            info!(
                "Model-assisted notifications fell back to the rules: {reason} ({} messages)",
                candidates.len()
            );
            Default::default()
        }
    };
    let store = std::sync::Arc::clone(&state.store);
    let app_for_task = app.clone();
    let _ = tokio::task::spawn_blocking(move || {
        let minute = local_minute_of_day();
        let now = now_timestamp();
        let mut notify = Vec::new();
        let mut deadlines = false;
        for (i, candidate) in candidates.iter().enumerate() {
            let answer = answers.get(&(i + 1).to_string());
            let settled = settle_held(&store, candidate, answer, minute);
            if settled.is_some_and(|decision| decision.tier == Tier::Interrupt) {
                // The model's "why" is mail-influenced text: it stays in the
                // app (digest, log), never in a system notification.
                notify.push(candidate.notify.clone());
            }
            let received = crate::deadlines::local_naive(candidate.message.date);
            let model_deadline = answer.and_then(|a| {
                usable_model_deadline(
                    a,
                    received,
                    matches!(candidate.triaged.decision.reason, Reason::Bulk),
                )
            });
            if let (false, Some(due)) = (candidate.has_deadline, model_deadline) {
                deadlines |= crate::deadlines::record(
                    &store,
                    &candidate.message,
                    due,
                    false,
                    None,
                    "model",
                    now,
                );
            }
        }
        let _ = app_for_task.emit(events::NOTIFY_CHANGED, ());
        if deadlines {
            let _ = app_for_task.emit(events::AGENT_EVENTS_CHANGED, ());
        }
        send_planned_notifications(&app_for_task, notify);
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use pebble_notify::{Mode, ModelLabel, ModelVerdict};

    fn candidate(tier: Tier, send_body: bool) -> ModelCandidate {
        let message = Message {
            id: "m1".into(),
            account_id: "a1".into(),
            remote_id: "r1".into(),
            message_id_header: None,
            in_reply_to: None,
            references_header: None,
            thread_id: None,
            subject: "Q".into(),
            snippet: String::new(),
            from_address: "x@y.example".into(),
            from_name: "X".into(),
            to_list: vec![],
            cc_list: vec![],
            bcc_list: vec![],
            body_text: "Your code is 123456.\n\n> old quoted text".into(),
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
        };
        let prefs = NotifyPrefsRecord {
            mode: Mode::Smart,
            model_assist: true,
            model_send_body: send_body,
            ..Default::default()
        };
        ModelCandidate {
            triaged: Triaged {
                account_id: "a1".into(),
                message_id: "m1".into(),
                message_key: "k1".into(),
                decision: Decision {
                    tier,
                    reason: Reason::Direct,
                    base_tier: tier,
                    model_candidate: true,
                },
            },
            prefs,
            message,
            to_me: true,
            known_contact: false,
            times_user_wrote: 2,
            automated: false,
            notify: NotifyItem {
                account_id: "a1".into(),
                message_id: "m1".into(),
                message_key: "k1".into(),
                body: "X: Q".into(),
                date: 0,
            },
            has_deadline: false,
        }
    }

    #[test]
    fn items_mask_codes_strip_quotes_and_respect_metadata_only() {
        let items = triage_items(&[
            candidate(Tier::Digest, true),
            candidate(Tier::Digest, false),
        ]);
        let body = items[0].body.as_deref().unwrap();
        assert!(!body.contains("123456") && !body.contains("old quoted"));
        assert_eq!(items[0].id, "1");
        assert!(items[1].body.is_none());
    }

    fn answer(interrupt: bool, confidence: f32) -> TriageAnswer {
        TriageAnswer {
            verdict: ModelVerdict {
                interrupt,
                label: ModelLabel::NeedsAction,
                confidence,
                why: Some("Asks for the budget".into()),
            },
            deadline: None,
        }
    }

    fn held(store: &Store, c: &ModelCandidate) {
        store
            .insert_notification_log(&pebble_store::notify::NewNotificationLog {
                account_id: &c.triaged.account_id,
                message_key: &c.triaged.message_key,
                message_id: &c.triaged.message_id,
                tier: tier_code(c.triaged.decision.tier),
                reason: "model_pending",
                why: None,
                created_at: 100,
            })
            .unwrap();
    }

    #[test]
    fn items_carry_when_the_mail_arrived() {
        let mut c = candidate(Tier::Digest, false);
        c.message.date = 1_764_719_400; // some instant; formatted in local time
        let items = triage_items(&[c.clone()]);
        assert_eq!(
            items[0].received,
            crate::deadlines::local_naive(c.message.date)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        );
    }

    #[test]
    fn an_unsure_answer_keeps_no_ai_text() {
        let c = candidate(Tier::Interrupt, true);
        let unsure = answer(false, 0.3);
        let decision = settle(&c, Some(&unsure), 600);
        assert_eq!(decision.reason, Reason::Direct, "the rules decided");
        assert_eq!(model_explanation(&decision, Some(&unsure)), (None, None));

        let sure = answer(true, 0.9);
        let decision = settle(&c, Some(&sure), 600);
        assert_eq!(
            model_explanation(&decision, Some(&sure)),
            (Some("Asks for the budget".into()), Some(0.9))
        );

        let store = Store::open_in_memory().unwrap();
        held(&store, &c);
        settle_held(&store, &c, Some(&unsure), 600).unwrap();
        let row = &store.list_notification_log(10).unwrap()[0];
        assert_eq!(row.reason, "direct");
        assert_eq!(row.why, None);
    }

    #[test]
    fn a_late_answer_after_the_sweep_neither_overwrites_nor_notifies() {
        let store = Store::open_in_memory().unwrap();
        let c = candidate(Tier::Interrupt, true);
        held(&store, &c);
        assert_eq!(store.settle_stale_model_pending(1_000).unwrap(), 1);
        assert!(settle_held(&store, &c, Some(&answer(true, 0.95)), 600).is_none());
        let row = &store.list_notification_log(10).unwrap()[0];
        assert_eq!(
            (row.tier.as_str(), row.reason.as_str()),
            ("digest", "model_fallback")
        );

        let fresh = candidate(Tier::Digest, true);
        let fresh = ModelCandidate {
            triaged: Triaged {
                message_key: "k2".into(),
                ..fresh.triaged
            },
            ..fresh
        };
        held(&store, &fresh);
        let decision = settle_held(&store, &fresh, Some(&answer(true, 0.95)), 600).unwrap();
        assert_eq!(decision.tier, Tier::Interrupt);
    }

    #[test]
    fn the_daily_limit_counts_every_message_sent() {
        let store = Store::open_in_memory().unwrap();
        let day = 86_400;
        // A model that only ever answers unsure or garbage still uses up
        // the day: every batch is counted when sent.
        for _ in 0..(DAILY_LIMIT / 20) {
            reserve_model_usage(&store, 20, day).unwrap();
        }
        assert_eq!(
            reserve_model_usage(&store, 1, day).unwrap_err(),
            "daily limit reached"
        );
        assert_eq!(store.model_usage_since(day).unwrap(), DAILY_LIMIT);
        reserve_model_usage(&store, 20, day + 86_400).expect("a new day");
    }

    #[test]
    fn model_can_promote_or_demote_but_failure_keeps_the_rules() {
        let c = candidate(Tier::Interrupt, true);
        let fallback = settle(&c, None, 600);
        assert_eq!(fallback.tier, Tier::Interrupt);
        assert_eq!(fallback.reason.code(), "model_fallback");

        let answer = |interrupt, confidence| TriageAnswer {
            verdict: ModelVerdict {
                interrupt,
                label: ModelLabel::Newsletter,
                confidence,
                why: None,
            },
            deadline: None,
        };
        let demoted = settle(&c, Some(&answer(false, 0.9)), 600);
        assert_eq!(demoted.tier, Tier::Digest);
        assert_eq!(demoted.reason.code(), "model:newsletter");
        let unsure = settle(
            &candidate(Tier::Digest, true),
            Some(&answer(true, 0.3)),
            600,
        );
        assert_eq!(
            unsure.tier,
            Tier::Digest,
            "low confidence goes to the digest"
        );
        let promoted = settle(
            &candidate(Tier::Digest, true),
            Some(&answer(true, 0.9)),
            600,
        );
        assert_eq!(promoted.tier, Tier::Interrupt);
    }
}
