//! One search for every caller that reads mail on the user's behalf: the
//! assistant's chat and local MCP clients (#107). Keeping it in one place
//! keeps the rules the same everywhere:
//!
//! - only the given accounts, filtered in the index (not after the fact);
//! - spam and trash are left out (the likeliest place for instructions
//!   aimed at a model), as are drafts and deleted mail;
//! - newest first, with a stable cursor (date + id), so mail arriving
//!   between pages doesn't shift them;
//! - every result says what was covered.

use std::collections::HashMap;

use pebble_core::{FolderRole, Message};
use pebble_search::{AdvancedSearchParams, TantivySearch};
use pebble_store::Store;
use serde::Deserialize;
use serde_json::{json, Value};

/// Most results per page.
pub const MAX_PAGE: usize = 50;
/// Hits read from the index per search (sorted by date afterwards).
const FETCH: usize = 500;

/// What to look for. Dates are `YYYY-MM-DD` (local).
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
pub struct MailQuery {
    pub query: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub subject: Option<String>,
    /// Inclusive.
    pub after: Option<String>,
    /// Exclusive.
    pub before: Option<String>,
    pub has_attachment: Option<bool>,
    pub unread: Option<bool>,
    pub starred: Option<bool>,
    /// A folder role: `inbox`, `sent` or `archive`.
    pub folder: Option<String>,
    pub limit: Option<usize>,
    /// `next_cursor` from the previous page.
    pub cursor: Option<String>,
}

/// One result with the folders it is filed in.
#[derive(Debug, Clone)]
pub struct Found {
    pub message: Message,
    pub folders: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Page {
    pub items: Vec<Found>,
    pub next_cursor: Option<String>,
}

fn parse_day(value: &str) -> Option<i64> {
    let date = chrono::NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d").ok()?;
    crate::deadlines::local_ts(date.and_hms_opt(0, 0, 0)?)
}

/// `value` when it holds more than whitespace.
fn given(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

/// A given `after`/`before` date, or an error naming the bad value.
fn date_arg(name: &str, value: &Option<String>) -> Result<Option<i64>, String> {
    given(value)
        .map(|v| {
            parse_day(v).ok_or_else(|| format!("{name} must be a date as YYYY-MM-DD (not {v:?})"))
        })
        .transpose()
}

fn parse_role(value: &str) -> Result<FolderRole, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "inbox" => Ok(FolderRole::Inbox),
        "sent" => Ok(FolderRole::Sent),
        "archive" => Ok(FolderRole::Archive),
        other => Err(format!(
            "folder must be inbox, sent or archive (not {other})"
        )),
    }
}

fn parse_cursor(value: &str) -> Result<(i64, String), String> {
    let (date, id) = value.split_once(':').ok_or("invalid cursor")?;
    Ok((date.parse().map_err(|_| "invalid cursor")?, id.to_string()))
}

/// Folder names and roles of the given accounts.
fn folders_of(store: &Store, accounts: &[String]) -> HashMap<String, (String, Option<FolderRole>)> {
    let mut map = HashMap::new();
    for account in accounts {
        for folder in store.list_folders(account).unwrap_or_default() {
            map.insert(
                folder.id.clone(),
                (folder.name.clone(), folder.role.clone()),
            );
        }
    }
    map
}

/// Search `accounts` (ids). Needs at least one of query, from, to,
/// subject, after or before; for "what's new" use the store's recent mail.
pub fn search(
    store: &Store,
    index: &TantivySearch,
    accounts: &[String],
    q: &MailQuery,
) -> Result<Page, String> {
    search_with(store, index, accounts, q, FETCH)
}

/// Rounds of date windows tried for one page (filters can empty a window).
const MAX_WINDOWS: usize = 6;
/// Most matches read from a single second (when one second alone holds
/// more than one read).
const MAX_ONE_SECOND: usize = 5000;
const DAY_SECS: i64 = 86_400;

fn search_with(
    store: &Store,
    index: &TantivySearch,
    accounts: &[String],
    q: &MailQuery,
    fetch: usize,
) -> Result<Page, String> {
    if accounts.is_empty() {
        return Ok(Page {
            items: Vec::new(),
            next_cursor: None,
        });
    }
    // Empty or blank values are as good as absent.
    let text = given(&q.query);
    let from = given(&q.from);
    let to = given(&q.to);
    let subject = given(&q.subject);
    let after = date_arg("after", &q.after)?;
    let before = date_arg("before", &q.before)?;
    let has_terms = text.is_some()
        || from.is_some()
        || to.is_some()
        || subject.is_some()
        || after.is_some()
        || before.is_some();
    if !has_terms {
        return Err(
            "Give a query, a sender, a subject or a date range (for recent mail, list recent mail instead)"
                .into(),
        );
    }
    let role = q.folder.as_deref().map(parse_role).transpose()?;
    let cursor = q.cursor.as_deref().map(parse_cursor).transpose()?;
    let limit = q.limit.unwrap_or(20).clamp(1, MAX_PAGE);
    let folders = folders_of(store, accounts);
    let params = |from_ts: i64, to_ts: i64, limit: usize| AdvancedSearchParams {
        text,
        from,
        to,
        subject,
        date_from: Some(from_ts),
        date_to: Some(to_ts),
        has_attachment: q.has_attachment,
        folder_id: None,
        account_ids: accounts,
        limit,
    };
    // One view of the index for the whole page: a commit landing between a
    // count and the read that follows it can't push matches out of a window.
    let snapshot = index.snapshot();
    let count = |from_ts: i64, to_ts: i64| {
        snapshot
            .count(&params(from_ts, to_ts, 0))
            .map_err(|e| e.to_string())
    };

    // The index ranks by relevance, not date, so a page is read from date
    // windows, newest first: each window is the widest one ending at
    // `upper` with at most `fetch` matches, so every match in it is read
    // and the newest ones are exact. Windows move back in time until the
    // page is full (filters such as unread or spam can thin a window).
    let floor = after.unwrap_or(0);
    let mut upper = before
        .map(|d| d - 1)
        .unwrap_or(pebble_search::FAR_FUTURE_SECS);
    if let Some((date, _)) = &cursor {
        upper = upper.min(*date);
    }
    let mut messages: Vec<Message> = Vec::new();
    let mut folder_ids: HashMap<String, Vec<String>> = HashMap::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut exhausted = false;
    for _ in 0..MAX_WINDOWS {
        if upper < floor {
            exhausted = true;
            break;
        }
        // Mail is rarely from the future (a day of slack for clocks and
        // zones), so the search for a window starts there; mail dated
        // later still counts and is read.
        let now = chrono::Utc::now().timestamp() + DAY_SECS;
        let (lower, read) = window(floor, upper, upper.min(now), fetch, &count)?;
        let hits = snapshot
            .search(&params(lower, upper, read))
            .map_err(|e| e.to_string())?;
        let ids: Vec<String> = hits
            .iter()
            .map(|h| h.message_id.clone())
            .filter(|id| seen.insert(id.clone()))
            .collect();
        let mut found = store.get_messages_batch(&ids).map_err(|e| e.to_string())?;
        let found_folders = store
            .get_message_folder_ids_batch(&ids)
            .map_err(|e| e.to_string())?;
        found.retain(|m| keep(m, q, accounts, role.as_ref(), &found_folders, &folders));
        if let Some((date, id)) = &cursor {
            found.retain(|m| (m.date, m.id.as_str()) < (*date, id.as_str()));
        }
        folder_ids.extend(found_folders);
        messages.extend(found);
        if lower <= floor {
            exhausted = true;
            break;
        }
        if messages.len() > limit {
            break;
        }
        upper = lower - 1;
    }

    // Newest first; ties by id, so the cursor is exact.
    messages.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| b.id.cmp(&a.id)));
    let more = messages.len() > limit || !exhausted;
    messages.truncate(limit);
    let next_cursor = more.then(|| match messages.last() {
        Some(m) => format!("{}:{}", m.date, m.id),
        // Nothing passed the filters in the windows read so far: go on
        // with the windows not read yet (dates up to `upper`).
        None => format!("{}:", upper + 1),
    });
    let items = messages
        .into_iter()
        .map(|message| {
            let names = folder_ids
                .get(&message.id)
                .map(|ids| {
                    ids.iter()
                        .filter_map(|f| folders.get(f).map(|(n, _)| n.clone()))
                        .collect()
                })
                .unwrap_or_default();
            Found {
                message,
                folders: names,
            }
        })
        .collect();
    Ok(Page { items, next_cursor })
}

/// The window to read next, ending at `upper`: its start (the smallest one
/// at or after `floor` whose window holds at most `fetch` matches) and how
/// many hits to read so the whole window is read. When the single second
/// `upper` alone holds more than `fetch`, all of it is read (up to
/// [`MAX_ONE_SECOND`]). Recent windows cost a few counts: the start steps
/// back from `anchor` (`upper`, or now when `upper` is far ahead) a day,
/// two, four… before bisecting.
fn window(
    floor: i64,
    upper: i64,
    anchor: i64,
    fetch: usize,
    count: &dyn Fn(i64, i64) -> Result<usize, String>,
) -> Result<(i64, usize), String> {
    if count(floor, upper)? <= fetch {
        return Ok((floor, fetch));
    }
    // `good` fits (`upper + 1` is the empty window); `bad` doesn't.
    let mut good = upper + 1;
    let mut bad = floor;
    if anchor < upper && count(anchor + 1, upper)? <= fetch {
        good = anchor + 1;
    }
    let mut step = DAY_SECS;
    loop {
        let start = anchor.saturating_sub(step - 1).max(floor);
        if start <= bad {
            break;
        }
        if count(start, upper)? <= fetch {
            good = start;
            step = step.saturating_mul(2);
        } else {
            bad = start;
            break;
        }
    }
    let (mut lo, mut hi) = (bad + 1, good);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if count(mid, upper)? <= fetch {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    if lo <= upper {
        return Ok((lo, fetch));
    }
    // More than `fetch` in the second `upper` alone: read all of it.
    let all = count(upper, upper)?;
    if all > MAX_ONE_SECOND {
        tracing::warn!(
            all,
            "mail search: more matches in one second than can be read"
        );
    }
    Ok((upper, all.min(MAX_ONE_SECOND)))
}

/// The message is in one of `accounts` (the index filter ensures it; this
/// double-checks), passes the query's filters, isn't a draft or deleted,
/// and isn't filed in spam or trash.
fn keep(
    message: &Message,
    q: &MailQuery,
    accounts: &[String],
    role: Option<&FolderRole>,
    folder_ids: &HashMap<String, Vec<String>>,
    folders: &HashMap<String, (String, Option<FolderRole>)>,
) -> bool {
    if message.is_deleted || message.is_draft || !accounts.contains(&message.account_id) {
        return false;
    }
    if q.unread.is_some_and(|unread| unread == message.is_read)
        || q.starred
            .is_some_and(|starred| starred != message.is_starred)
    {
        return false;
    }
    let roles: Vec<Option<FolderRole>> = folder_ids
        .get(&message.id)
        .map(|ids| {
            ids.iter()
                .map(|f| folders.get(f).and_then(|(_, r)| r.clone()))
                .collect()
        })
        .unwrap_or_default();
    !roles
        .iter()
        .any(|r| matches!(r, Some(FolderRole::Spam | FolderRole::Trash)))
        && role.is_none_or(|want| roles.iter().any(|r| r.as_ref() == Some(want)))
}

/// `messages` without those filed in spam or trash.
pub fn outside_spam_and_trash(store: &Store, messages: &[Message]) -> Vec<Message> {
    let ids: Vec<String> = messages.iter().map(|m| m.id.clone()).collect();
    let folder_ids = store.get_message_folder_ids_batch(&ids).unwrap_or_default();
    let mut accounts: Vec<String> = messages.iter().map(|m| m.account_id.clone()).collect();
    accounts.sort();
    accounts.dedup();
    let folders = folders_of(store, &accounts);
    messages
        .iter()
        .filter(|m| {
            !folder_ids.get(&m.id).is_some_and(|ids| {
                ids.iter().any(|f| {
                    matches!(
                        folders.get(f).and_then(|(_, r)| r.clone()),
                        Some(FolderRole::Spam | FolderRole::Trash)
                    )
                })
            })
        })
        .cloned()
        .collect()
}

/// What a search covered, per account (id → email).
pub fn coverage(store: &Store, accounts: &[(String, String)]) -> Value {
    let per_account: Vec<Value> = accounts
        .iter()
        .map(|(id, email)| {
            json!({
                "account": email,
                "synced_since": store
                    .earliest_message_date(id)
                    .ok()
                    .flatten()
                    .map(crate::agent::capabilities::local_day),
            })
        })
        .collect();
    json!({
        "accounts": per_account,
        "excluded": ["spam", "trash", "drafts"],
        "note": "Only mail synced to this device, in the accounts listed. No match doesn't mean the mail doesn't exist.",
    })
}

#[cfg(test)]
mod tests;
