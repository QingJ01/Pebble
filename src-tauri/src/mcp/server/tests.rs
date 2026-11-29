use std::collections::BTreeMap;

use super::*;

fn pending(id: &str, client: &str) -> (Pending, oneshot::Receiver<BridgeResponse>) {
    let (tx, rx) = oneshot::channel();
    (
        Pending {
            info: PendingPair {
                id: id.into(),
                client: client.into(),
                created_at: 1,
                program: None,
                launcher: None,
            },
            reply: tx,
        },
        rx,
    )
}

#[test]
fn pairing_requests_have_a_cooldown_and_a_global_limit() {
    let mut shared = Shared::default();
    let now = Instant::now();
    assert!(admit_pair(&mut shared, "Cursor", now).is_ok());

    // Declined (or ignored) a moment ago: turned away for a while.
    shared.cooldown.insert("Cursor".into(), now + PAIR_COOLDOWN);
    let refused = admit_pair(&mut shared, "Cursor", now).unwrap_err();
    assert_eq!(refused.code, Some(ErrorCode::RateLimited));
    assert!(refused.error.unwrap().contains("5 min"));
    assert!(
        admit_pair(
            &mut shared,
            "Cursor",
            now + PAIR_COOLDOWN + Duration::from_secs(1)
        )
        .is_ok(),
        "the cooldown ends"
    );

    // One open request per client.
    let (p, _rx) = pending("p1", "Zed");
    shared.pending.insert("p1".into(), p);
    assert_eq!(
        admit_pair(&mut shared, "Zed", now).unwrap_err().code,
        Some(ErrorCode::Pending)
    );

    // A few requests a minute from everyone together.
    let mut fresh = Shared::default();
    for i in 0..PAIRS_PER_MINUTE {
        assert!(admit_pair(&mut fresh, &format!("app {i}"), now).is_ok());
    }
    assert_eq!(
        admit_pair(&mut fresh, "one more", now).unwrap_err().code,
        Some(ErrorCode::RateLimited)
    );
    assert!(admit_pair(&mut fresh, "one more", now + Duration::from_secs(61)).is_ok());
}

#[test]
fn a_declined_client_cools_down() {
    let store = Store::open_in_memory().unwrap();
    let (p, rx) = pending("deny-1", "Declined App");
    shared().lock().unwrap().pending.insert("deny-1".into(), p);
    respond_to_pairing(&store, "deny-1", false, &BTreeMap::new()).unwrap();
    assert_eq!(rx.blocking_recv().unwrap().code, Some(ErrorCode::Denied));
    let until = shared()
        .lock()
        .unwrap()
        .cooldown
        .get("Declined App")
        .copied();
    assert!(until.is_some_and(|until| until > Instant::now() + Duration::from_secs(60)));
}

#[test]
fn an_approved_pairing_nobody_confirms_is_revoked() {
    let store = Store::open_in_memory().unwrap();
    let grants: BTreeMap<String, String> = [("work".to_string(), "summary".to_string())].into();

    // Confirmed by the bridge: kept.
    let (p, rx) = pending("ok-1", "Kept App");
    shared().lock().unwrap().pending.insert("ok-1".into(), p);
    respond_to_pairing(&store, "ok-1", true, &grants).unwrap();
    let kept_token = rx.blocking_recv().unwrap().token.unwrap();
    assert!(handle_confirm(&store, &kept_token).ok);

    // Never confirmed (the bridge couldn't store it): revoked later.
    let (p, rx) = pending("lost-1", "Lost App");
    shared().lock().unwrap().pending.insert("lost-1".into(), p);
    respond_to_pairing(&store, "lost-1", true, &grants).unwrap();
    let lost_token = rx.blocking_recv().unwrap().token.unwrap();

    sweep_unconfirmed(&store, Instant::now());
    assert!(
        store
            .mcp_client_by_token_hash(&token_hash(&lost_token))
            .unwrap()
            .is_some(),
        "not yet"
    );
    sweep_unconfirmed(
        &store,
        Instant::now() + CONFIRM_DEADLINE + Duration::from_secs(1),
    );
    assert!(
        store
            .mcp_client_by_token_hash(&token_hash(&lost_token))
            .unwrap()
            .is_none(),
        "revoked"
    );
    assert!(
        store
            .mcp_client_by_token_hash(&token_hash(&kept_token))
            .unwrap()
            .is_some(),
        "the confirmed one stays"
    );
    assert_eq!(
        handle_confirm(&store, &lost_token).code,
        Some(ErrorCode::Unauthorized)
    );
}

#[tokio::test]
async fn a_start_waits_for_the_old_listener_but_not_forever() {
    let (tx, rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(tx);
    });
    let started = Instant::now();
    wait_for(Some(rx), Duration::from_secs(5)).await;
    assert!(started.elapsed() < Duration::from_secs(2));

    let (_stuck, rx) = oneshot::channel::<()>();
    let started = Instant::now();
    wait_for(Some(rx), Duration::from_millis(100)).await;
    assert!(started.elapsed() >= Duration::from_millis(100));
    wait_for(None, Duration::from_secs(5)).await;
}

/// An old listener never removes the socket a newer one bound at the
/// same path.
#[cfg(unix)]
#[tokio::test]
async fn an_old_listener_leaves_a_newer_socket_alone() {
    let dir = std::env::temp_dir().join(format!("pebble-mcp-sock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    pebble_mcp::local::prepare_socket_dir(&dir).unwrap();
    let path = dir.join("s.sock");
    let old = tokio::net::UnixListener::bind(&path).unwrap();
    let old_id = socket_id(&path);
    std::fs::remove_file(&path).unwrap();
    let _new = tokio::net::UnixListener::bind(&path).unwrap();
    let new_id = socket_id(&path);
    drop(old);
    assert!(!remove_socket_if_ours(&path, old_id));
    assert!(path.exists(), "the newer socket stays");
    assert!(remove_socket_if_ours(&path, new_id));
    assert!(!path.exists());
    assert!(!remove_socket_if_ours(&path, None));
    let _ = std::fs::remove_dir_all(&dir);
}
