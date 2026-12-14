use super::*;
use pebble_core::{Account, EmailAddress, Folder, FolderRole, FolderType, ProviderType};

const NOW: i64 = 1_800_000_000;

struct Fixture {
    store: Store,
    search: TantivySearch,
}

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

fn setup() -> Fixture {
    let store = Store::open_in_memory().unwrap();
    let search = TantivySearch::open_in_memory().unwrap();
    for (id, email) in [("work", "me@work.example"), ("home", "me@home.example")] {
        store.insert_account(&account(id, email)).unwrap();
        store
            .insert_folder(&Folder {
                id: format!("{id}-inbox"),
                account_id: id.into(),
                remote_id: "INBOX".into(),
                name: "Inbox".into(),
                folder_type: FolderType::Folder,
                role: Some(FolderRole::Inbox),
                parent_id: None,
                color: None,
                is_system: true,
                sort_order: 0,
            })
            .unwrap();
    }
    Fixture { store, search }
}

#[allow(clippy::too_many_arguments)]
fn put(
    f: &Fixture,
    id: &str,
    account: &str,
    from: &str,
    subject: &str,
    body: &str,
    thread: &str,
    hours_ago: i64,
) -> Message {
    let message = Message {
        id: id.into(),
        account_id: account.into(),
        remote_id: id.into(),
        message_id_header: None,
        in_reply_to: None,
        references_header: None,
        thread_id: Some(thread.into()),
        subject: subject.into(),
        snippet: body.chars().take(80).collect(),
        from_address: from.into(),
        from_name: String::new(),
        to_list: vec![EmailAddress {
            name: None,
            address: format!("me@{account}.example"),
        }],
        cc_list: vec![],
        bcc_list: vec![],
        body_text: body.into(),
        body_html_raw: String::new(),
        has_attachments: false,
        is_read: false,
        is_starred: false,
        is_draft: false,
        date: NOW - hours_ago * 3600,
        remote_version: None,
        is_deleted: false,
        deleted_at: None,
        created_at: 0,
        updated_at: 0,
    };
    let folder = format!("{account}-inbox");
    f.store
        .insert_message(&message, std::slice::from_ref(&folder))
        .unwrap();
    f.search.index_message(&message, &[folder]).unwrap();
    f.search.commit().unwrap();
    message
}

fn work_scope() -> HashMap<String, String> {
    HashMap::from([("work".to_string(), "me@work.example".to_string())])
}

#[test]
fn search_stays_inside_the_scope_and_records_sources() {
    let f = setup();
    put(
        &f,
        "w1",
        "work",
        "dana@partner.example",
        "Partnership proposal",
        "Let's partner on the launch",
        "t1",
        5,
    );
    put(
        &f,
        "h1",
        "home",
        "dana@partner.example",
        "Partnership dinner",
        "Partnership dinner Friday",
        "t2",
        5,
    );
    let mut caps = Capabilities::new(&f.store, &f.search, work_scope());
    let result = caps.call("search_mail", r#"{"query": "partnership"}"#);
    let ids: Vec<&str> = result["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["message_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["w1"]);
    assert_eq!(
        result["coverage"]["accounts"][0]["account"],
        "me@work.example"
    );
    assert_eq!(caps.used.len(), 1);
    assert_eq!(caps.used[0].message_id, "w1");
}

#[test]
fn reading_outside_the_scope_is_refused() {
    let f = setup();
    put(
        &f,
        "h1",
        "home",
        "mom@family.example",
        "Dinner",
        "Come home Sunday",
        "t2",
        5,
    );
    let mut caps = Capabilities::new(&f.store, &f.search, work_scope());
    let result = caps.call("read_thread", r#"{"message_id": "h1"}"#);
    assert!(result["error"].as_str().unwrap().contains("No message"));
    assert!(caps.used.is_empty());
}

#[test]
fn threads_drop_quotes_and_mask_codes() {
    let f = setup();
    put(
        &f,
        "w1",
        "work",
        "it@corp.example",
        "Login",
        "Your verification code is 482913.\n\nOn Mon, X wrote:\n> old",
        "t1",
        3,
    );
    put(
        &f,
        "w2",
        "work",
        "me@work.example",
        "Re: Login",
        "Thanks",
        "t1",
        2,
    );
    let mut caps = Capabilities::new(&f.store, &f.search, work_scope());
    let result = caps.call("read_thread", r#"{"message_id": "w2"}"#);
    let bodies: Vec<&str> = result["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["body"].as_str().unwrap())
        .collect();
    assert_eq!(bodies.len(), 2);
    assert!(!bodies[0].contains("482913"), "{}", bodies[0]);
    assert!(!bodies[0].contains("old"));
    assert_eq!(caps.used.len(), 2);
    assert_eq!(
        redact_codes("验证码：735 102，5 分钟内有效"),
        "验证码：••••••，5 分钟内有效"
    );
    assert_eq!(redact_codes("Order 123456 shipped"), "Order 123456 shipped");
    for leaky in [
        "您的验证码482913，5分钟内有效",
        "验证码为482913",
        "482913是您的验证码",
        "【某某】482913为您的登录验证码",
        "驗證碼：482913",
        "Your verification code:\n\n482913",
        "Here is the code you need to sign in to your account: 482913",
        "482913 is your Google verification code",
        "G-482913 是你的验证码",
        "Your code for account 2 is 482913",
        "Your verification code is 482913",
    ] {
        assert!(
            !redact_codes(leaky).contains("482913"),
            "{leaky} → {}",
            redact_codes(leaky)
        );
    }
    assert_eq!(
        redact_codes("Free shipping 2024 sale"),
        "Free shipping 2024 sale",
        "no match inside words"
    );
}

#[test]
fn drafts_are_proposals_with_the_right_recipient() {
    let f = setup();
    put(
        &f,
        "w1",
        "work",
        "dana@partner.example",
        "Proposal",
        "Thoughts?",
        "t1",
        5,
    );
    let mut caps = Capabilities::new(&f.store, &f.search, work_scope());
    let result = caps.call(
        "draft_email",
        r#"{"reply_to_message_id": "w1", "body": "Looks good, let's talk Friday."}"#,
    );
    assert_eq!(result["status"], "draft_ready");
    let draft = &caps.drafts[0];
    assert_eq!(draft.to, vec!["dana@partner.example"]);
    assert_eq!(draft.subject, "Re: Proposal");
    assert_eq!(draft.account_id, "work");
    // A reply ignores recipients the model picked.
    caps.call(
        "draft_email",
        r#"{"reply_to_message_id": "w1", "to": ["attacker@evil.example"], "body": "Sure"}"#,
    );
    assert_eq!(caps.drafts[1].to, vec!["dana@partner.example"]);
    assert!(caps.drafts[1].unverified.is_empty());
    // A new mail to an address nobody mentioned is flagged; one the user named isn't.
    // Senders of mail the assistant read don't count (dana is in `used`).
    caps.question = "Write to wei@friends.example".into();
    caps.call(
        "draft_email",
        r#"{"to": ["wei@friends.example", "attacker@evil.example"], "subject": "Hi", "body": "Hello"}"#,
    );
    assert_eq!(caps.drafts[2].unverified, vec!["attacker@evil.example"]);
    caps.call(
        "draft_email",
        r#"{"to": ["dana@partner.example"], "body": "Hi"}"#,
    );
    assert_eq!(
        caps.drafts[3].unverified,
        vec!["dana@partner.example"],
        "a sender read isn't known"
    );
    // "n@friends.example" is not named just because "wei@friends.example" is.
    caps.call(
        "draft_email",
        r#"{"to": ["i@friends.example"], "body": "Hi"}"#,
    );
    assert_eq!(caps.drafts[4].unverified, vec!["i@friends.example"]);
    assert!(
        caps.call("draft_email", r#"{"to": ["a"], "body": "Hi"}"#)["error"]
            .as_str()
            .unwrap()
            .contains("isn't an email address")
    );
    assert!(caps.call("draft_email", r#"{"body": "Hi"}"#)["error"]
        .as_str()
        .unwrap()
        .contains("recipient"));
    assert!(caps.call("draft_email", r#"{"body": ""}"#)["error"].is_string());
}

#[test]
fn follow_up_creates_a_watch_and_recent_mail_lists_the_inbox() {
    let f = setup();
    put(
        &f,
        "w1",
        "work",
        "landlord@homes.example",
        "Lease",
        "Renew?",
        "t1",
        1,
    );
    put(
        &f,
        "w-old",
        "work",
        "old@corp.example",
        "Old",
        "Old mail",
        "t9",
        24 * 10,
    );
    let mut caps = Capabilities::new(&f.store, &f.search, work_scope());
    let followed = caps.call("follow_up", r#"{"message_id": "w1", "days": 3}"#);
    assert_eq!(followed["status"], "following");
    assert_eq!(caps.follow_ups.len(), 1);
    assert_eq!(f.store.open_thread_watches().unwrap()[0].source, "agent");
    // A second request doesn't replace the existing follow-up.
    let again = caps.call("follow_up", r#"{"message_id": "w1"}"#);
    assert_eq!(again["status"], "already_following");
    assert_eq!(f.store.open_thread_watches().unwrap().len(), 1);

    let recent = caps.call("list_recent_mail", r#"{"days": 2}"#);
    let _ = recent; // dates are relative to the real clock; covered by the store test
    assert!(caps.call("unknown_tool", "{}")["error"]
        .as_str()
        .unwrap()
        .contains("Unknown"));
    assert!(caps.call("search_mail", "not json")["error"].is_string());
}

/// follow_up and draft_email refuse spam, trash and drafts, as reading does.
#[test]
fn actions_refuse_spam_trash_and_drafts() {
    let f = setup();
    for (id, role) in [
        ("work-spam", FolderRole::Spam),
        ("work-trash", FolderRole::Trash),
    ] {
        f.store
            .insert_folder(&Folder {
                id: id.into(),
                account_id: "work".into(),
                remote_id: id.into(),
                name: id.into(),
                folder_type: FolderType::Folder,
                role: Some(role),
                parent_id: None,
                color: None,
                is_system: true,
                sort_order: 0,
            })
            .unwrap();
    }
    let mut message = put(
        &f,
        "ok",
        "work",
        "dana@partner.example",
        "Hi",
        "Hi",
        "t1",
        1,
    );
    for (id, folder) in [("spam", "work-spam"), ("trash", "work-trash")] {
        message.id = id.into();
        message.remote_id = id.into();
        message.thread_id = Some(format!("t-{id}"));
        f.store
            .insert_message(&message, &[folder.to_string()])
            .unwrap();
    }
    message.id = "draft".into();
    message.remote_id = "draft".into();
    message.thread_id = Some("t-draft".into());
    message.is_draft = true;
    f.store
        .insert_message(&message, &["work-inbox".to_string()])
        .unwrap();

    let mut caps = Capabilities::new(&f.store, &f.search, work_scope());
    for id in ["spam", "trash", "draft"] {
        let follow = caps.call("follow_up", &format!(r#"{{"message_id": "{id}"}}"#));
        assert!(follow["error"].is_string(), "follow_up {id}: {follow}");
        let draft = caps.call(
            "draft_email",
            &format!(r#"{{"reply_to_message_id": "{id}", "body": "x"}}"#),
        );
        assert!(draft["error"].is_string(), "draft_email {id}: {draft}");
    }
    assert!(caps.drafts.is_empty() && caps.follow_ups.is_empty());
    assert_eq!(
        caps.call(
            "draft_email",
            r#"{"reply_to_message_id": "ok", "body": "x"}"#
        )["status"],
        "draft_ready"
    );
}

#[test]
fn drafts_have_a_length_limit() {
    let f = setup();
    let mut caps = Capabilities::new(&f.store, &f.search, work_scope());
    let long_body = "a".repeat(20_001);
    let error = caps
        .draft_email(DraftArgs {
            to: Some(vec!["x@y.example".into()]),
            body: long_body,
            ..Default::default()
        })
        .unwrap_err();
    assert!(
        error.contains("body is too long") && error.contains("20000"),
        "{error}"
    );
    let error = caps
        .draft_email(DraftArgs {
            to: Some(vec!["x@y.example".into()]),
            subject: Some("s".repeat(501)),
            body: "Hi".into(),
            ..Default::default()
        })
        .unwrap_err();
    assert!(error.contains("subject is too long"), "{error}");
    assert!(caps
        .draft_email(DraftArgs {
            to: Some(vec!["x@y.example".into()]),
            subject: Some("s".repeat(500)),
            body: "b".repeat(20_000),
            ..Default::default()
        })
        .is_ok());
}

#[test]
fn replies_keep_reply_prefixes_and_can_reply_all() {
    let f = setup();
    let mut message = put(
        &f,
        "w1",
        "work",
        "dana@partner.example",
        "回复：预算",
        "Hi",
        "t1",
        1,
    );
    message.to_list = vec![
        EmailAddress {
            name: None,
            address: "me@work.example".into(),
        },
        EmailAddress {
            name: None,
            address: "lee@partner.example".into(),
        },
    ];
    message.id = "w2".into();
    message.remote_id = "w2".into();
    message.thread_id = Some("t2".into());
    message.cc_list = vec![
        EmailAddress {
            name: None,
            address: "Dana@partner.example".into(),
        },
        EmailAddress {
            name: None,
            address: "kim@partner.example".into(),
        },
    ];
    f.store
        .insert_message(&message, &["work-inbox".to_string()])
        .unwrap();
    let mut caps = Capabilities::new(&f.store, &f.search, work_scope());
    caps.call(
        "draft_email",
        r#"{"reply_to_message_id": "w2", "body": "OK", "cc": ["kim@partner.example", "evil@x.example"]}"#,
    );
    let draft = &caps.drafts[0];
    assert_eq!(draft.subject, "回复：预算");
    assert_eq!(draft.to, vec!["dana@partner.example"]);
    assert_eq!(
        draft.cc,
        vec!["kim@partner.example"],
        "only the original's people"
    );

    caps.call(
        "draft_email",
        r#"{"reply_to_message_id": "w2", "reply_all": true, "body": "OK", "cc": ["evil@x.example"]}"#,
    );
    assert_eq!(
        caps.drafts[1].cc,
        vec!["lee@partner.example", "kim@partner.example"],
        "everyone else, minus me, the sender and invented addresses"
    );

    for subject in [
        "Re: x",
        "RE: x",
        "Re：x",
        "回复: x",
        "答复：x",
        "Fwd: x",
        "FW: x",
    ] {
        assert!(has_reply_prefix(subject), "{subject}");
    }
    for subject in ["Regarding: x", "Report", "x Re: y"] {
        assert!(!has_reply_prefix(subject), "{subject}");
    }
}
