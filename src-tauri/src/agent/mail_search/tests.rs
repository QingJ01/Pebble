use super::*;
use pebble_core::{Account, EmailAddress, Folder, FolderType, ProviderType};

fn account(id: &str, email: &str) -> Account {
    Account {
        id: id.into(),
        email: email.into(),
        display_name: "Me".into(),
        color: None,
        account_label: None,
        provider_display_name: None,
        provider: ProviderType::Imap,
        created_at: 0,
        updated_at: 0,
    }
}

fn folder(id: &str, account: &str, role: FolderRole) -> Folder {
    Folder {
        id: id.into(),
        account_id: account.into(),
        remote_id: id.into(),
        name: format!("{role:?}"),
        folder_type: FolderType::Folder,
        role: Some(role),
        parent_id: None,
        color: None,
        is_system: true,
        sort_order: 0,
    }
}

#[allow(clippy::too_many_arguments)]
fn put(
    store: &Store,
    index: &TantivySearch,
    id: &str,
    account: &str,
    folder: &str,
    subject: &str,
    date: i64,
    read: bool,
) {
    let message = Message {
        id: id.into(),
        account_id: account.into(),
        remote_id: id.into(),
        message_id_header: None,
        in_reply_to: None,
        references_header: None,
        thread_id: Some(format!("t-{id}")),
        subject: subject.into(),
        snippet: subject.into(),
        from_address: "dana@partner.example".into(),
        from_name: "Dana".into(),
        to_list: vec![EmailAddress {
            name: None,
            address: "me@work.example".into(),
        }],
        cc_list: vec![],
        bcc_list: vec![],
        body_text: format!("{subject} body"),
        body_html_raw: String::new(),
        has_attachments: false,
        is_read: read,
        is_starred: false,
        is_draft: false,
        date,
        remote_version: None,
        is_deleted: false,
        deleted_at: None,
        created_at: 0,
        updated_at: 0,
    };
    store
        .insert_message(&message, &[folder.to_string()])
        .unwrap();
    index
        .index_message(&message, &[folder.to_string()])
        .unwrap();
}

fn fixture() -> (Store, TantivySearch) {
    let store = Store::open_in_memory().unwrap();
    let index = TantivySearch::open_in_memory().unwrap();
    store
        .insert_account(&account("work", "me@work.example"))
        .unwrap();
    store
        .insert_account(&account("home", "me@home.example"))
        .unwrap();
    for (id, acct, role) in [
        ("w-in", "work", FolderRole::Inbox),
        ("w-sent", "work", FolderRole::Sent),
        ("w-spam", "work", FolderRole::Spam),
        ("w-trash", "work", FolderRole::Trash),
        ("h-in", "home", FolderRole::Inbox),
    ] {
        store.insert_folder(&folder(id, acct, role)).unwrap();
    }
    put(
        &store,
        &index,
        "a",
        "work",
        "w-in",
        "Budget plan",
        1_000,
        false,
    );
    put(
        &store,
        &index,
        "b",
        "work",
        "w-sent",
        "Budget reply",
        2_000,
        true,
    );
    put(
        &store,
        &index,
        "c",
        "work",
        "w-spam",
        "Budget offer",
        3_000,
        false,
    );
    put(
        &store,
        &index,
        "d",
        "work",
        "w-trash",
        "Budget old",
        4_000,
        true,
    );
    put(
        &store,
        &index,
        "e",
        "home",
        "h-in",
        "Budget at home",
        5_000,
        false,
    );
    // Many matches in another account (the index's account filter is
    // tested in pebble-search; `searches_only_the_accounts…` reads them
    // with a tiny `fetch`).
    for i in 0..40 {
        put(
            &store,
            &index,
            &format!("x{i}"),
            "home",
            "h-in",
            "Budget noise",
            6_000 + i,
            false,
        );
    }
    index.commit().unwrap();
    (store, index)
}

fn ids(page: &Page) -> Vec<&str> {
    page.items.iter().map(|f| f.message.id.as_str()).collect()
}

#[test]
fn searches_only_the_accounts_newest_first_without_spam_or_trash() {
    let (store, index) = fixture();
    let q = MailQuery {
        query: Some("budget".into()),
        ..Default::default()
    };
    let page = search(&store, &index, &["work".to_string()], &q).unwrap();
    assert_eq!(ids(&page), vec!["b", "a"]);
    assert_eq!(page.items[0].folders, vec!["Sent".to_string()]);
    // Reading two hits at a time, home's 41 newer matches don't crowd
    // work's out.
    let page = search_with(&store, &index, &["work".to_string()], &q, 2).unwrap();
    assert_eq!(ids(&page), vec!["b", "a"]);
    assert_eq!(page.next_cursor, None);
}

#[test]
fn filters_by_unread_folder_and_pages_stably() {
    let (store, index) = fixture();
    let work = ["work".to_string()];
    let unread = MailQuery {
        query: Some("budget".into()),
        unread: Some(true),
        ..Default::default()
    };
    assert_eq!(
        ids(&search(&store, &index, &work, &unread).unwrap()),
        vec!["a"]
    );
    let sent = MailQuery {
        query: Some("budget".into()),
        folder: Some("sent".into()),
        ..Default::default()
    };
    assert_eq!(
        ids(&search(&store, &index, &work, &sent).unwrap()),
        vec!["b"]
    );
    assert!(search(
        &store,
        &index,
        &work,
        &MailQuery {
            query: Some("x".into()),
            folder: Some("spam".into()),
            ..Default::default()
        }
    )
    .is_err());

    let home = ["home".to_string()];
    let first = search(
        &store,
        &index,
        &home,
        &MailQuery {
            query: Some("budget".into()),
            limit: Some(10),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(first.items.len(), 10);
    let cursor = first.next_cursor.clone().unwrap();
    let second = search(
        &store,
        &index,
        &home,
        &MailQuery {
            query: Some("budget".into()),
            limit: Some(10),
            cursor: Some(cursor),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(second
        .items
        .iter()
        .all(|f| f.message.date < first.items[9].message.date));
}

#[test]
fn needs_something_to_search_for() {
    let (store, index) = fixture();
    assert!(search(&store, &index, &["work".to_string()], &MailQuery::default()).is_err());
    assert!(search(
        &store,
        &index,
        &[],
        &MailQuery {
            query: Some("budget".into()),
            ..Default::default()
        }
    )
    .unwrap()
    .items
    .is_empty());
    let messages = store
        .get_messages_batch(&["a".into(), "c".into(), "d".into()])
        .unwrap();
    let kept: Vec<String> = outside_spam_and_trash(&store, &messages)
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(kept, vec!["a".to_string()]);
}

/// More matches than one index read: pages are still exactly newest first,
/// and paging reaches every match once.
#[test]
fn pages_are_newest_first_beyond_one_index_read() {
    let (store, index) = fixture();
    let home = vec!["home".to_string()];
    let mut q = MailQuery {
        query: Some("Budget".into()),
        limit: Some(3),
        ..Default::default()
    };
    let mut all = Vec::new();
    for _ in 0..30 {
        let page = search_with(&store, &index, &home, &q, 5).unwrap();
        if all.is_empty() {
            assert_eq!(
                ids(&page),
                ["x39", "x38", "x37"],
                "the newest, not the most relevant"
            );
        }
        all.extend(ids(&page).into_iter().map(str::to_string));
        match page.next_cursor {
            Some(cursor) => q.cursor = Some(cursor),
            None => break,
        }
    }
    assert_eq!(all.len(), 41, "40 noise mails and e, each once: {all:?}");
    let mut sorted = all.clone();
    sorted.sort();
    sorted.dedup();
    let mut want: Vec<String> = (0..40).map(|i| format!("x{i}")).collect();
    want.push("e".into());
    want.sort();
    assert_eq!(sorted, want);
    assert_eq!(all.last().map(String::as_str), Some("e"));

    // A date range alone works the same way.
    let dated = MailQuery {
        // Fixture dates are seconds after 1970; "before" works in any zone.
        before: Some("2100-01-01".into()),
        limit: Some(2),
        ..Default::default()
    };
    let page = search_with(&store, &index, &home, &dated, 5).unwrap();
    assert_eq!(ids(&page), ["x39", "x38"]);
}

/// A filter that matches nothing still ends: pages may come back empty
/// while older windows remain, but the cursor always moves back in time.
#[test]
fn a_filter_that_thins_every_window_still_ends() {
    let (store, index) = fixture();
    let home = vec!["home".to_string()];
    let mut q = MailQuery {
        query: Some("Budget".into()),
        unread: Some(false),
        ..Default::default()
    };
    let mut pages = 0;
    loop {
        pages += 1;
        assert!(pages < 20, "paging never ended");
        let page = search_with(&store, &index, &home, &q, 2).unwrap();
        assert!(page.items.is_empty(), "nothing read in home");
        match page.next_cursor {
            Some(cursor) => q.cursor = Some(cursor),
            None => break,
        }
    }
}

/// Pages through every match once, `fetch` hits per index read.
fn page_all(
    store: &Store,
    index: &TantivySearch,
    accounts: &[String],
    mut q: MailQuery,
    fetch: usize,
) -> Vec<String> {
    let mut all = Vec::new();
    for _ in 0..100 {
        let page = search_with(store, index, accounts, &q, fetch).unwrap();
        all.extend(ids(&page).into_iter().map(str::to_string));
        match page.next_cursor {
            Some(cursor) => q.cursor = Some(cursor),
            None => return all,
        }
    }
    panic!("paging never ended");
}

/// More matches in one second than one index read: none is skipped.
#[test]
fn more_matches_in_one_second_than_one_read() {
    let (store, index) = fixture();
    for i in 0..9 {
        put(
            &store,
            &index,
            &format!("s{i}"),
            "work",
            "w-in",
            "Budget same second",
            7_000,
            false,
        );
    }
    index.commit().unwrap();
    let work = vec!["work".to_string()];
    let all = page_all(
        &store,
        &index,
        &work,
        MailQuery {
            query: Some("budget".into()),
            limit: Some(4),
            ..Default::default()
        },
        3,
    );
    let mut want: Vec<String> = (0..9).rev().map(|i| format!("s{i}")).collect();
    want.extend(["b".to_string(), "a".to_string()]);
    assert_eq!(all, want, "newest first, ties by id, each once");
}

#[test]
fn blank_filters_are_absent_and_bad_dates_are_errors() {
    let (store, index) = fixture();
    let work = ["work".to_string()];
    let blank = MailQuery {
        query: Some(" ".into()),
        from: Some("".into()),
        to: Some("  ".into()),
        subject: Some("".into()),
        after: Some("".into()),
        ..Default::default()
    };
    assert!(search(&store, &index, &work, &blank).is_err());
    // A blank filter beside a real one adds nothing.
    let page = search(
        &store,
        &index,
        &work,
        &MailQuery {
            query: Some("budget".into()),
            from: Some("".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(ids(&page), vec!["b", "a"]);
    for (after, before) in [(Some("last week"), None), (None, Some("2024-13-01"))] {
        let err = search(
            &store,
            &index,
            &work,
            &MailQuery {
                query: Some("budget".into()),
                after: after.map(Into::into),
                before: before.map(Into::into),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("YYYY-MM-DD"), "{err}");
        assert!(err.contains(after.or(before).unwrap()), "{err}");
    }
}

/// Recent windows are found with a few counts, not a bisection of all time.
#[test]
fn recent_windows_cost_few_counts() {
    let now: i64 = 1_800_000_000;
    // One match every 8640 s (10 a day) for the last ten years; a read
    // holds 20 matches.
    const GAP: i64 = 8_640;
    let first = now - 3_650 * DAY_SECS;
    // Matches at `first + k * GAP` for k >= 0 up to `now`.
    let upto = |t: i64| -> i64 {
        if t < first {
            0
        } else {
            (t.min(now) - first) / GAP + 1
        }
    };
    let calls = std::cell::Cell::new(0);
    let count = |from: i64, to: i64| -> Result<usize, String> {
        calls.set(calls.get() + 1);
        Ok((upto(to) - upto(from - 1)).max(0) as usize)
    };
    let (lower, read) = window(0, now, now, 20, &count).unwrap();
    assert_eq!(read, 20);
    assert!(count(lower, now).unwrap() <= 20);
    assert!(count(lower - 1, now).unwrap() > 20, "the widest window");
    calls.set(0);
    window(0, now, now, 20, &count).unwrap();
    assert!(calls.get() <= 24, "{} counts", calls.get());
    // With no upper bound, starting from now costs about the same and the
    // window is the same.
    calls.set(0);
    let far = pebble_search::FAR_FUTURE_SECS;
    let (far_lower, _) = window(0, far, now + DAY_SECS, 20, &count).unwrap();
    assert_eq!(far_lower, lower);
    assert!(calls.get() <= 26, "{} counts", calls.get());
}
