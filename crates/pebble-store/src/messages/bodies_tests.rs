use super::*;
use pebble_core::{Account, Folder, FolderType, ProviderType};

fn folder(id: &str) -> Folder {
    Folder {
        id: id.to_string(),
        account_id: "acct".to_string(),
        remote_id: id.to_string(),
        name: id.to_string(),
        folder_type: FolderType::Folder,
        role: None,
        parent_id: None,
        color: None,
        is_system: true,
        sort_order: 0,
    }
}

fn store() -> Store {
    let store = Store::open_in_memory().unwrap();
    store
        .insert_account(&Account {
            account_label: None,
            provider_display_name: None,
            id: "acct".to_string(),
            email: "me@example.com".to_string(),
            display_name: "Me".to_string(),
            color: None,
            provider: ProviderType::Imap,
            created_at: 1,
            updated_at: 1,
        })
        .unwrap();
    store.insert_folder(&folder("inbox")).unwrap();
    store.insert_folder(&folder("archive")).unwrap();
    store
}

struct NoThreads;

impl MessageBatchObserver for NoThreads {
    fn before_write(&mut self, _: &mut Message) {}
    fn after_write(&mut self, _: &Message) {}
}

fn listed(uid: u32) -> MessageWrite {
    MessageWrite {
        message: Message {
            id: format!("m{uid}"),
            account_id: "acct".to_string(),
            remote_id: uid.to_string(),
            message_id_header: Some(format!("<m{uid}@example.com>")),
            in_reply_to: None,
            references_header: None,
            thread_id: Some(format!("t{uid}")),
            subject: format!("Subject {uid}"),
            snippet: String::new(),
            from_address: "sender@example.com".to_string(),
            from_name: String::new(),
            to_list: Vec::new(),
            cc_list: Vec::new(),
            bcc_list: Vec::new(),
            body_text: String::new(),
            body_html_raw: String::new(),
            has_attachments: false,
            body_state: BodyState::HeaderOnly,
            is_read: false,
            is_starred: true,
            is_draft: false,
            date: 1_000 + i64::from(uid),
            remote_version: None,
            is_deleted: false,
            deleted_at: None,
            created_at: 7,
            updated_at: 7,
        },
        folder_ids: vec!["inbox".to_string()],
        attachments: Vec::new(),
        remote_size: uid * 100,
    }
}

fn list_headers(store: &Store, uids: std::ops::RangeInclusive<u32>) {
    let mut batch: Vec<_> = uids.map(listed).collect();
    let results = store
        .replace_messages_with_attachments(&mut batch, &mut NoThreads)
        .unwrap();
    assert!(results.iter().all(Result::is_ok));
}

fn body(uid: u32) -> BodyWrite {
    BodyWrite {
        message_id: format!("m{uid}"),
        snippet: "Hello".to_string(),
        body_text: "Hello there".to_string(),
        body_html_raw: "<p>Hello there</p>".to_string(),
        has_attachments: true,
        attachments: vec![Attachment {
            id: format!("a{uid}"),
            message_id: format!("m{uid}"),
            filename: "a.pdf".to_string(),
            mime_type: "application/pdf".to_string(),
            size: 3,
            local_path: Some(format!("/nowhere/{uid}")),
            content_id: None,
            is_inline: false,
        }],
    }
}

fn pending_ids(store: &Store, now: i64) -> Vec<String> {
    store
        .list_pending_bodies("acct", now, 100)
        .unwrap()
        .into_iter()
        .map(|pending| pending.message_id)
        .collect()
}

#[test]
fn header_only_messages_are_listed_counted_and_queued_newest_first() {
    let store = store();
    list_headers(&store, 1..=3);
    let list = store.list_messages_by_folder("inbox", 10, 0).unwrap();
    assert_eq!(list.len(), 3);
    let starred = store.list_starred_messages("acct", None, 10, 0).unwrap();
    assert_eq!(starred.len(), 3);
    let pending = store.list_pending_bodies("acct", 0, 2).unwrap();
    assert_eq!(pending[0].message_id, "m3");
    assert_eq!(pending[1].message_id, "m2");
    assert_eq!(pending[0].size, 300);
    assert_eq!(pending[0].listed_uid, Some(3));
    assert_eq!(pending[0].listed_folder_id.as_deref(), Some("inbox"));
    // Never mistaken for a message whose attachments went missing.
    let incomplete = store
        .get_incomplete_attachment_message_map_by_remote_ids(
            "acct",
            Some("inbox"),
            &["1".to_string(), "2".to_string(), "3".to_string()],
        )
        .unwrap();
    assert!(incomplete.is_empty());
}

#[test]
fn a_body_keeps_what_changed_since_the_headers_were_stored() {
    let store = store();
    list_headers(&store, 1..=1);
    store
        .update_message_flags("m1", Some(true), Some(false))
        .unwrap();
    store
        .move_message_to_folder_with_remote_id("m1", "archive", "77")
        .unwrap();
    let pending = store.get_pending_body("m1").unwrap().unwrap();
    assert_eq!(pending.folder_id.as_deref(), Some("archive"));
    assert_eq!(pending.remote_id, "77");
    assert_eq!(pending.listed_uid, Some(1));

    let results = store.complete_message_bodies(&[body(1)]).unwrap();
    assert!(matches!(results[..], [Ok(true)]));
    let message = store.get_message("m1").unwrap().unwrap();
    assert_eq!(message.body_state, BodyState::Complete);
    assert_eq!(message.body_text, "Hello there");
    assert_eq!(message.snippet, "Hello");
    assert!(message.has_attachments && message.is_read && !message.is_starred);
    assert_eq!(message.remote_id, "77");
    assert_eq!(message.thread_id.as_deref(), Some("t1"));
    assert_eq!(message.created_at, 7);
    assert_eq!(
        store.get_message_folder_ids("m1").unwrap(),
        vec!["archive".to_string()]
    );
    assert_eq!(store.list_attachments_by_message("m1").unwrap().len(), 1);
    assert!(store
        .list_search_pending()
        .unwrap()
        .contains(&("m1".to_string(), "index".to_string())));
    assert_eq!(store.next_pending_body_at("acct").unwrap(), None);

    // The same body again, or one for a message that is gone, does nothing.
    let mut again = body(1);
    again.body_text = "Other".to_string();
    let results = store.complete_message_bodies(&[again, body(9)]).unwrap();
    assert!(matches!(results[..], [Ok(false), Ok(false)]));
    let message = store.get_message("m1").unwrap().unwrap();
    assert_eq!(message.body_text, "Hello there");
    assert_eq!(store.list_attachments_by_message("m1").unwrap().len(), 1);
}

#[test]
fn a_failed_body_waits_and_deleted_messages_are_not_asked_for() {
    let store = store();
    list_headers(&store, 1..=3);
    store
        .record_body_failure("m3", BodyState::Failed, 500, "refused")
        .unwrap();
    store.soft_delete_message("m2").unwrap();
    assert_eq!(pending_ids(&store, 499), ["m1"]);
    assert_eq!(pending_ids(&store, 500), ["m3", "m1"]);
    let failed = store.get_pending_body("m3").unwrap().unwrap();
    assert_eq!((failed.attempts, failed.body_state), (1, BodyState::Failed));
    assert_eq!(store.next_pending_body_at("acct").unwrap(), Some(0));
    assert!(matches!(
        store.complete_message_bodies(&[body(3)]).unwrap()[..],
        [Ok(true)]
    ));
    // A late failure must not undo the body that arrived.
    store
        .record_body_failure("m3", BodyState::Failed, 900, "refused")
        .unwrap();
    let message = store.get_message("m3").unwrap().unwrap();
    assert_eq!(message.body_state, BodyState::Complete);

    store.hard_delete_messages(&["m1".to_string()]).unwrap();
    assert!(store.get_pending_body("m1").unwrap().is_none());
}

#[test]
fn a_uidvalidity_reset_replaces_header_only_rows_with_complete_ones() {
    let store = store();
    list_headers(&store, 1..=2);
    let mut fresh = listed(1);
    fresh.message.id = "new".to_string();
    fresh.message.remote_id = "50".to_string();
    fresh.message.body_state = BodyState::Complete;
    fresh.message.body_text = "Hello".to_string();
    store
        .reconcile_imap_folder_uidvalidity(
            "acct",
            "inbox",
            vec![ImapFolderSnapshotMessage {
                message: fresh.message,
                attachments: Vec::new(),
            }],
        )
        .unwrap();
    let message = store.get_message("m1").unwrap().unwrap();
    assert_eq!(message.body_state, BodyState::Complete);
    assert_eq!(message.body_text, "Hello");
    assert!(store.get_message("m2").unwrap().is_none());
    assert_eq!(store.next_pending_body_at("acct").unwrap(), None);
}

#[test]
fn pending_bodies_are_read_in_order_from_the_partial_index() {
    let store = store();
    let plan: Vec<String> = store
        .with_read(|conn| {
            let mut stmt = conn.prepare(
                "EXPLAIN QUERY PLAN SELECT m.id
                 FROM messages m LEFT JOIN pending_bodies p ON p.message_id = m.id
                 WHERE m.account_id = 'acct' AND m.body_state <> 'complete' AND m.is_deleted = 0
                   AND COALESCE(p.next_attempt_at, 0) <= 5
                 ORDER BY m.date DESC, m.id DESC LIMIT 10",
            )?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(3))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .unwrap();
    let plan = plan.join("\n");
    assert!(plan.contains("idx_messages_pending_body"), "{plan}");
    assert!(!plan.contains("TEMP B-TREE"), "{plan}");
}

#[test]
fn a_downloaded_body_without_a_quoted_image_is_not_asked_for_again() {
    let store = store();
    list_headers(&store, 1..=1);
    let mut body = body(1);
    body.body_html_raw = r#"<img src="cid:quoted">"#.to_string();
    let results = store.complete_message_bodies(&[body]).unwrap();
    assert!(matches!(results[..], [Ok(true)]));
    let incomplete = store
        .get_incomplete_attachment_message_map_by_remote_ids("acct", None, &["1".to_string()])
        .unwrap();
    assert!(incomplete.is_empty());
}
