//! A minimal OpenAI-compatible Chat Completions client with tool calls.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl ChatMessage {
    pub fn system(text: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: Some(text.into()),
            tool_calls: None,
            tool_call_id: None,
        }
    }
    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: Some(text.into()),
            tool_calls: None,
            tool_call_id: None,
        }
    }
    pub fn assistant(text: impl Into<String>) -> Self {
        Self {
            role: "assistant".into(),
            content: Some(text.into()),
            tool_calls: None,
            tool_call_id: None,
        }
    }
    pub fn tool(id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: Some(id.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type", default = "function_type")]
    pub kind: String,
    pub function: FunctionCall,
}

fn function_type() -> String {
    "function".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FunctionCall {
    pub name: String,
    /// JSON text. Some servers send an object; it is normalised to text.
    #[serde(deserialize_with = "arguments_as_text")]
    pub arguments: String,
}

fn arguments_as_text<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(match value {
        Value::String(text) => text,
        Value::Null => "{}".into(),
        other => other.to_string(),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct LlmError {
    pub status: Option<u16>,
    pub message: String,
}

impl LlmError {
    /// The server rejected the request because of `tools` (no function calling).
    pub fn tools_unsupported(&self) -> bool {
        let text = self.message.to_lowercase();
        matches!(self.status, Some(400 | 404 | 422 | 501))
            && (text.contains("tool") || text.contains("function"))
    }

    /// The server rejected `reasoning_effort` (unknown field or value).
    pub fn reasoning_unsupported(&self) -> bool {
        matches!(self.status, Some(400 | 422)) && self.message.to_lowercase().contains("reasoning")
    }
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.status {
            Some(status) => write!(f, "HTTP {status}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

pub type LlmFuture<'a> = Pin<Box<dyn Future<Output = Result<ChatMessage, LlmError>> + Send + 'a>>;

/// A chat model. `tools` is `None` to ask for a plain answer.
pub trait Llm: Send + Sync {
    fn complete<'a>(
        &'a self,
        messages: &'a [ChatMessage],
        tools: Option<&'a Value>,
    ) -> LlmFuture<'a>;
}

pub struct OpenAiCompatible {
    pub client: reqwest::Client,
    pub url: String,
    pub model: String,
    pub api_key: String,
    /// Stable across all tool rounds, retries and turns of this conversation.
    pub session_id: String,
}

/// Parse a Chat Completions response body into the assistant message.
pub fn parse_completion(body: &Value) -> Result<ChatMessage, LlmError> {
    let message = body.pointer("/choices/0/message").ok_or_else(|| LlmError {
        status: None,
        message: "The model returned no message".into(),
    })?;
    let mut parsed: ChatMessage =
        serde_json::from_value(message.clone()).map_err(|e| LlmError {
            status: None,
            message: format!("Unexpected reply from the model: {e}"),
        })?;
    parsed.role = "assistant".into();
    if parsed
        .tool_calls
        .as_ref()
        .is_some_and(|calls| calls.is_empty())
    {
        parsed.tool_calls = None;
    }
    Ok(parsed)
}

impl OpenAiCompatible {
    fn body(&self, messages: &[ChatMessage]) -> Value {
        serde_json::json!({
            "model": self.model,
            "messages": messages,
            "temperature": 0.2,
        })
    }

    fn request(&self, body: &Value) -> reqwest::RequestBuilder {
        let mut request =
            pebble_translate::llm::model_post(&self.client, &self.url, Some(&self.session_id))
                .timeout(Duration::from_secs(90))
                .json(body);
        if !self.api_key.is_empty() {
            request = request.bearer_auth(&self.api_key);
        }
        request
    }

    async fn post(&self, body: &Value) -> Result<ChatMessage, LlmError> {
        // Errors without the URL: it can carry an account id or a key.
        let response = self.request(body).send().await.map_err(|e| LlmError {
            status: None,
            message: if e.is_timeout() {
                "The model didn't answer in time".into()
            } else {
                e.without_url().to_string()
            },
        })?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(LlmError {
                status: Some(status.as_u16()),
                message: text.chars().take(300).collect(),
            });
        }
        let json: Value = response.json().await.map_err(|e| LlmError {
            status: None,
            message: format!("Unreadable reply from the model: {}", e.without_url()),
        })?;
        parse_completion(&json)
    }

    /// A plain answer without the model's thinking step, for short tasks
    /// that must be quick (notification triage, the briefing summary).
    /// Thinking models are several times slower and no more accurate there.
    /// A server that doesn't know `reasoning_effort` gets the request again
    /// without it, and later requests to it (same URL and model, for the
    /// life of the process) leave it out from the start.
    pub async fn complete_quick(&self, messages: &[ChatMessage]) -> Result<ChatMessage, LlmError> {
        let mut body = self.body(messages);
        let key = format!("{}\n{}", self.url, self.model);
        if no_reasoning_effort()
            .lock()
            .is_ok_and(|set| set.contains(&key))
        {
            return self.post(&body).await;
        }
        body["reasoning_effort"] = "none".into();
        match self.post(&body).await {
            Err(error) if error.reasoning_unsupported() => {
                if let Ok(mut set) = no_reasoning_effort().lock() {
                    set.insert(key);
                }
                if let Some(fields) = body.as_object_mut() {
                    fields.remove("reasoning_effort");
                }
                self.post(&body).await
            }
            other => other,
        }
    }
}

/// Endpoints (URL and model) known to reject `reasoning_effort`.
fn no_reasoning_effort() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static SET: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    SET.get_or_init(Default::default)
}

impl Llm for OpenAiCompatible {
    fn complete<'a>(
        &'a self,
        messages: &'a [ChatMessage],
        tools: Option<&'a Value>,
    ) -> LlmFuture<'a> {
        Box::pin(async move {
            let mut body = self.body(messages);
            if let Some(tools) = tools {
                body["tools"] = tools.clone();
                body["tool_choice"] = "auto".into();
            }
            self.post(&body).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_rounds_and_fallbacks_keep_the_conversation_id() {
        let mut llm = client("https://opencode.ai/zen/go/v1/chat/completions".into());
        llm.api_key = "secret".into();
        let original = llm.body(&[ChatMessage::user("hello")]);
        let mut tools = original.clone();
        tools["tools"] = serde_json::json!([]);
        let mut quick = original.clone();
        quick["reasoning_effort"] = "none".into();
        for body in [tools, original.clone(), quick, original] {
            let request = llm.request(&body).build().unwrap();
            assert_eq!(
                request.headers()["x-opencode-session"].to_str().unwrap(),
                llm.session_id
            );
            assert_eq!(request.headers()["authorization"], "Bearer secret");
        }
        llm.url = "http://localhost:11434/v1/chat/completions".into();
        let request = llm.request(&serde_json::json!({})).build().unwrap();
        assert!(request.headers().get("x-opencode-session").is_none());
        assert!(request.headers().get("user-agent").is_none());
    }

    #[test]
    fn parses_text_and_tool_calls_in_both_argument_styles() {
        let text = parse_completion(
            &serde_json::json!({"choices":[{"message":{"role":"assistant","content":"Hi"}}]}),
        )
        .unwrap();
        assert_eq!(text.content.as_deref(), Some("Hi"));
        assert!(text.tool_calls.is_none());

        let call = parse_completion(&serde_json::json!({"choices":[{"message":{"role":"assistant","content":null,
            "tool_calls":[{"id":"c1","type":"function","function":{"name":"search_mail","arguments":"{\"query\":\"x\"}"}}]}}]})).unwrap();
        assert_eq!(
            call.tool_calls.as_ref().unwrap()[0].function.arguments,
            r#"{"query":"x"}"#
        );

        // Ollama-style: arguments as an object, no `type`.
        let ollama = parse_completion(&serde_json::json!({"choices":[{"message":{"role":"assistant","content":"",
            "tool_calls":[{"id":"c2","function":{"name":"read_thread","arguments":{"message_id":"m1"}}}]}}]})).unwrap();
        let call = &ollama.tool_calls.unwrap()[0];
        assert_eq!(call.kind, "function");
        assert_eq!(call.function.arguments, r#"{"message_id":"m1"}"#);

        assert!(parse_completion(&serde_json::json!({"error": "x"})).is_err());
    }

    #[test]
    fn recognises_servers_without_function_calling() {
        let no_tools = LlmError {
            status: Some(400),
            message: "model does not support tools".into(),
        };
        assert!(no_tools.tools_unsupported());
        let auth = LlmError {
            status: Some(401),
            message: "bad key".into(),
        };
        assert!(!auth.tools_unsupported());
    }

    #[test]
    fn recognises_servers_without_reasoning_effort() {
        let rejected = LlmError {
            status: Some(400),
            message: "Unrecognized request argument supplied: reasoning_effort".into(),
        };
        assert!(rejected.reasoning_unsupported());
        let other = LlmError {
            status: Some(400),
            message: "context length exceeded".into(),
        };
        assert!(!other.reasoning_unsupported());
    }

    /// A one-shot local server: answers each request with the next reply and
    /// records the bodies it got.
    async fn serve(
        replies: Vec<(u16, &'static str)>,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<Value>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/v1/chat/completions",
            listener.local_addr().unwrap()
        );
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = std::sync::Arc::clone(&seen);
        tokio::spawn(async move {
            for (status, reply) in replies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = stream.read(&mut chunk).await.unwrap();
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf);
                    if let Some(head_end) = text.find("\r\n\r\n") {
                        let length = text[..head_end]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if buf.len() >= head_end + 4 + length {
                            log.lock()
                                .unwrap()
                                .push(serde_json::from_slice(&buf[head_end + 4..]).unwrap());
                            break;
                        }
                    }
                }
                let response = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        (url, seen)
    }

    fn client(url: String) -> OpenAiCompatible {
        OpenAiCompatible {
            client: reqwest::Client::new(),
            url,
            model: "m".into(),
            api_key: String::new(),
            session_id: pebble_core::new_id(),
        }
    }

    #[tokio::test]
    async fn quick_answers_turn_thinking_off_and_retry_without_it_when_rejected() {
        let ok = r#"{"choices":[{"message":{"role":"assistant","content":"hi","reasoning_content":"..."}}]}"#;
        let (url, seen) = serve(vec![(200, ok)]).await;
        let reply = client(url)
            .complete_quick(&[ChatMessage::user("x")])
            .await
            .unwrap();
        assert_eq!(reply.content.as_deref(), Some("hi"));
        assert_eq!(seen.lock().unwrap()[0]["reasoning_effort"], "none");

        let rejected = r#"{"error":{"message":"Unsupported parameter: 'reasoning_effort'"}}"#;
        let (url, seen) = serve(vec![(400, rejected), (200, ok), (200, ok)]).await;
        let rejecting = client(url);
        let reply = rejecting
            .complete_quick(&[ChatMessage::user("x")])
            .await
            .unwrap();
        assert_eq!(reply.content.as_deref(), Some("hi"));
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 2);
            assert!(
                seen[1].get("reasoning_effort").is_none(),
                "retried without it"
            );
        }
        // The next request to that server leaves it out from the start: one
        // round trip, not two.
        let reply = rejecting
            .complete_quick(&[ChatMessage::user("y")])
            .await
            .unwrap();
        assert_eq!(reply.content.as_deref(), Some("hi"));
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 3);
            assert!(seen[2].get("reasoning_effort").is_none());
        }

        let (url, _) = serve(vec![(400, r#"{"error":"bad"}"#)]).await;
        let error = client(url)
            .complete_quick(&[ChatMessage::user("x")])
            .await
            .unwrap_err();
        assert_eq!(error.status, Some(400), "other errors aren't retried");
    }

    #[test]
    fn serialises_tool_results_for_the_api() {
        let json = serde_json::to_value(ChatMessage::tool("c1", "{}")).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"role":"tool","content":"{}","tool_call_id":"c1"})
        );
    }
}
