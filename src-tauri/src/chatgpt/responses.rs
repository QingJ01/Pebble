//! The Responses API on the user's ChatGPT plan (#155).
//!
//! Every request is `POST /v1/responses` with `store: false` and
//! `stream: true`, the whole conversation in `input` (no stored
//! conversations), system text in `instructions`, and none of the fields
//! the plan route refuses (`temperature`, `max_output_tokens`, `top_p`,
//! `previous_response_id`, …). A reply counts only once `response.completed`
//! arrives; `response.failed`, `response.incomplete` and `error` events, and
//! a stream that just ends, are errors.
//!
//! The assistant's tools are sent as function tools grouped in one
//! namespace, as the plan route asks; if the route refuses that, plain
//! function tools are tried once and used from then on.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tauri::Manager;

use super::{auth, ChatGptError};
use crate::agent::llm::{ChatMessage, FunctionCall, Llm, LlmError, LlmFuture, ToolCall};
use crate::state::AppState;
use pebble_translate::types::TranslateResult;

const NAMESPACE: &str = "pebble_mail";
const NAMESPACE_DESCRIPTION: &str =
    "Pebble's tools for the user's mail: search and read messages, draft replies.";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// Waits before retrying a request the plan said was briefly unavailable.
const RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(3)];

/// Set once the plan route refused namespaced tools (for this process).
static PLAIN_TOOLS: AtomicBool = AtomicBool::new(false);

pub fn responses_url() -> String {
    format!("{}/responses", auth::API_BASE)
}

/// Chat Completions function tools (`{type, function: {…}}`) as Responses
/// function tools, grouped in Pebble's namespace unless `namespaced` is off.
/// `strict` is off: the Responses API turns it on by default, and Pebble's
/// schemas have optional fields.
pub(crate) fn responses_tools(tools: &Value, namespaced: bool) -> Value {
    let functions: Vec<Value> = tools
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| {
                    let function = tool.get("function")?;
                    Some(json!({
                        "type": "function",
                        "name": function.get("name")?,
                        "description": function.get("description").cloned().unwrap_or(Value::Null),
                        "parameters": function.get("parameters").cloned().unwrap_or_else(|| json!({"type":"object","properties":{}})),
                        "strict": false,
                    }))
                })
                .collect()
        })
        .unwrap_or_default();
    if namespaced {
        json!([{
            "type": "namespace",
            "name": NAMESPACE,
            "description": NAMESPACE_DESCRIPTION,
            "tools": functions,
        }])
    } else {
        Value::Array(functions)
    }
}

/// The request for a conversation in the assistant's message format.
pub(crate) fn request_body(
    model: &str,
    messages: &[ChatMessage],
    tools: Option<&Value>,
    namespaced: bool,
) -> Value {
    let mut instructions = Vec::new();
    let mut input = Vec::new();
    for message in messages {
        let text = message.content.as_deref().unwrap_or_default();
        match message.role.as_str() {
            "system" | "developer" => instructions.push(text.to_string()),
            "user" => input.push(json!({"role": "user", "content": text})),
            "assistant" => {
                if !text.is_empty() {
                    input.push(json!({"role": "assistant", "content": text}));
                }
                for call in message.tool_calls.iter().flatten() {
                    let mut item = json!({
                        "type": "function_call",
                        "call_id": call.id,
                        "name": call.function.name,
                        "arguments": call.function.arguments,
                    });
                    if namespaced {
                        item["namespace"] = NAMESPACE.into();
                    }
                    input.push(item);
                }
            }
            "tool" => input.push(json!({
                "type": "function_call_output",
                "call_id": message.tool_call_id.as_deref().unwrap_or_default(),
                "output": text,
            })),
            _ => {}
        }
    }
    let mut body = json!({
        "model": model,
        "input": input,
        "store": false,
        "stream": true,
    });
    if !instructions.is_empty() {
        body["instructions"] = instructions.join("\n\n").into();
    }
    if let Some(tools) = tools {
        body["tools"] = responses_tools(tools, namespaced);
    }
    body
}

/// The answer text of a reply's output items.
pub(crate) fn output_text(output: &[Value]) -> String {
    output
        .iter()
        .filter(|item| item.get("type").and_then(|t| t.as_str()) == Some("message"))
        .filter_map(|item| item.get("content").and_then(|c| c.as_array()))
        .flatten()
        .filter_map(|part| match part.get("type").and_then(|t| t.as_str()) {
            Some("output_text") => part.get("text").and_then(|t| t.as_str()),
            Some("refusal") => part.get("refusal").and_then(|t| t.as_str()),
            _ => None,
        })
        .collect()
}

/// A reply's output items as one assistant message (text and tool calls).
pub(crate) fn message_from_output(output: &[Value]) -> ChatMessage {
    let calls: Vec<ToolCall> = output
        .iter()
        .filter(|item| item.get("type").and_then(|t| t.as_str()) == Some("function_call"))
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?;
            let name = name
                .strip_prefix(&format!("{NAMESPACE}."))
                .or_else(|| name.strip_prefix(&format!("{NAMESPACE}__")))
                .unwrap_or(name);
            let arguments = match item.get("arguments") {
                Some(Value::String(text)) => text.clone(),
                Some(Value::Null) | None => "{}".to_string(),
                Some(other) => other.to_string(),
            };
            Some(ToolCall {
                id: item
                    .get("call_id")
                    .or_else(|| item.get("id"))
                    .and_then(|id| id.as_str())
                    .unwrap_or_default()
                    .to_string(),
                kind: "function".into(),
                function: FunctionCall {
                    name: name.to_string(),
                    arguments,
                },
            })
        })
        .collect();
    let mut message = ChatMessage::assistant(output_text(output));
    if !calls.is_empty() {
        message.tool_calls = Some(calls);
    }
    message
}

/// The error a structured `subscription_sharing_*` code stands for.
fn error_for_code(code: &str, param: &str, message: &str, status: Option<u16>) -> ChatGptError {
    match code {
        "subscription_sharing_user_not_eligible" => ChatGptError::NotEligible,
        "subscription_sharing_usage_limit_exceeded" => ChatGptError::UsageLimit,
        "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable" => {
            ChatGptError::Unavailable
        }
        "subscription_sharing_unsupported_capability" => {
            ChatGptError::Unsupported(param.to_string())
        }
        "chatpass_v2_scope_not_authorized" => ChatGptError::PlanNotAllowed,
        "subscription_sharing_invalid_user" | "chatpass_v2_invalid_authorization_context" => {
            ChatGptError::SignInAgain
        }
        "subscription_sharing_route_not_supported" => ChatGptError::Api {
            status,
            message: "Pebble used a request the ChatGPT plan doesn't accept. Please report this."
                .into(),
        },
        _ => ChatGptError::Api {
            status,
            message: if message.is_empty() {
                code.to_string()
            } else {
                message.chars().take(300).collect()
            },
        },
    }
}

/// An error object (`{code, message, param}`) from a stream event.
fn error_from_object(error: &Value) -> ChatGptError {
    let text = |name: &str| error.get(name).and_then(|v| v.as_str()).unwrap_or_default();
    error_for_code(text("code"), text("param"), text("message"), None)
}

/// An HTTP error reply: a Responses error object, or the plain `{"detail"}`
/// the plan's admission check sends before a stream opens.
pub(crate) fn api_error(status: u16, body: &str) -> ChatGptError {
    let json: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if let Some(error) = json.get("error").filter(|e| e.is_object()) {
        let text = |name: &str| error.get(name).and_then(|v| v.as_str()).unwrap_or_default();
        if !text("code").is_empty() {
            return error_for_code(text("code"), text("param"), text("message"), Some(status));
        }
    }
    let message = json
        .get("detail")
        .and_then(|d| d.as_str())
        .or_else(|| json.pointer("/error/message").and_then(|m| m.as_str()))
        .map(str::to_string)
        .unwrap_or_else(|| body.chars().take(300).collect());
    match status {
        401 => ChatGptError::SignInAgain,
        503 => ChatGptError::Unavailable,
        _ => ChatGptError::Api {
            status: Some(status),
            message: message.chars().take(300).collect(),
        },
    }
}

/// What one server-sent event means for the reply.
enum Step {
    Continue,
    Done(Vec<Value>),
    Failed(ChatGptError),
}

fn handle_event(event: &Value, items: &mut Vec<Value>) -> Step {
    match event
        .get("type")
        .and_then(|t| t.as_str())
        .unwrap_or_default()
    {
        "response.output_item.done" => {
            if let Some(item) = event.get("item") {
                items.push(item.clone());
            }
            Step::Continue
        }
        "response.completed" => {
            let output = event
                .pointer("/response/output")
                .and_then(|o| o.as_array())
                .filter(|o| !o.is_empty())
                .cloned()
                .unwrap_or_else(|| std::mem::take(items));
            Step::Done(output)
        }
        "response.failed" => Step::Failed(
            event
                .pointer("/response/error")
                .map(error_from_object)
                .unwrap_or(ChatGptError::Api {
                    status: None,
                    message: "The answer failed".into(),
                }),
        ),
        "response.incomplete" => {
            let reason = event
                .pointer("/response/incomplete_details/reason")
                .and_then(|r| r.as_str())
                .unwrap_or("unknown reason");
            Step::Failed(ChatGptError::Api {
                status: None,
                message: format!("The answer was cut off ({reason})"),
            })
        }
        "error" => Step::Failed(match event.get("error").filter(|e| e.is_object()) {
            Some(error) => error_from_object(error),
            None => error_from_object(event),
        }),
        _ => Step::Continue,
    }
}

/// Feed raw stream bytes; returns the reply once an event settles it.
#[derive(Default)]
pub(crate) struct EventStream {
    buffer: Vec<u8>,
    items: Vec<Value>,
}

impl EventStream {
    pub(crate) fn push(&mut self, chunk: &[u8]) -> Option<Result<Vec<Value>, ChatGptError>> {
        self.buffer
            .extend(chunk.iter().copied().filter(|b| *b != b'\r'));
        while let Some(end) = self.buffer.windows(2).position(|w| w == b"\n\n") {
            let block: Vec<u8> = self.buffer.drain(..end + 2).collect();
            let block = String::from_utf8_lossy(&block);
            let data: String = block
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(|data| data.strip_prefix(' ').unwrap_or(data))
                .collect::<Vec<_>>()
                .join("\n");
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            let Ok(event) = serde_json::from_str::<Value>(&data) else {
                continue;
            };
            match handle_event(&event, &mut self.items) {
                Step::Continue => {}
                Step::Done(output) => return Some(Ok(output)),
                Step::Failed(error) => return Some(Err(error)),
            }
        }
        None
    }
}

/// Send a request and read its stream to the end. A plan that is briefly
/// unavailable is retried (twice, with a pause); nothing else is.
pub(crate) async fn send(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    body: &Value,
) -> Result<Vec<Value>, ChatGptError> {
    let mut attempt = 0;
    loop {
        let response = client
            .post(url)
            .timeout(REQUEST_TIMEOUT)
            .bearer_auth(token)
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .json(body)
            .send()
            .await
            .map_err(|e| {
                ChatGptError::Network(if e.is_timeout() {
                    "ChatGPT didn't answer in time".into()
                } else {
                    e.without_url().to_string()
                })
            })?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            let error = api_error(status.as_u16(), &text);
            if error == ChatGptError::Unavailable && attempt < RETRY_DELAYS.len() {
                tokio::time::sleep(RETRY_DELAYS[attempt]).await;
                attempt += 1;
                continue;
            }
            return Err(error);
        }
        return read_stream(response).await;
    }
}

async fn read_stream(mut response: reqwest::Response) -> Result<Vec<Value>, ChatGptError> {
    let mut events = EventStream::default();
    loop {
        let chunk = response.chunk().await.map_err(|e| {
            ChatGptError::Network(if e.is_timeout() {
                "ChatGPT didn't finish the answer in time".into()
            } else {
                format!("The answer stopped: {}", e.without_url())
            })
        })?;
        let Some(chunk) = chunk else {
            return Err(ChatGptError::Network(
                "The connection closed before the answer finished".into(),
            ));
        };
        if let Some(result) = events.push(&chunk) {
            return result;
        }
    }
}

/// Where a request gets its access token.
pub trait TokenSource: Send + Sync {
    fn token(&self) -> Pin<Box<dyn Future<Output = Result<String, ChatGptError>> + Send + '_>>;
}

/// The signed-in account's token, refreshed as needed.
pub struct AppTokens(pub tauri::AppHandle);

impl TokenSource for AppTokens {
    fn token(&self) -> Pin<Box<dyn Future<Output = Result<String, ChatGptError>> + Send + '_>> {
        Box::pin(async move {
            let state = self
                .0
                .try_state::<AppState>()
                .ok_or(ChatGptError::NotSignedIn)?;
            auth::access_token(&state).await
        })
    }
}

/// The assistant's model on the ChatGPT plan.
pub struct ChatGptLlm {
    pub client: reqwest::Client,
    pub url: String,
    pub model: String,
    pub tokens: Arc<dyn TokenSource>,
}

impl ChatGptLlm {
    pub fn for_app(
        app: &tauri::AppHandle,
        state: &AppState,
        model: String,
    ) -> Result<Self, ChatGptError> {
        Ok(Self {
            client: auth::http_client(state)?,
            url: responses_url(),
            model,
            tokens: Arc::new(AppTokens(app.clone())),
        })
    }
}

fn llm_error(error: ChatGptError) -> LlmError {
    let status = match &error {
        ChatGptError::Unsupported(_) => Some(400),
        ChatGptError::Api { status, .. } => *status,
        ChatGptError::UsageLimit => Some(429),
        ChatGptError::SignInAgain | ChatGptError::NotSignedIn => Some(401),
        ChatGptError::NotEligible | ChatGptError::PlanNotAllowed => Some(403),
        ChatGptError::Unavailable => Some(503),
        _ => None,
    };
    LlmError {
        status,
        message: error.to_string(),
    }
}

/// The plan route refused something about the tools.
fn refused_tools(error: &ChatGptError) -> bool {
    matches!(error, ChatGptError::Unsupported(param)
        if param.is_empty() || param.starts_with("tools") || param.contains("namespace") || param.starts_with("input"))
}

impl Llm for ChatGptLlm {
    fn complete<'a>(
        &'a self,
        messages: &'a [ChatMessage],
        tools: Option<&'a Value>,
    ) -> LlmFuture<'a> {
        Box::pin(async move {
            let token = self.tokens.token().await.map_err(llm_error)?;
            let namespaced = tools.is_some() && !PLAIN_TOOLS.load(Ordering::Relaxed);
            let body = request_body(&self.model, messages, tools, namespaced);
            match send(&self.client, &self.url, &token, &body).await {
                Ok(output) => Ok(message_from_output(&output)),
                Err(error) if namespaced && refused_tools(&error) => {
                    PLAIN_TOOLS.store(true, Ordering::Relaxed);
                    let body = request_body(&self.model, messages, tools, false);
                    send(&self.client, &self.url, &token, &body)
                        .await
                        .map(|output| message_from_output(&output))
                        .map_err(llm_error)
                }
                Err(error) => Err(llm_error(error)),
            }
        })
    }
}

/// Translate on the plan: only the text and the target language are sent,
/// nothing is kept, and it never enters the assistant's conversation.
pub async fn translate(
    state: &AppState,
    model: &str,
    text: &str,
    from: &str,
    to: &str,
) -> Result<TranslateResult, ChatGptError> {
    let token = auth::access_token(state).await?;
    let client = auth::http_client(state)?;
    let body = json!({
        "model": model,
        "instructions": format!(
            "You are a professional translator. Translate the following text from {from} to {to}. \
             Output ONLY the translation, nothing else. Preserve formatting and line breaks."
        ),
        "input": [{"role": "user", "content": text}],
        "store": false,
        "stream": true,
    });
    let output = send(&client, &responses_url(), &token, &body).await?;
    let translated = output_text(&output);
    if translated.trim().is_empty() {
        return Err(ChatGptError::Api {
            status: None,
            message: "The model returned no translation".into(),
        });
    }
    Ok(TranslateResult {
        segments: pebble_translate::deeplx::build_segments(text, &translated),
        translated,
    })
}

/// A one-word request, to check a model in the settings.
pub async fn test_model(state: &AppState, model: &str) -> Result<(), ChatGptError> {
    let token = auth::access_token(state).await?;
    let client = auth::http_client(state)?;
    let body = json!({
        "model": model,
        "input": [{"role": "user", "content": "Reply with the single word: OK"}],
        "store": false,
        "stream": true,
    });
    send(&client, &responses_url(), &token, &body)
        .await
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> Value {
        json!([{"type":"function","function":{"name":"search_mail","description":"Search","parameters":{"type":"object","properties":{"query":{"type":"string"}}}}}])
    }

    #[test]
    fn conversations_become_responses_input_without_refused_fields() {
        let mut call = ChatMessage::assistant("");
        call.tool_calls = Some(vec![ToolCall {
            id: "call_1".into(),
            kind: "function".into(),
            function: FunctionCall {
                name: "search_mail".into(),
                arguments: r#"{"query":"x"}"#.into(),
            },
        }]);
        let messages = vec![
            ChatMessage::system("You are Pebble."),
            ChatMessage::user("Find it"),
            call,
            ChatMessage::tool("call_1", "[]"),
        ];
        let body = request_body("gpt-6.1-sol", &messages, Some(&tools()), true);
        assert_eq!(body["store"], false);
        assert_eq!(body["stream"], true);
        assert_eq!(body["instructions"], "You are Pebble.");
        for refused in [
            "temperature",
            "max_output_tokens",
            "top_p",
            "previous_response_id",
            "messages",
        ] {
            assert!(body.get(refused).is_none(), "{refused}");
        }
        let input = body["input"].as_array().unwrap();
        assert_eq!(input.len(), 3, "no system message item: {input:?}");
        assert_eq!(input[0], json!({"role":"user","content":"Find it"}));
        assert_eq!(input[1]["type"], "function_call");
        assert_eq!(input[1]["call_id"], "call_1");
        assert_eq!(input[1]["namespace"], NAMESPACE);
        assert_eq!(
            input[2],
            json!({"type":"function_call_output","call_id":"call_1","output":"[]"})
        );

        let tools = &body["tools"][0];
        assert_eq!(tools["type"], "namespace");
        assert_eq!(tools["tools"][0]["name"], "search_mail");
        assert_eq!(tools["tools"][0]["strict"], false);

        let plain = request_body("m", &messages, Some(&super::tests::tools()), false);
        assert_eq!(plain["tools"][0]["type"], "function");
        assert!(plain["input"][1].get("namespace").is_none());
    }

    #[test]
    fn output_items_become_text_and_tool_calls() {
        let output = vec![
            json!({"type":"reasoning","summary":[]}),
            json!({"type":"message","content":[{"type":"output_text","text":"Looking"}]}),
            json!({"type":"function_call","call_id":"call_9","name":"search_mail","namespace":NAMESPACE,"arguments":"{\"query\":\"x\"}"}),
            json!({"type":"function_call","call_id":"call_10","name":format!("{NAMESPACE}.read_thread"),"arguments":{"message_id":"m1"}}),
        ];
        let message = message_from_output(&output);
        assert_eq!(message.content.as_deref(), Some("Looking"));
        let calls = message.tool_calls.unwrap();
        assert_eq!(calls[0].id, "call_9");
        assert_eq!(calls[0].function.name, "search_mail");
        assert_eq!(calls[1].function.name, "read_thread");
        assert_eq!(calls[1].function.arguments, r#"{"message_id":"m1"}"#);
        assert!(message_from_output(&[
            json!({"type":"message","content":[{"type":"output_text","text":"Hi"}]})
        ])
        .tool_calls
        .is_none());
    }

    #[test]
    fn streams_complete_only_on_response_completed() {
        let mut stream = EventStream::default();
        assert!(stream
            .push(b"event: response.output_text.delta\r\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"Hel\"}\r\n\r\n")
            .is_none());
        let item = r#"{"type":"message","content":[{"type":"output_text","text":"Hello"}]}"#;
        let done = format!("data: {{\"type\":\"response.output_item.done\",\"item\":{item}}}\n\n");
        // Split mid-event: nothing settles until the blank line.
        let (a, b) = done.as_bytes().split_at(20);
        assert!(stream.push(a).is_none());
        assert!(stream.push(b).is_none());
        let completed = stream
            .push(b"data: {\"type\":\"response.completed\",\"response\":{\"output\":[]}}\n\n")
            .unwrap()
            .unwrap();
        assert_eq!(
            output_text(&completed),
            "Hello",
            "items gathered when the final output is empty"
        );
    }

    #[test]
    fn stream_failures_carry_the_plan_error() {
        let mut stream = EventStream::default();
        let failed = stream
            .push(br#"data: {"type":"response.failed","response":{"error":{"code":"subscription_sharing_usage_limit_exceeded","message":"limit"}}}

"#)
            .unwrap()
            .unwrap_err();
        assert_eq!(failed, ChatGptError::UsageLimit);
        assert!(failed.to_string().contains(auth::USAGE_URL));

        let mut stream = EventStream::default();
        let incomplete = stream
            .push(b"data: {\"type\":\"response.incomplete\",\"response\":{\"incomplete_details\":{\"reason\":\"max_output_tokens\"}}}\n\n")
            .unwrap()
            .unwrap_err();
        assert!(incomplete.to_string().contains("cut off"));

        let mut stream = EventStream::default();
        let error = stream
            .push(b"data: {\"type\":\"error\",\"code\":\"subscription_sharing_usage_unavailable\",\"message\":\"busy\"}\n\n")
            .unwrap()
            .unwrap_err();
        assert_eq!(error, ChatGptError::Unavailable);
    }

    #[test]
    fn http_errors_map_to_the_next_step() {
        assert_eq!(
            api_error(
                403,
                r#"{"error":{"code":"subscription_sharing_user_not_eligible","message":"x"}}"#
            ),
            ChatGptError::NotEligible
        );
        assert_eq!(
            api_error(
                400,
                r#"{"error":{"code":"subscription_sharing_unsupported_capability","param":"tools[0]"}}"#
            ),
            ChatGptError::Unsupported("tools[0]".into())
        );
        assert!(refused_tools(&ChatGptError::Unsupported("tools[0]".into())));
        assert!(!refused_tools(&ChatGptError::Unsupported(
            "reasoning".into()
        )));
        assert_eq!(
            api_error(401, r#"{"detail":"Unauthorized"}"#),
            ChatGptError::SignInAgain
        );
        assert_eq!(
            api_error(503, r#"{"detail":"later"}"#),
            ChatGptError::Unavailable
        );
        assert_eq!(
            api_error(403, r#"{"detail":"region"}"#),
            ChatGptError::Api {
                status: Some(403),
                message: "region".into()
            }
        );
        // The chat loop answers without tools when tools are refused.
        let refused = llm_error(ChatGptError::Unsupported("tools".into()));
        assert!(refused.tools_unsupported());
        assert!(!llm_error(ChatGptError::UsageLimit).tools_unsupported());
    }

    struct FixedToken;
    impl TokenSource for FixedToken {
        fn token(&self) -> Pin<Box<dyn Future<Output = Result<String, ChatGptError>> + Send + '_>> {
            Box::pin(async { Ok("access-1".to_string()) })
        }
    }

    /// A local server answering each request with the next reply, recording
    /// the bodies and authorization headers it got.
    async fn serve(
        replies: Vec<(u16, String)>,
    ) -> (String, Arc<std::sync::Mutex<Vec<(String, Value)>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1/responses", listener.local_addr().unwrap());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        tokio::spawn(async move {
            for (status, reply) in replies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    let n = stream.read(&mut chunk).await.unwrap();
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    if let Some(head_end) = text.find("\r\n\r\n") {
                        let head = text[..head_end].to_ascii_lowercase();
                        let length = head
                            .lines()
                            .find_map(|l| {
                                l.strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if buf.len() >= head_end + 4 + length {
                            let auth = head
                                .lines()
                                .find_map(|l| {
                                    l.strip_prefix("authorization:")
                                        .map(|v| v.trim().to_string())
                                })
                                .unwrap_or_default();
                            log.lock().unwrap().push((
                                auth,
                                serde_json::from_slice(&buf[head_end + 4..]).unwrap(),
                            ));
                            break;
                        }
                    }
                }
                let content_type = if status == 200 {
                    "text/event-stream"
                } else {
                    "application/json"
                };
                let response = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        (url, seen)
    }

    fn sse(events: &[Value]) -> String {
        events
            .iter()
            .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
            .collect()
    }

    #[tokio::test]
    async fn the_llm_runs_a_tool_round_trip_and_falls_back_to_plain_tools_once() {
        PLAIN_TOOLS.store(false, Ordering::Relaxed);
        let call = sse(&[
            json!({"type":"response.created","response":{}}),
            json!({"type":"response.completed","response":{"output":[
                {"type":"function_call","call_id":"c1","name":"search_mail","arguments":"{\"query\":\"invoice\"}"}
            ]}}),
        ]);
        let refused = r#"{"error":{"code":"subscription_sharing_unsupported_capability","param":"tools","message":"no namespaces"}}"#.to_string();
        let (url, seen) = serve(vec![(400, refused), (200, call)]).await;
        let llm = ChatGptLlm {
            client: reqwest::Client::new(),
            url,
            model: "gpt-6.1-sol".into(),
            tokens: Arc::new(FixedToken),
        };
        let messages = vec![
            ChatMessage::system("s"),
            ChatMessage::user("find the invoice"),
        ];
        let reply = llm.complete(&messages, Some(&tools())).await.unwrap();
        assert_eq!(
            reply.tool_calls.unwrap()[0].function.arguments,
            r#"{"query":"invoice"}"#
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].0, "bearer access-1");
        assert_eq!(seen[0].1["tools"][0]["type"], "namespace");
        assert_eq!(
            seen[1].1["tools"][0]["type"], "function",
            "retried with plain tools"
        );
        assert!(PLAIN_TOOLS.load(Ordering::Relaxed));
        PLAIN_TOOLS.store(false, Ordering::Relaxed);
    }

    #[tokio::test]
    async fn plan_limits_stop_the_request_without_retrying() {
        let limit =
            r#"{"error":{"code":"subscription_sharing_usage_limit_exceeded","message":"limit"}}"#
                .to_string();
        let (url, seen) = serve(vec![(429, limit)]).await;
        let error = send(&reqwest::Client::new(), &url, "t", &json!({}))
            .await
            .unwrap_err();
        assert_eq!(error, ChatGptError::UsageLimit);
        assert_eq!(seen.lock().unwrap().len(), 1);

        let (url, _) = serve(vec![(
            200,
            "data: {\"type\":\"response.created\"}\n\n".to_string(),
        )])
        .await;
        let cut = send(&reqwest::Client::new(), &url, "t", &json!({}))
            .await
            .unwrap_err();
        assert!(
            cut.to_string()
                .contains("closed before the answer finished"),
            "{cut}"
        );
    }
}
