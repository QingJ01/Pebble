use std::collections::HashMap;
use std::sync::Mutex;

use super::*;
use crate::protocol::{BridgeResponse, ErrorCode};
use crate::transport::{exchange, ConnectFuture};

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Approve,
    Deny,
    Offline,
    Revoked,
}

/// A stand-in for the Pebble app.
struct FakeApp {
    mode: Mutex<Mode>,
    seen: Mutex<Vec<BridgeRequest>>,
}

impl Connector for FakeApp {
    fn send<'a>(&'a self, request: &'a BridgeRequest, _wait: Duration) -> ConnectFuture<'a> {
        Box::pin(async move {
            self.seen.lock().unwrap().push(request.clone());
            let mode = *self.mode.lock().unwrap();
            match (mode, request) {
                (Mode::Offline, _) => Err("refused".into()),
                (Mode::Deny, BridgeRequest::Pair { .. }) => {
                    Ok(BridgeResponse::error(ErrorCode::Denied, "no"))
                }
                (_, BridgeRequest::Pair { client }) => {
                    Ok(BridgeResponse::token(format!("tok-{client}")))
                }
                (_, BridgeRequest::Confirm { .. }) => Ok(BridgeResponse::ok(json!({}))),
                (Mode::Revoked, BridgeRequest::Call { .. }) => {
                    Ok(BridgeResponse::error(ErrorCode::Unauthorized, "revoked"))
                }
                (_, BridgeRequest::Call { token, tool, .. }) => Ok(BridgeResponse::ok(
                    json!({"tool": tool, "token_seen": token}),
                )),
            }
        })
    }
}

#[derive(Default)]
struct MemoryTokens(Mutex<HashMap<String, String>>);

impl TokenStore for MemoryTokens {
    fn get(&self, client: &str) -> Option<String> {
        self.0.lock().unwrap().get(client).cloned()
    }
    fn set(&self, client: &str, token: &str) {
        self.0.lock().unwrap().insert(client.into(), token.into());
    }
    fn delete(&self, client: &str) {
        self.0.lock().unwrap().remove(client);
    }
}

fn bridge(mode: Mode) -> Arc<Bridge<FakeApp, MemoryTokens>> {
    Bridge::new(
        FakeApp {
            mode: Mutex::new(mode),
            seen: Mutex::new(Vec::new()),
        },
        MemoryTokens::default(),
    )
}

fn init(version: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": version, "clientInfo": {"name": "Claude Desktop"}, "capabilities": {}}})
}

fn call(tool: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": tool, "arguments": {"query": "x"}}})
}

fn text(answer: &Value) -> &str {
    answer["result"]["content"][0]["text"].as_str().unwrap()
}

#[tokio::test]
async fn pairs_on_initialize_then_forwards_calls_with_the_token() {
    let b = bridge(Mode::Approve);
    let answer = handle(&b, init("2025-03-26")).await.unwrap();
    assert_eq!(answer["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(answer["result"]["serverInfo"]["name"], "pebble");

    let tools = handle(
        &b,
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    )
    .await
    .unwrap();
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 9);
    assert!(names.contains(&"mail_list_accounts") && names.contains(&"mail_proposal_status"));
    assert!(
        !names
            .iter()
            .any(|n| n.contains("send") || n.contains("delete")),
        "no tool sends or deletes"
    );

    let result = handle(&b, call("mail_search")).await.unwrap();
    assert_eq!(result["result"]["isError"], false);
    assert_eq!(
        result["result"]["structuredContent"]["tool"], "mail_search",
        "structured content too"
    );
    assert!(
        text(&result).contains("tok-Claude Desktop"),
        "{}",
        text(&result)
    );
    let pairs = b
        .connector
        .seen
        .lock()
        .unwrap()
        .iter()
        .filter(|r| matches!(r, BridgeRequest::Pair { .. }))
        .count();
    assert_eq!(pairs, 1, "one pairing only");
}

#[tokio::test]
async fn unknown_versions_methods_and_notifications() {
    let b = bridge(Mode::Approve);
    assert_eq!(
        handle(&b, init("1999-01-01")).await.unwrap()["result"]["protocolVersion"],
        "2025-06-18"
    );
    assert!(handle(
        &b,
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
    )
    .await
    .is_none());
    assert_eq!(
        handle(
            &b,
            json!({"jsonrpc": "2.0", "id": 3, "method": "sampling/x"})
        )
        .await
        .unwrap()["error"]["code"],
        -32601
    );
    assert_eq!(
        handle(&b, json!({"jsonrpc": "2.0", "id": 4, "method": "ping"}))
            .await
            .unwrap()["result"],
        json!({})
    );
}

#[tokio::test]
async fn explains_offline_denied_and_revoked() {
    let offline = bridge(Mode::Offline);
    handle(&offline, init("2025-06-18")).await;
    let r = handle(&offline, call("mail_search")).await.unwrap();
    assert_eq!(r["result"]["isError"], true);
    assert!(text(&r).contains("Open Pebble"));

    let denied = bridge(Mode::Deny);
    handle(&denied, init("2025-06-18")).await;
    let r = handle(&denied, call("mail_search")).await.unwrap();
    assert!(text(&r).contains("declined"));

    let revoked = bridge(Mode::Revoked);
    revoked.tokens.set("Claude Desktop", "old");
    handle(&revoked, init("2025-06-18")).await;
    let r = handle(&revoked, call("mail_search")).await.unwrap();
    assert!(text(&r).contains("revoked"));
    tokio::task::yield_now().await;
    assert_ne!(
        revoked.tokens.get("Claude Desktop").as_deref(),
        Some("old"),
        "the stale token is dropped"
    );
}

#[tokio::test]
async fn serves_lines_over_stdio() {
    let b = bridge(Mode::Approve);
    let input = format!(
        "{}\n{}\n",
        init("2025-06-18"),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
    );
    let (client, server) = tokio::io::duplex(64 * 1024);
    run_stdio(b, input.as_bytes(), server).await.unwrap();
    let mut lines = BufReader::new(client).lines();
    let mut ids = Vec::new();
    while let Some(line) = lines.next_line().await.unwrap() {
        ids.push(
            serde_json::from_str::<Value>(&line).unwrap()["id"]
                .as_i64()
                .unwrap(),
        );
    }
    ids.sort();
    assert_eq!(ids, vec![1, 2]);
}

#[tokio::test]
async fn exchange_reads_one_answer_line() {
    let (mut app, bridge_side) = tokio::io::duplex(4096);
    let server = tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(&mut app);
        let mut line = String::new();
        BufReader::new(read).read_line(&mut line).await.unwrap();
        assert!(line.contains("\"op\":\"pair\""));
        write
            .write_all(b"{\"ok\":true,\"token\":\"t1\"}\n")
            .await
            .unwrap();
    });
    let answer = exchange(
        bridge_side,
        &BridgeRequest::Pair { client: "x".into() },
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    assert_eq!(answer.token.as_deref(), Some("t1"));
    server.await.unwrap();
}

/// The real socket transport, against a small stand-in for Pebble.
#[cfg(unix)]
#[tokio::test]
async fn pairs_and_calls_over_a_real_socket() {
    use crate::transport::SocketConnector;
    let dir = std::env::temp_dir().join(format!("pebble-mcp-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.sock");
    let _ = std::fs::remove_file(&path);
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let (read, mut write) = tokio::io::split(stream);
                let mut line = String::new();
                BufReader::new(read).read_line(&mut line).await.unwrap();
                let answer = match serde_json::from_str::<BridgeRequest>(line.trim()).unwrap() {
                    BridgeRequest::Pair { .. } => BridgeResponse::token("sock-token".into()),
                    BridgeRequest::Call { token, .. } if token == "sock-token" => {
                        BridgeResponse::ok(json!({"results": [1, 2]}))
                    }
                    BridgeRequest::Call { .. } => {
                        BridgeResponse::error(ErrorCode::Unauthorized, "no")
                    }
                    BridgeRequest::Confirm { .. } => BridgeResponse::ok(json!({})),
                };
                let mut text = serde_json::to_string(&answer).unwrap();
                text.push('\n');
                write.write_all(text.as_bytes()).await.unwrap();
            });
        }
    });
    let b = Bridge::new(
        SocketConnector::new(path.to_string_lossy().into_owned()),
        MemoryTokens::default(),
    );
    handle(&b, init("2025-06-18")).await;
    let r = handle(&b, call("mail_search")).await.unwrap();
    assert_eq!(r["result"]["isError"], false, "{}", text(&r));
    assert!(text(&r).contains("results"));

    let gone = Bridge::new(
        SocketConnector::new(dir.join("none.sock").to_string_lossy().into_owned()),
        MemoryTokens::default(),
    );
    let r = handle(&gone, call("mail_search")).await.unwrap();
    assert!(text(&r).contains("Open Pebble"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A call the client cancels gets no answer; others still do.
#[tokio::test]
async fn cancelled_calls_get_no_answer() {
    struct Slow;
    impl Connector for Slow {
        fn send<'a>(&'a self, request: &'a BridgeRequest, _wait: Duration) -> ConnectFuture<'a> {
            Box::pin(async move {
                if let BridgeRequest::Call { .. } = request {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                Ok(BridgeResponse::token("t".into()))
            })
        }
    }
    let tokens = MemoryTokens::default();
    tokens.set("MCP client", "t");
    let b = Bridge::new(Slow, tokens);
    let input = format!(
        "{}\n{}\n{}\n",
        call("mail_search"),
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 7}}),
        json!({"jsonrpc": "2.0", "id": 8, "method": "ping"})
    );
    let (client, server) = tokio::io::duplex(64 * 1024);
    run_stdio(b, input.as_bytes(), server).await.unwrap();
    let mut lines = BufReader::new(client).lines();
    let mut ids = Vec::new();
    while let Some(line) = lines.next_line().await.unwrap() {
        ids.push(serde_json::from_str::<Value>(&line).unwrap()["id"].clone());
    }
    assert_eq!(ids, vec![json!(8)], "only the ping is answered");
}

#[tokio::test]
async fn a_stored_pairing_is_confirmed_and_a_failed_store_is_not() {
    let b = bridge(Mode::Approve);
    handle(&b, init("2025-06-18")).await;
    handle(&b, call("mail_search")).await.unwrap();
    let confirms: Vec<String> = b
        .connector
        .seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|r| match r {
            BridgeRequest::Confirm { token } => Some(token.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(confirms, vec!["tok-Claude Desktop".to_string()]);

    /// Storage that loses everything (no keychain, no home folder).
    struct Forgetful;
    impl TokenStore for Forgetful {
        fn get(&self, _: &str) -> Option<String> {
            None
        }
        fn set(&self, _: &str, _: &str) {}
        fn delete(&self, _: &str) {}
    }
    let lost = Bridge::new(
        FakeApp {
            mode: Mutex::new(Mode::Approve),
            seen: Mutex::new(Vec::new()),
        },
        Forgetful,
    );
    handle(&lost, init("2025-06-18")).await;
    let r = handle(&lost, call("mail_search")).await.unwrap();
    assert!(text(&r).contains("couldn't be stored"), "{}", text(&r));
    assert!(
        !lost
            .connector
            .seen
            .lock()
            .unwrap()
            .iter()
            .any(|r| matches!(r, BridgeRequest::Confirm { .. })),
        "nothing confirmed, so Pebble revokes the pairing"
    );
}

#[tokio::test]
async fn batches_and_unknown_tools_get_protocol_errors() {
    let b = bridge(Mode::Approve);
    let r = handle(&b, call("mail_send")).await.unwrap();
    assert_eq!(r["error"]["code"], -32602);
    assert_eq!(r["id"], 7);
    assert!(
        !b.connector
            .seen
            .lock()
            .unwrap()
            .iter()
            .any(|r| matches!(r, BridgeRequest::Call { .. })),
        "never forwarded"
    );

    let input = format!(
        "[{}]\n{}\n",
        json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "ping"})
    );
    let (client, server) = tokio::io::duplex(64 * 1024);
    run_stdio(b, input.as_bytes(), server).await.unwrap();
    let mut lines = BufReader::new(client).lines();
    let mut answers = Vec::new();
    while let Some(line) = lines.next_line().await.unwrap() {
        answers.push(serde_json::from_str::<Value>(&line).unwrap());
    }
    answers.sort_by_key(|a| a["id"].as_i64().unwrap_or(0));
    assert_eq!(answers.len(), 2, "{answers:?}");
    assert_eq!(answers[0]["id"], Value::Null);
    assert_eq!(answers[0]["error"]["code"], -32600);
    assert_eq!(answers[1]["id"], 2);
}

/// Late cancellations are ignored, and a finished call leaves nothing
/// behind that could swallow a later request with the same id.
#[tokio::test]
async fn cancellation_only_touches_requests_in_flight() {
    struct SlowWhenAsked;
    impl Connector for SlowWhenAsked {
        fn send<'a>(&'a self, request: &'a BridgeRequest, _wait: Duration) -> ConnectFuture<'a> {
            Box::pin(async move {
                if let BridgeRequest::Call { args, .. } = request {
                    if args["query"] == "slow" {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                    }
                }
                Ok(BridgeResponse::ok(json!({"done": true})))
            })
        }
    }
    let tokens = MemoryTokens::default();
    tokens.set("MCP client", "t");
    let b = Bridge::new(SlowWhenAsked, tokens);
    let (mut to_bridge, input) = tokio::io::duplex(64 * 1024);
    let (output, from_bridge) = tokio::io::duplex(64 * 1024);
    let served = tokio::spawn(run_stdio(b, input, output));
    let mut answers = BufReader::new(from_bridge).lines();
    let request = |id: i64, query: &str| {
        format!(
            "{}\n",
            json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": {"name": "mail_search", "arguments": {"query": query}}})
        )
    };
    let cancel = |id: i64| {
        format!(
            "{}\n",
            json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": id}})
        )
    };

    to_bridge
        .write_all(request(7, "fast").as_bytes())
        .await
        .unwrap();
    assert_eq!(next_answer(&mut answers).await["id"], 7);
    // Too late: already answered.
    to_bridge.write_all(cancel(7).as_bytes()).await.unwrap();
    to_bridge
        .write_all(request(7, "fast").as_bytes())
        .await
        .unwrap();
    assert_eq!(
        next_answer(&mut answers).await["id"],
        7,
        "the id can be used again"
    );

    // In flight: cancelled, so only the ping after it is answered.
    to_bridge
        .write_all(request(7, "slow").as_bytes())
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    to_bridge.write_all(cancel(7).as_bytes()).await.unwrap();
    to_bridge
        .write_all(format!("{}\n", json!({"jsonrpc": "2.0", "id": 8, "method": "ping"})).as_bytes())
        .await
        .unwrap();
    assert_eq!(next_answer(&mut answers).await["id"], 8);
    tokio::time::sleep(Duration::from_millis(400)).await;
    drop(to_bridge);
    served.await.unwrap().unwrap();
    assert!(
        answers.next_line().await.unwrap().is_none(),
        "the cancelled call never answers"
    );
}

async fn next_answer(answers: &mut tokio::io::Lines<BufReader<tokio::io::DuplexStream>>) -> Value {
    let line = tokio::time::timeout(Duration::from_secs(2), answers.next_line())
        .await
        .expect("an answer")
        .unwrap()
        .unwrap();
    serde_json::from_str::<Value>(&line).unwrap()
}
