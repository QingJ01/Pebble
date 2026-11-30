use crate::Store;
use pebble_core::*;

fn setup_store_with_message(is_deleted: bool, deleted_at: Option<i64>) -> (Store, String) {
    let store = Store::open_in_memory().unwrap();
    let now = now_timestamp();
    let account = Account {
        account_label: None,
        provider_display_name: None,
        id: new_id(),
        email: "test@example.com".to_string(),
        display_name: "Test".to_string(),
        color: None,
        provider: ProviderType::Imap,
        created_at: now,
        updated_at: now,
    };
    store.insert_account(&account).unwrap();
    let folder = Folder {
        id: new_id(),
        account_id: account.id.clone(),
        remote_id: "INBOX".to_string(),
        name: "Inbox".to_string(),
        folder_type: FolderType::Folder,
        role: Some(FolderRole::Inbox),
        parent_id: None,
        color: None,
        is_system: true,
        sort_order: 0,
    };
    store.insert_folder(&folder).unwrap();
    let msg = Message {
        id: new_id(),
        account_id: account.id.clone(),
        remote_id: "999".to_string(),
        message_id_header: None,
        in_reply_to: None,
        references_header: None,
        thread_id: None,
        subject: "Test".to_string(),
        snippet: "test".to_string(),
        from_address: "a@b.com".to_string(),
        from_name: "A".to_string(),
        to_list: vec![],
        cc_list: vec![],
        bcc_list: vec![],
        body_text: "body".to_string(),
        body_html_raw: "<p>body</p>".to_string(),
        has_attachments: false,
        is_read: false,
        is_starred: false,
        is_draft: false,
        date: now,
        remote_version: None,
        is_deleted,
        deleted_at,
        created_at: now,
        updated_at: now,
    };
    store
        .insert_message(&msg, std::slice::from_ref(&folder.id))
        .unwrap();
    (store, msg.id)
}

#[test]
fn test_purge_old_tombstone() {
    let thirty_one_days_ago = pebble_core::now_timestamp() - (31 * 24 * 3600);
    let (store, msg_id) = setup_store_with_message(true, Some(thirty_one_days_ago));
    let purged = store.purge_old_tombstones(30 * 24 * 3600).unwrap();
    assert_eq!(purged, 1);
    // Verify message is physically gone
    let fetched = store.get_message(&msg_id).unwrap();
    assert!(fetched.is_none());
}

#[test]
fn test_recent_tombstone_not_purged() {
    let one_day_ago = pebble_core::now_timestamp() - (24 * 3600);
    let (store, msg_id) = setup_store_with_message(true, Some(one_day_ago));
    let purged = store.purge_old_tombstones(30 * 24 * 3600).unwrap();
    assert_eq!(purged, 0);
    let fetched = store.get_message(&msg_id).unwrap();
    assert!(fetched.is_some());
}

#[test]
fn test_non_deleted_message_not_purged() {
    let (store, msg_id) = setup_store_with_message(false, None);
    let purged = store.purge_old_tombstones(30 * 24 * 3600).unwrap();
    assert_eq!(purged, 0);
    let fetched = store.get_message(&msg_id).unwrap();
    assert!(fetched.is_some());
}

#[test]
fn restore_soft_deleted_message_clears_tombstone() {
    let (store, id) = setup_store_with_message(true, Some(now_timestamp()));
    assert_eq!(
        store
            .bulk_restore_soft_deleted(&[(id.clone(), true, true)])
            .unwrap(),
        vec![id.clone()]
    );
    let message = store.get_message(&id).unwrap().unwrap();
    assert!(!message.is_deleted);
    assert_eq!(message.deleted_at, None);
    // The server's flags come along, and search gets a durable re-index.
    assert!(message.is_read && message.is_starred);
    assert_eq!(
        store.list_search_pending().unwrap(),
        vec![(id, "index".to_string())]
    );
}

#[test]
fn restore_skips_tombstone_whose_uid_is_held_by_a_live_message() {
    let (store, tombstone_id) = setup_store_with_message(true, Some(now_timestamp()));
    let folder_ids = store.get_message_folder_ids(&tombstone_id).unwrap();
    let mut live = store.get_message(&tombstone_id).unwrap().unwrap();
    live.id = new_id();
    live.is_deleted = false;
    live.deleted_at = None;
    store.insert_message(&live, &folder_ids).unwrap();

    assert_eq!(
        store
            .bulk_restore_soft_deleted(&[(tombstone_id.clone(), false, false)])
            .unwrap(),
        Vec::<String>::new()
    );
    assert!(store.list_search_pending().unwrap().is_empty());
    assert!(
        store
            .get_message(&tombstone_id)
            .unwrap()
            .unwrap()
            .is_deleted
    );
    let account_id = live.account_id.clone();
    assert_eq!(
        store
            .list_soft_deleted_imap_uids_by_folder(&account_id, &folder_ids[0])
            .unwrap(),
        vec![(tombstone_id, 999)]
    );
}
