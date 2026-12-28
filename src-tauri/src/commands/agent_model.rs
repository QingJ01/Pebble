//! The AI model the assistant uses (#107): a model on one of the shared
//! model connections (#156), stored as `{connection_id, model}` encrypted in
//! `secure_user_data` (never in cloud backups' plaintext part).
//!
//! Earlier versions stored the endpoint, model and API key here
//! ([`AgentModelConfig`]); those are still read until
//! `model_connections::migrate` has turned them into a connection. The
//! webview only learns whether a key is saved, never the key itself.

use std::time::{Duration, Instant};

use crate::commands::encrypted_store::{load_secure_user_data, store_secure_user_data};
use crate::commands::model_connections::{
    self, assistant_target, load_connections, ConnectionKind, ModelTarget, Purpose,
};
use crate::commands::network::get_global_proxy_raw;
use crate::state::AppState;
use pebble_core::PebbleError;
use pebble_translate::{is_private_network_host, TranslateService};
use serde::{Deserialize, Serialize};
use tauri::State;

type CmdResult<T> = std::result::Result<T, PebbleError>;

const STORE_KEY: &str = "agent_model";

/// What earlier versions stored: the service itself.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentModelConfig {
    pub endpoint: String,
    pub model: String,
    #[serde(default)]
    pub api_key: String,
}

/// The assistant's model on a shared connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssistantSelection {
    pub connection_id: String,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StoredAssistant {
    Selection(AssistantSelection),
    Legacy(AgentModelConfig),
}

/// Parse what is stored under `agent_model`, in either shape.
pub(crate) fn parse_stored(bytes: &[u8]) -> Option<StoredAssistant> {
    if let Ok(selection) = serde_json::from_slice::<AssistantSelection>(bytes) {
        return Some(StoredAssistant::Selection(selection));
    }
    serde_json::from_slice::<AgentModelConfig>(bytes)
        .ok()
        .map(StoredAssistant::Legacy)
}

pub(crate) fn load_selection(state: &AppState) -> CmdResult<Option<StoredAssistant>> {
    Ok(
        load_secure_user_data(&state.crypto, &state.store, STORE_KEY)?
            .and_then(|bytes| parse_stored(&bytes)),
    )
}

pub(crate) fn save_selection(state: &AppState, selection: &AssistantSelection) -> CmdResult<()> {
    let bytes = serde_json::to_vec(selection).map_err(|e| PebbleError::Internal(e.to_string()))?;
    store_secure_user_data(&state.crypto, &state.store, STORE_KEY, &bytes)
}

pub(crate) fn delete_selection(state: &AppState) -> CmdResult<()> {
    state.store.delete_secure_user_data(STORE_KEY)
}

/// Normalise the endpoint and return the Chat Completions URL. Accepts a
/// base URL (`https://api.example.com`), one ending in `/v1`, or the full
/// `…/chat/completions` URL.
pub fn chat_completions_url(endpoint: &str) -> CmdResult<String> {
    let trimmed = endpoint.trim().trim_end_matches('/');
    let parsed = url::Url::parse(trimmed).map_err(|_| {
        PebbleError::Validation("Enter the endpoint as a URL, e.g. https://api.openai.com".into())
    })?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Err(PebbleError::Validation(
            "The endpoint must start with https:// or http://".into(),
        ));
    }
    // Plain http:// is fine on this machine or a private network (a LAN
    // Ollama box, say); anything public needs TLS (#141).
    if parsed.scheme() == "http" {
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(PebbleError::Validation(
                "Credentials are not allowed in plain HTTP endpoint URLs".into(),
            ));
        }
        if !parsed.host_str().is_some_and(is_private_network_host) {
            return Err(PebbleError::Validation(
                "Use https:// for public endpoints (http:// is only allowed for this machine or a private network address)".into(),
            ));
        }
    }
    Ok(if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/chat/completions")
    } else {
        format!("{trimmed}/v1/chat/completions")
    })
}

fn is_local_host(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    host == "localhost" || host == "127.0.0.1" || host == "::1" || host.ends_with(".localhost")
}

pub(crate) fn is_local_endpoint(endpoint: &str) -> bool {
    url::Url::parse(endpoint.trim())
        .ok()
        .and_then(|url| url.host_str().map(is_local_host))
        .unwrap_or(false)
}

/// Same scheme, host and port.
fn same_origin(a: &str, b: &str) -> bool {
    match (url::Url::parse(a.trim()), url::Url::parse(b.trim())) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => false,
    }
}

/// The key to keep for a connection being saved: a typed key wins, an empty
/// one keeps the saved key unless `clear_api_key`. The saved key only ever
/// goes back to the server it was saved for: a new host (typed before its
/// key, or by script in the webview) must get its own key.
pub(crate) fn merge_api_key(
    saved: Option<(String, String)>,
    endpoint: &str,
    api_key: Option<String>,
    clear_api_key: bool,
) -> String {
    let saved_key = saved
        .filter(|(saved_endpoint, _)| same_origin(saved_endpoint, endpoint))
        .map(|(_, key)| key)
        .unwrap_or_default();
    match api_key.map(|key| key.trim().to_string()) {
        Some(key) if !key.is_empty() => key,
        _ if clear_api_key => String::new(),
        _ => saved_key,
    }
}

/// What the webview may see.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentModelView {
    pub configured: bool,
    pub connection_id: String,
    pub connection_name: String,
    pub endpoint: String,
    pub model: String,
    pub has_api_key: bool,
    /// The endpoint is on this machine (mail never leaves the device).
    pub local: bool,
    /// It runs on the user's ChatGPT plan.
    pub chatgpt: bool,
    /// Automatic work (notification triage, summaries) may use it: never
    /// the ChatGPT plan.
    pub background: bool,
}

impl AgentModelView {
    fn none() -> Self {
        Self {
            configured: false,
            connection_id: String::new(),
            connection_name: String::new(),
            endpoint: String::new(),
            model: String::new(),
            has_api_key: false,
            local: false,
            chatgpt: false,
            background: false,
        }
    }
}

fn view(state: &AppState) -> CmdResult<AgentModelView> {
    Ok(match load_selection(state)? {
        None => AgentModelView::none(),
        Some(StoredAssistant::Legacy(config)) => AgentModelView {
            configured: !config.endpoint.is_empty() && !config.model.is_empty(),
            local: is_local_endpoint(&config.endpoint),
            has_api_key: !config.api_key.is_empty(),
            connection_name: model_connections::default_name(&config.endpoint),
            endpoint: config.endpoint,
            model: config.model,
            background: true,
            ..AgentModelView::none()
        },
        Some(StoredAssistant::Selection(selection)) => {
            let connections = load_connections(state)?;
            match connections.get(&selection.connection_id) {
                None => AgentModelView::none(),
                Some(connection) => {
                    let configured = !selection.model.trim().is_empty();
                    match &connection.kind {
                        ConnectionKind::OpenaiCompatible { endpoint, api_key } => AgentModelView {
                            configured,
                            connection_id: connection.id.clone(),
                            connection_name: connection.name.clone(),
                            endpoint: endpoint.clone(),
                            model: selection.model,
                            has_api_key: !api_key.is_empty(),
                            local: is_local_endpoint(endpoint),
                            chatgpt: false,
                            background: configured,
                        },
                        ConnectionKind::Chatgpt => AgentModelView {
                            configured,
                            connection_id: connection.id.clone(),
                            connection_name: connection.name.clone(),
                            model: selection.model,
                            chatgpt: true,
                            ..AgentModelView::none()
                        },
                    }
                }
            }
        }
    })
}

#[tauri::command]
pub async fn get_agent_model(state: State<'_, AppState>) -> CmdResult<AgentModelView> {
    view(&state)
}

/// Use `model` on connection `connection_id` for the assistant.
#[tauri::command]
pub async fn set_agent_model(
    state: State<'_, AppState>,
    connection_id: String,
    model: String,
) -> CmdResult<AgentModelView> {
    let model = model.trim().to_string();
    if model.is_empty() {
        return Err(PebbleError::Validation("Enter a model name".into()));
    }
    if load_connections(&state)?.get(&connection_id).is_none() {
        return Err(PebbleError::Validation("Choose a connection".into()));
    }
    save_selection(
        &state,
        &AssistantSelection {
            connection_id,
            model,
        },
    )?;
    view(&state)
}

#[tauri::command]
pub async fn clear_agent_model(state: State<'_, AppState>) -> CmdResult<()> {
    delete_selection(&state)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentModelTest {
    pub ok: bool,
    pub latency_ms: u64,
    pub message: String,
}

/// Send a one-line request to check a model on a connection. Without
/// arguments, the assistant's saved choice.
#[tauri::command]
pub async fn test_agent_model(
    state: State<'_, AppState>,
    connection_id: Option<String>,
    model: Option<String>,
) -> CmdResult<AgentModelTest> {
    let target = match (connection_id, model) {
        (Some(id), Some(model)) if !model.trim().is_empty() => {
            let connections = load_connections(&state)?;
            match connections.get(&id).map(|c| &c.kind) {
                Some(ConnectionKind::OpenaiCompatible { endpoint, api_key }) => ModelTarget::Api {
                    endpoint: endpoint.clone(),
                    api_key: api_key.clone(),
                    model: model.trim().to_string(),
                },
                Some(ConnectionKind::Chatgpt) => ModelTarget::ChatGpt {
                    model: model.trim().to_string(),
                },
                None => return Err(PebbleError::Validation("Choose a connection".into())),
            }
        }
        _ => assistant_target(&state, Purpose::Chat)?
            .ok_or_else(|| PebbleError::Validation("Choose a connection and a model".into()))?,
    };
    let started = Instant::now();
    let outcome = match target {
        ModelTarget::Api {
            endpoint,
            api_key,
            model,
        } => test_api(&state, &endpoint, &api_key, &model).await?,
        ModelTarget::ChatGpt { model } => crate::chatgpt::responses::test_model(&state, &model)
            .await
            .map_err(|e| e.to_string()),
    };
    let latency_ms = started.elapsed().as_millis() as u64;
    Ok(match outcome {
        Ok(()) => AgentModelTest {
            ok: true,
            latency_ms,
            message: String::new(),
        },
        Err(message) => AgentModelTest {
            ok: false,
            latency_ms,
            message,
        },
    })
}

async fn test_api(
    state: &AppState,
    endpoint: &str,
    api_key: &str,
    model: &str,
) -> CmdResult<Result<(), String>> {
    let url = chat_completions_url(endpoint)?;
    let proxy = get_global_proxy_raw(&state.crypto, &state.store)?;
    let client = TranslateService::http_client_with_proxy(proxy.as_ref())?;
    let request = test_request(&client, &url, api_key, model);
    Ok(match request.send().await {
        Ok(response) if response.status().is_success() => Ok(()),
        Ok(response) => {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            let detail: String = body.chars().take(200).collect();
            Err(format!("HTTP {status}: {detail}"))
        }
        Err(error) => Err(network_error(error)),
    })
}

fn test_request(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
    model: &str,
) -> reqwest::RequestBuilder {
    let mut request = pebble_translate::llm::model_post(client, url, None)
        .timeout(Duration::from_secs(30))
        .json(&test_body(model));
    if !api_key.is_empty() {
        request = request.bearer_auth(api_key);
    }
    request
}

/// The test request: small by asking for one word, without `max_tokens`
/// (OpenAI's reasoning models reject it, and a thinking model can spend a
/// few tokens thinking before it answers, which a tiny cap would turn into
/// a false failure).
fn test_body(model: &str) -> serde_json::Value {
    serde_json::json!({
        "model": model,
        "messages": [{ "role": "user", "content": "Reply with the single word: OK" }],
    })
}

/// A request error without the URL (it can carry an account id or a key).
pub(crate) fn network_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "The model didn't answer within 30 seconds".into()
    } else {
        error.without_url().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_model_test_has_its_own_session_and_preserves_auth_and_body() {
        let client = reqwest::Client::new();
        let url = "https://opencode.ai/inference/go/openai/v1/chat/completions";
        let first = test_request(&client, url, "secret", "m").build().unwrap();
        let second = test_request(&client, url, "secret", "m").build().unwrap();
        assert_ne!(
            first.headers()["x-opencode-session"],
            second.headers()["x-opencode-session"]
        );
        assert_eq!(first.headers()["authorization"], "Bearer secret");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(first.body().unwrap().as_bytes().unwrap())
                .unwrap(),
            test_body("m")
        );
        let local = test_request(
            &client,
            "http://localhost:11434/v1/chat/completions",
            "",
            "m",
        )
        .build()
        .unwrap();
        assert!(local.headers().get("authorization").is_none());
        assert!(local.headers().get("x-opencode-session").is_none());
    }

    #[test]
    fn the_test_request_has_no_token_cap() {
        let body = test_body("o4-mini");
        assert_eq!(body["model"], "o4-mini");
        assert!(body.get("max_tokens").is_none() && body.get("max_completion_tokens").is_none());
    }

    #[tokio::test]
    async fn network_errors_leave_the_url_out() {
        // Nothing listens on port 1.
        let error = reqwest::Client::new()
            .post("http://127.0.0.1:1/v1/secret-key-123/chat/completions")
            .send()
            .await
            .unwrap_err();
        let message = network_error(error);
        assert!(!message.contains("secret-key-123"), "{message}");
    }

    #[test]
    fn translation_calls_the_same_url_as_the_assistant() {
        use pebble_translate::{llm::api_url, types::LLMMode};
        for endpoint in [
            "https://api.example.com",
            "https://api.example.com/v1/",
            "https://openrouter.ai/api/v1/chat/completions",
            "https://gateway.example/api/chat/completions",
            "http://localhost:11434",
        ] {
            assert_eq!(
                api_url(endpoint, &LLMMode::Completions),
                chat_completions_url(endpoint).unwrap(),
                "{endpoint}"
            );
        }
    }

    #[test]
    fn endpoint_urls_are_normalised() {
        assert_eq!(
            chat_completions_url("https://api.example.com").unwrap(),
            "https://api.example.com/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("https://api.example.com/v1/").unwrap(),
            "https://api.example.com/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("https://openrouter.ai/api/v1/chat/completions").unwrap(),
            "https://openrouter.ai/api/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("http://localhost:11434").unwrap(),
            "http://localhost:11434/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("http://192.168.23.1:3425").unwrap(),
            "http://192.168.23.1:3425/v1/chat/completions"
        );
        assert!(
            chat_completions_url("http://api.example.com").is_err(),
            "plain http only for this machine or a private network"
        );
        assert!(
            chat_completions_url("http://admin:secret@10.0.0.5:11434").is_err(),
            "no credentials in cleartext URLs, even on the LAN"
        );
        assert!(chat_completions_url("ftp://x").is_err());
        assert!(chat_completions_url("not a url").is_err());
    }

    #[test]
    fn saved_key_is_kept_unless_replaced_or_cleared() {
        let saved = || Some(("https://a".to_string(), "sk-old".to_string()));
        assert_eq!(
            merge_api_key(saved(), "https://a/v1/", None, false),
            "sk-old",
            "same server, other path"
        );
        assert_eq!(
            merge_api_key(saved(), "https://a", Some("  ".into()), false),
            "sk-old"
        );
        assert_eq!(
            merge_api_key(saved(), "https://b", None, false),
            "",
            "a new server never gets the saved key"
        );
        assert_eq!(merge_api_key(saved(), "http://a", None, false), "");
        assert_eq!(
            merge_api_key(saved(), "https://b", Some("sk-new".into()), false),
            "sk-new"
        );
        assert_eq!(merge_api_key(saved(), "https://a", None, true), "");
        assert_eq!(merge_api_key(None, "https://b", None, false), "");
    }

    #[test]
    fn both_stored_shapes_are_read() {
        assert_eq!(
            parse_stored(br#"{"connection_id":"c1","model":"m"}"#),
            Some(StoredAssistant::Selection(AssistantSelection {
                connection_id: "c1".into(),
                model: "m".into()
            }))
        );
        assert_eq!(
            parse_stored(br#"{"endpoint":"https://a","model":"m","api_key":"sk"}"#),
            Some(StoredAssistant::Legacy(AgentModelConfig {
                endpoint: "https://a".into(),
                model: "m".into(),
                api_key: "sk".into()
            }))
        );
        assert_eq!(parse_stored(b"nonsense"), None);
    }
}
