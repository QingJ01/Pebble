//! Model connections (#156): the AI services Pebble talks to, set up once in
//! Settings → AI & Translation and shared by the assistant and translation.
//!
//! Stored encrypted in `secure_user_data` under [`CONNECTIONS_KEY`]. A
//! connection is either an OpenAI-compatible service (endpoint and an
//! optional API key) or the user's ChatGPT plan (#155), whose tokens
//! `crate::chatgpt` keeps apart, on this device only.
//!
//! What each feature uses is stored with the feature: the assistant's
//! `{connection_id, model}` under `agent_model`, translation's in its LLM
//! provider config. Earlier versions kept an endpoint and key in both places;
//! [`migrate`] turns those into connections (one shared connection when both
//! used the same service and key) and the resolvers read the old shape until
//! it has run.
//!
//! Automatic work (notification triage, briefing and card summaries) asks
//! for [`Purpose::Background`]: it never runs on the ChatGPT plan, which is
//! only used for what the user asks for.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::agent::llm::OpenAiCompatible;
use crate::commands::agent_model::{
    chat_completions_url, is_local_endpoint, load_selection, merge_api_key, save_selection,
    AgentModelTest, AssistantSelection, StoredAssistant,
};
use crate::commands::encrypted_store::{
    is_unreadable_settings_error, load_secure_user_data, store_secure_user_data,
};
use crate::commands::network::get_global_proxy_raw;
use crate::state::AppState;
use pebble_core::{new_id, PebbleError};
use pebble_translate::types::TranslateProviderConfig;
use pebble_translate::TranslateService;
use serde::{Deserialize, Serialize};
use tauri::State;

type CmdResult<T> = std::result::Result<T, PebbleError>;

pub const CONNECTIONS_KEY: &str = "model_connections";
/// The one ChatGPT plan connection (a single signed-in account for now).
pub const CHATGPT_CONNECTION_ID: &str = "chatgpt";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConnectionKind {
    OpenaiCompatible {
        endpoint: String,
        #[serde(default)]
        api_key: String,
    },
    /// The user's ChatGPT plan; tokens live in `crate::chatgpt`.
    Chatgpt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelConnection {
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub kind: ConnectionKind,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Connections {
    #[serde(default)]
    pub connections: Vec<ModelConnection>,
}

impl Connections {
    pub fn get(&self, id: &str) -> Option<&ModelConnection> {
        self.connections.iter().find(|c| c.id == id)
    }

    /// The API connection for this service and key, if there is one.
    fn find_api(&self, endpoint: &str, api_key: &str) -> Option<&ModelConnection> {
        self.connections.iter().find(|c| match &c.kind {
            ConnectionKind::OpenaiCompatible {
                endpoint: saved,
                api_key: saved_key,
            } => same_service(saved, endpoint) && saved_key == api_key,
            ConnectionKind::Chatgpt => false,
        })
    }

    /// The id of the API connection for this service and key, added if new.
    fn find_or_add_api(&mut self, endpoint: &str, api_key: &str) -> String {
        if let Some(found) = self.find_api(endpoint, api_key) {
            return found.id.clone();
        }
        let id = new_id();
        self.connections.push(ModelConnection {
            id: id.clone(),
            name: default_name(endpoint),
            kind: ConnectionKind::OpenaiCompatible {
                endpoint: endpoint.trim().trim_end_matches('/').to_string(),
                api_key: api_key.to_string(),
            },
        });
        id
    }
}

/// Two endpoints reach the same API (`https://x`, `https://x/v1` and
/// `https://x/v1/chat/completions` all do).
fn same_service(a: &str, b: &str) -> bool {
    match (chat_completions_url(a), chat_completions_url(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.trim().trim_end_matches('/') == b.trim().trim_end_matches('/'),
    }
}

/// "api.openai.com", "localhost:11434".
pub fn default_name(endpoint: &str) -> String {
    url::Url::parse(endpoint.trim())
        .ok()
        .and_then(|url| {
            url.host_str().map(|host| match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            })
        })
        .unwrap_or_else(|| endpoint.trim().to_string())
}

/// Serialises every change to the connections and the selections that
/// point at them (migration, saves, removal).
fn write_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The saved connections. Ones this device can't decrypt (the key in the
/// system credential store changed) count as none, so they can be set up
/// again and a backup can still be restored; the next save replaces them.
pub fn load_connections(state: &AppState) -> CmdResult<Connections> {
    let bytes = match load_secure_user_data(&state.crypto, &state.store, CONNECTIONS_KEY) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(Connections::default()),
        Err(error) if is_unreadable_settings_error(&error) => {
            tracing::warn!("Model connections can't be decrypted; starting from none: {error}");
            return Ok(Connections::default());
        }
        Err(error) => return Err(error),
    };
    serde_json::from_slice(&bytes)
        .map_err(|e| PebbleError::Internal(format!("Unreadable model connections: {e}")))
}

pub(crate) fn save_connections(state: &AppState, connections: &Connections) -> CmdResult<()> {
    let bytes =
        serde_json::to_vec(connections).map_err(|e| PebbleError::Internal(e.to_string()))?;
    store_secure_user_data(&state.crypto, &state.store, CONNECTIONS_KEY, &bytes)
}

/// Add the ChatGPT connection after a sign-in (no-op when it is there).
pub(crate) fn ensure_chatgpt_connection(state: &AppState) -> CmdResult<()> {
    let _guard = write_lock();
    let mut connections = load_connections(state)?;
    if connections.get(CHATGPT_CONNECTION_ID).is_none() {
        connections.connections.push(ModelConnection {
            id: CHATGPT_CONNECTION_ID.into(),
            name: "ChatGPT".into(),
            kind: ConnectionKind::Chatgpt,
        });
        save_connections(state, &connections)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Migration from the per-feature settings of earlier versions.

/// The translation config, decrypted, with its enabled flag.
fn load_translate(state: &AppState) -> CmdResult<Option<(TranslateProviderConfig, bool)>> {
    let Some(stored) = state.store.get_translate_config()? else {
        return Ok(None);
    };
    let decrypted = crate::commands::translate::decrypt_config(state, &stored.config)?;
    Ok(serde_json::from_str(&decrypted)
        .ok()
        .map(|config| (config, stored.is_enabled)))
}

fn save_translate(
    state: &AppState,
    config: &TranslateProviderConfig,
    is_enabled: bool,
) -> CmdResult<()> {
    let json = serde_json::to_string(config).map_err(|e| PebbleError::Internal(e.to_string()))?;
    let now = pebble_core::now_timestamp();
    let created_at = state
        .store
        .get_translate_config()?
        .map(|tc| tc.created_at)
        .unwrap_or(now);
    state
        .store
        .save_translate_config(&pebble_core::TranslateConfig {
            id: crate::commands::encrypted_store::ACTIVE_TRANSLATE_CONFIG_ID.to_string(),
            provider_type: "llm".to_string(),
            config: crate::commands::translate::encrypt_config(state, &json)?,
            is_enabled,
            created_at,
            updated_at: now,
        })
}

/// `loaded`, or nothing when it can't be decrypted on this device: there is
/// nothing to carry over or list from it, and the feature that needs it
/// says so when it runs.
fn unless_unreadable<T>(loaded: CmdResult<Option<T>>, what: &str) -> CmdResult<Option<T>> {
    match loaded {
        Err(error) if is_unreadable_settings_error(&error) => {
            tracing::warn!("Skipping {what}: {error}");
            Ok(None)
        }
        other => other,
    }
}

/// Turn the assistant's and translation's own endpoint and key into shared
/// connections. Idempotent and cheap: run at startup, after a restore and
/// before the settings are shown.
pub fn migrate(state: &AppState) -> CmdResult<()> {
    let _guard = write_lock();
    let mut connections = load_connections(state)?;
    let before = connections.clone();

    let assistant = match unless_unreadable(load_selection(state), "the assistant's model")? {
        Some(StoredAssistant::Legacy(config)) if !config.endpoint.trim().is_empty() => {
            let id = connections.find_or_add_api(&config.endpoint, &config.api_key);
            Some(AssistantSelection {
                connection_id: id,
                model: config.model,
            })
        }
        _ => None,
    };

    let translate = match unless_unreadable(load_translate(state), "the translation settings")? {
        Some((
            TranslateProviderConfig::LLM {
                endpoint,
                api_key,
                model,
                mode,
                connection_id: None,
            },
            is_enabled,
        )) if !endpoint.trim().is_empty() => {
            let id = connections.find_or_add_api(&endpoint, &api_key);
            Some((
                TranslateProviderConfig::LLM {
                    endpoint: String::new(),
                    api_key: String::new(),
                    model,
                    mode,
                    connection_id: Some(id),
                },
                is_enabled,
            ))
        }
        _ => None,
    };

    // Connections first: a crash in between leaves a legacy selection that
    // the next run maps onto the same connection.
    if connections != before {
        save_connections(state, &connections)?;
    }
    if let Some(selection) = assistant {
        save_selection(state, &selection)?;
    }
    if let Some((config, is_enabled)) = translate {
        save_translate(state, &config, is_enabled)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Resolving what a feature uses.

/// Why a model is wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Something the user asked for (a chat question, a test).
    Chat,
    /// Automatic work nobody asked for this moment. Never the ChatGPT plan.
    Background,
}

/// The model a request goes to.
#[derive(Debug, Clone, PartialEq)]
pub enum ModelTarget {
    Api {
        endpoint: String,
        api_key: String,
        model: String,
    },
    ChatGpt {
        model: String,
    },
}

/// What a selection's connection resolves to; `None` when it is gone.
fn target_for(connections: &Connections, connection_id: &str, model: &str) -> Option<ModelTarget> {
    if model.trim().is_empty() {
        return None;
    }
    match &connections.get(connection_id)?.kind {
        ConnectionKind::OpenaiCompatible { endpoint, api_key } => Some(ModelTarget::Api {
            endpoint: endpoint.clone(),
            api_key: api_key.clone(),
            model: model.to_string(),
        }),
        ConnectionKind::Chatgpt => Some(ModelTarget::ChatGpt {
            model: model.to_string(),
        }),
    }
}

/// The assistant's model for `purpose`; `None` when none is set up, its
/// connection is gone, or (for background work) it is the ChatGPT plan.
pub fn assistant_target(state: &AppState, purpose: Purpose) -> CmdResult<Option<ModelTarget>> {
    let target = match load_selection(state)? {
        None => None,
        Some(StoredAssistant::Legacy(config)) => (!config.endpoint.trim().is_empty()
            && !config.model.trim().is_empty())
        .then_some(ModelTarget::Api {
            endpoint: config.endpoint,
            api_key: config.api_key,
            model: config.model,
        }),
        Some(StoredAssistant::Selection(selection)) => target_for(
            &load_connections(state)?,
            &selection.connection_id,
            &selection.model,
        ),
    };
    Ok(match (purpose, target) {
        (Purpose::Background, Some(ModelTarget::ChatGpt { .. })) => None,
        (_, target) => target,
    })
}

/// A client for the assistant's model for automatic work, through the
/// global proxy. `None` when there is none or it is the ChatGPT plan.
pub(crate) fn background_model(state: &AppState) -> Option<OpenAiCompatible> {
    let Ok(Some(ModelTarget::Api {
        endpoint,
        api_key,
        model,
    })) = assistant_target(state, Purpose::Background)
    else {
        return None;
    };
    let url = chat_completions_url(&endpoint).ok()?;
    let client = get_global_proxy_raw(&state.crypto, &state.store)
        .and_then(|proxy| TranslateService::http_client_with_proxy(proxy.as_ref()))
        .ok()?;
    Some(OpenAiCompatible {
        client,
        url,
        model,
        api_key,
        // A fresh instance is created for each background operation.
        session_id: new_id(),
    })
}

/// Fill a translation LLM config's connection in: an API connection gives
/// its endpoint and key, the ChatGPT plan gives `Err(Some(model))` for the
/// caller to run through `crate::chatgpt`.
pub(crate) fn resolve_translate_llm(
    state: &AppState,
    config: TranslateProviderConfig,
) -> CmdResult<Result<TranslateProviderConfig, String>> {
    let TranslateProviderConfig::LLM {
        model,
        mode,
        connection_id: Some(connection_id),
        ..
    } = config
    else {
        return Ok(Ok(config));
    };
    match target_for(&load_connections(state)?, &connection_id, &model) {
        Some(ModelTarget::Api {
            endpoint,
            api_key,
            model,
        }) => Ok(Ok(TranslateProviderConfig::LLM {
            endpoint,
            api_key,
            model,
            mode,
            connection_id: None,
        })),
        Some(ModelTarget::ChatGpt { model }) => Ok(Err(model)),
        None => Err(PebbleError::Translate(
            "The translation model's connection is gone or no model is chosen. Choose one in Settings → AI & Translation.".into(),
        )),
    }
}

/// Which connections the assistant and translation use.
fn usage(state: &AppState) -> CmdResult<(Option<String>, Option<String>)> {
    let assistant = match unless_unreadable(load_selection(state), "the assistant's model")? {
        Some(StoredAssistant::Selection(selection)) => Some(selection.connection_id),
        _ => None,
    };
    let translate = match unless_unreadable(load_translate(state), "the translation settings")? {
        Some((
            TranslateProviderConfig::LLM {
                connection_id: Some(id),
                ..
            },
            _,
        )) => Some(id),
        _ => None,
    };
    Ok((assistant, translate))
}

/// Stop every feature using a connection that is going away. Nothing is
/// switched to another (possibly paid) service: the assistant is left
/// without a model and translation without an engine until the user picks
/// one.
fn release(state: &AppState, connection_id: &str) -> CmdResult<()> {
    if let Some(StoredAssistant::Selection(selection)) =
        unless_unreadable(load_selection(state), "the assistant's model")?
    {
        if selection.connection_id == connection_id {
            crate::commands::agent_model::delete_selection(state)?;
        }
    }
    if let Some((
        TranslateProviderConfig::LLM {
            connection_id: Some(id),
            ..
        },
        _,
    )) = unless_unreadable(load_translate(state), "the translation settings")?
    {
        if id == connection_id {
            state.store.delete_translate_config()?;
        }
    }
    Ok(())
}

/// Remove a connection and stop the features that used it.
pub(crate) fn remove_connection(state: &AppState, connection_id: &str) -> CmdResult<()> {
    let _guard = write_lock();
    let mut connections = load_connections(state)?;
    connections.connections.retain(|c| c.id != connection_id);
    save_connections(state, &connections)?;
    release(state, connection_id)
}

// ---------------------------------------------------------------------------
// Backup (API connections only; ChatGPT tokens never leave this device).

/// The API connections and the assistant's choice, for the encrypted part of
/// a settings backup.
pub(crate) fn backup_parts(
    state: &AppState,
) -> CmdResult<(Vec<ModelConnection>, Option<AssistantSelection>)> {
    let connections: Vec<ModelConnection> = load_connections(state)?
        .connections
        .into_iter()
        .filter(|c| matches!(c.kind, ConnectionKind::OpenaiCompatible { .. }))
        .collect();
    let assistant = match unless_unreadable(load_selection(state), "the assistant's model")? {
        Some(StoredAssistant::Selection(selection))
            if connections.iter().any(|c| c.id == selection.connection_id) =>
        {
            Some(selection)
        }
        _ => None,
    };
    Ok((connections, assistant))
}

/// The connections after restoring `restored` from a backup: restored API
/// connections replace those with the same id, others are added, and the
/// ChatGPT connection of this device stays as it is.
pub(crate) fn merged_for_restore(
    state: &AppState,
    restored: Vec<ModelConnection>,
) -> CmdResult<Connections> {
    let mut connections = load_connections(state)?;
    for connection in restored {
        let ConnectionKind::OpenaiCompatible { endpoint, .. } = &connection.kind else {
            continue;
        };
        chat_completions_url(endpoint)?;
        match connections
            .connections
            .iter_mut()
            .find(|c| c.id == connection.id)
        {
            Some(existing) if matches!(existing.kind, ConnectionKind::Chatgpt) => {}
            Some(existing) => *existing = connection,
            None => connections.connections.push(connection),
        }
    }
    Ok(connections)
}

// ---------------------------------------------------------------------------
// Commands.

/// A ChatGPT plan connection's account, as the webview may see it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatGptAccountView {
    pub signed_in: bool,
    pub email: String,
    /// The user allowed Pebble to use their plan.
    pub plan_use: bool,
}

/// A connection as the webview may see it (no API key, no token).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionView {
    pub id: String,
    pub name: String,
    /// "openai_compatible" or "chatgpt".
    pub kind: &'static str,
    pub endpoint: String,
    pub has_api_key: bool,
    /// On this machine: mail never leaves the device.
    pub local: bool,
    /// "assistant" and/or "translate".
    pub used_by: Vec<&'static str>,
    pub chatgpt: Option<ChatGptAccountView>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionsView {
    pub connections: Vec<ConnectionView>,
    /// Show the one-time "You're using your ChatGPT plan" notice.
    pub chatgpt_welcome_pending: bool,
}

pub(crate) fn view_of(
    connection: &ModelConnection,
    usage: &(Option<String>, Option<String>),
    chatgpt: Option<&ChatGptAccountView>,
) -> ConnectionView {
    let mut used_by = Vec::new();
    if usage.0.as_deref() == Some(connection.id.as_str()) {
        used_by.push("assistant");
    }
    if usage.1.as_deref() == Some(connection.id.as_str()) {
        used_by.push("translate");
    }
    match &connection.kind {
        ConnectionKind::OpenaiCompatible { endpoint, api_key } => ConnectionView {
            id: connection.id.clone(),
            name: connection.name.clone(),
            kind: "openai_compatible",
            endpoint: endpoint.clone(),
            has_api_key: !api_key.is_empty(),
            local: is_local_endpoint(endpoint),
            used_by,
            chatgpt: None,
        },
        ConnectionKind::Chatgpt => ConnectionView {
            id: connection.id.clone(),
            name: connection.name.clone(),
            kind: "chatgpt",
            endpoint: String::new(),
            has_api_key: false,
            local: false,
            used_by,
            chatgpt: Some(chatgpt.cloned().unwrap_or(ChatGptAccountView {
                signed_in: false,
                email: String::new(),
                plan_use: false,
            })),
        },
    }
}

#[tauri::command]
pub async fn get_model_connections(state: State<'_, AppState>) -> CmdResult<ConnectionsView> {
    migrate(&state)?;
    let usage = usage(&state)?;
    let chatgpt = crate::chatgpt::auth::account_view(&state)?;
    let connections = load_connections(&state)?
        .connections
        .iter()
        .map(|c| view_of(c, &usage, chatgpt.as_ref()))
        .collect();
    Ok(ConnectionsView {
        connections,
        chatgpt_welcome_pending: crate::chatgpt::auth::welcome_pending(&state)?,
    })
}

/// Add (no `id`) or change an OpenAI-compatible connection. An empty
/// `api_key` keeps the saved key for the same server unless `clear_api_key`.
#[tauri::command]
pub async fn save_model_connection(
    state: State<'_, AppState>,
    id: Option<String>,
    name: String,
    endpoint: String,
    api_key: Option<String>,
    clear_api_key: Option<bool>,
) -> CmdResult<ConnectionView> {
    let endpoint = endpoint.trim().trim_end_matches('/').to_string();
    chat_completions_url(&endpoint)?;
    let _guard = write_lock();
    let mut connections = load_connections(&state)?;
    let saved = id.as_deref().and_then(|id| connections.get(id)).cloned();
    let saved_api = match saved.as_ref().map(|c| &c.kind) {
        Some(ConnectionKind::Chatgpt) => {
            return Err(PebbleError::Validation(
                "The ChatGPT connection has no endpoint to change".into(),
            ))
        }
        Some(ConnectionKind::OpenaiCompatible { endpoint, api_key }) => {
            Some((endpoint.clone(), api_key.clone()))
        }
        None if id.is_some() => {
            return Err(PebbleError::Validation("That connection is gone".into()))
        }
        None => None,
    };
    let api_key = merge_api_key(
        saved_api,
        &endpoint,
        api_key,
        clear_api_key.unwrap_or(false),
    );
    let name = match name.trim() {
        "" => default_name(&endpoint),
        name => name.chars().take(80).collect(),
    };
    let connection = ModelConnection {
        id: id.unwrap_or_else(new_id),
        name,
        kind: ConnectionKind::OpenaiCompatible { endpoint, api_key },
    };
    match connections
        .connections
        .iter_mut()
        .find(|c| c.id == connection.id)
    {
        Some(existing) => *existing = connection.clone(),
        None => connections.connections.push(connection.clone()),
    }
    save_connections(&state, &connections)?;
    drop(_guard);
    Ok(view_of(&connection, &usage(&state)?, None))
}

/// What removing a connection did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovedConnection {
    /// False when Pebble signed out of ChatGPT on this computer but OpenAI
    /// didn't confirm revoking its access: the user is asked to disconnect
    /// Pebble in ChatGPT's settings.
    pub revocation_confirmed: bool,
}

impl RemovedConnection {
    pub fn after(revocation: crate::chatgpt::auth::Revocation) -> Self {
        Self {
            revocation_confirmed: revocation != crate::chatgpt::auth::Revocation::Unconfirmed,
        }
    }
}

/// Remove a connection (signing out of ChatGPT for the ChatGPT one). The
/// features that used it stop; none is switched to another connection.
#[tauri::command]
pub async fn remove_model_connection(
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<RemovedConnection> {
    let revocation = if id == CHATGPT_CONNECTION_ID {
        crate::chatgpt::auth::sign_out(&state).await?
    } else {
        crate::chatgpt::auth::Revocation::NotNeeded
    };
    remove_connection(&state, &id)?;
    Ok(RemovedConnection::after(revocation))
}

/// A model a connection offers.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    /// Sent as `model`.
    pub id: String,
    pub label: String,
}

/// The `/models` URL next to an endpoint's Chat Completions URL.
fn models_url(endpoint: &str) -> CmdResult<String> {
    let chat = chat_completions_url(endpoint)?;
    Ok(format!(
        "{}/models",
        chat.trim_end_matches("/chat/completions")
    ))
}

/// Models from an OpenAI-compatible `/models` reply (`data[].id`).
pub(crate) fn parse_api_models(body: &serde_json::Value) -> Vec<ModelOption> {
    body.get("data")
        .and_then(|d| d.as_array())
        .map(|models| {
            models
                .iter()
                .filter_map(|m| m.get("id").and_then(|id| id.as_str()))
                .map(|id| ModelOption {
                    id: id.to_string(),
                    label: id.to_string(),
                })
                .collect()
        })
        .unwrap_or_default()
}

async fn api_models(
    state: &AppState,
    endpoint: &str,
    api_key: &str,
) -> CmdResult<Vec<ModelOption>> {
    let url = models_url(endpoint)?;
    let proxy = get_global_proxy_raw(&state.crypto, &state.store)?;
    let client = TranslateService::http_client_with_proxy(proxy.as_ref())?;
    let mut request = client.get(&url).timeout(Duration::from_secs(20));
    if !api_key.is_empty() {
        request = request.bearer_auth(api_key);
    }
    let response = request
        .send()
        .await
        .map_err(|e| PebbleError::Network(crate::commands::agent_model::network_error(e)))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(PebbleError::Network(format!(
            "HTTP {status}: {}",
            body.chars().take(200).collect::<String>()
        )));
    }
    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| PebbleError::Network(format!("Unreadable model list: {}", e.without_url())))?;
    Ok(parse_api_models(&body))
}

/// The models a connection offers, for the model pickers. Errors mean
/// "type the model name".
#[tauri::command]
pub async fn list_connection_models(
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<Vec<ModelOption>> {
    let connections = load_connections(&state)?;
    match connections.get(&id).map(|c| &c.kind) {
        Some(ConnectionKind::OpenaiCompatible { endpoint, api_key }) => {
            api_models(&state, endpoint, api_key).await
        }
        Some(ConnectionKind::Chatgpt) => crate::chatgpt::auth::list_models(&state)
            .await
            .map_err(PebbleError::from),
        None => Err(PebbleError::Validation("That connection is gone".into())),
    }
}

/// Check a connection by asking for its models: the saved one (`id`), or
/// the endpoint and key being typed (an empty key uses the saved one for
/// the same server).
#[tauri::command]
pub async fn test_model_connection(
    state: State<'_, AppState>,
    id: Option<String>,
    endpoint: Option<String>,
    api_key: Option<String>,
) -> CmdResult<AgentModelTest> {
    let connections = load_connections(&state)?;
    let saved = id.as_deref().and_then(|id| connections.get(id)).cloned();
    let started = Instant::now();
    let result = match (saved.as_ref().map(|c| &c.kind), endpoint) {
        (Some(ConnectionKind::Chatgpt), _) => crate::chatgpt::auth::list_models(&state)
            .await
            .map_err(PebbleError::from),
        (saved_kind, Some(endpoint)) if !endpoint.trim().is_empty() => {
            let saved_api = match saved_kind {
                Some(ConnectionKind::OpenaiCompatible { endpoint, api_key }) => {
                    Some((endpoint.clone(), api_key.clone()))
                }
                _ => None,
            };
            let key = merge_api_key(saved_api, endpoint.trim(), api_key, false);
            api_models(&state, endpoint.trim(), &key).await
        }
        (Some(ConnectionKind::OpenaiCompatible { endpoint, api_key }), _) => {
            api_models(&state, endpoint, api_key).await
        }
        (None, _) => Err(PebbleError::Validation("Enter the endpoint".into())),
    };
    let latency_ms = started.elapsed().as_millis() as u64;
    Ok(match result {
        Ok(_) => AgentModelTest {
            ok: true,
            latency_ms,
            message: String::new(),
        },
        Err(error) => AgentModelTest {
            ok: false,
            latency_ms,
            message: error_text(error),
        },
    })
}

/// An error's message without the variant prefix.
pub(crate) fn error_text(error: PebbleError) -> String {
    match error {
        PebbleError::Network(m)
        | PebbleError::Validation(m)
        | PebbleError::Translate(m)
        | PebbleError::Internal(m) => m,
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::agent_model::AgentModelConfig;
    use pebble_translate::types::LLMMode;

    fn test_state() -> AppState {
        let (snooze_stop_tx, _snooze_stop_rx) = std::sync::mpsc::channel();
        AppState::new(
            pebble_store::Store::open_in_memory().unwrap(),
            pebble_search::TantivySearch::open_in_memory().unwrap(),
            pebble_crypto::CryptoService::from_key([47; 32]),
            snooze_stop_tx,
            std::env::temp_dir().join("pebble-model-connections-test"),
        )
    }

    fn store_legacy_assistant(state: &AppState, endpoint: &str, key: &str, model: &str) {
        let bytes = serde_json::to_vec(&AgentModelConfig {
            endpoint: endpoint.into(),
            model: model.into(),
            api_key: key.into(),
        })
        .unwrap();
        store_secure_user_data(&state.crypto, &state.store, "agent_model", &bytes).unwrap();
    }

    #[test]
    fn background_operations_do_not_share_a_session() {
        let state = test_state();
        store_legacy_assistant(&state, "https://opencode.ai/zen/go/v1", "secret", "m");
        let first = background_model(&state).unwrap();
        let second = background_model(&state).unwrap();
        assert!(!first.session_id.is_empty());
        assert_ne!(first.session_id, second.session_id);
        assert!(state
            .store
            .get_secure_user_data(pebble_store::agent_chat::MODEL_SESSION_KEY)
            .unwrap()
            .is_none());
    }

    fn store_translate(state: &AppState, config: &TranslateProviderConfig, is_enabled: bool) {
        save_translate(state, config, is_enabled).unwrap();
    }

    fn legacy_llm(endpoint: &str, key: &str, model: &str) -> TranslateProviderConfig {
        TranslateProviderConfig::LLM {
            endpoint: endpoint.into(),
            api_key: key.into(),
            model: model.into(),
            mode: LLMMode::Completions,
            connection_id: None,
        }
    }

    fn selection(state: &AppState) -> AssistantSelection {
        match load_selection(state).unwrap() {
            Some(StoredAssistant::Selection(selection)) => selection,
            other => panic!("not migrated: {other:?}"),
        }
    }

    fn translate_connection(state: &AppState) -> (String, String, bool) {
        match load_translate(state).unwrap() {
            Some((
                TranslateProviderConfig::LLM {
                    connection_id: Some(id),
                    model,
                    endpoint,
                    api_key,
                    ..
                },
                enabled,
            )) => {
                assert!(
                    endpoint.is_empty() && api_key.is_empty(),
                    "no key left in the translate config"
                );
                (id, model, enabled)
            }
            other => panic!("not migrated: {other:?}"),
        }
    }

    #[test]
    fn one_service_used_by_both_becomes_one_shared_connection() {
        let state = test_state();
        store_legacy_assistant(&state, "https://api.openai.com", "sk-1", "gpt-4o-mini");
        store_translate(
            &state,
            &legacy_llm("https://api.openai.com/v1", "sk-1", "gpt-4.1-nano"),
            true,
        );

        migrate(&state).unwrap();
        migrate(&state).unwrap(); // idempotent

        let connections = load_connections(&state).unwrap().connections;
        assert_eq!(connections.len(), 1);
        let assistant = selection(&state);
        let (translate_id, translate_model, enabled) = translate_connection(&state);
        assert_eq!(assistant.connection_id, connections[0].id);
        assert_eq!(translate_id, connections[0].id);
        assert_eq!(assistant.model, "gpt-4o-mini", "each keeps its own model");
        assert_eq!(translate_model, "gpt-4.1-nano");
        assert!(enabled);
        assert_eq!(
            assistant_target(&state, Purpose::Chat).unwrap(),
            Some(ModelTarget::Api {
                endpoint: "https://api.openai.com".into(),
                api_key: "sk-1".into(),
                model: "gpt-4o-mini".into()
            }),
            "the same service, never another one"
        );
    }

    #[test]
    fn two_different_services_stay_two_connections() {
        let state = test_state();
        store_legacy_assistant(&state, "http://localhost:11434", "", "qwen2.5:7b");
        store_translate(
            &state,
            &legacy_llm("https://api.deepseek.com", "sk-d", "deepseek-chat"),
            false,
        );

        migrate(&state).unwrap();

        let connections = load_connections(&state).unwrap();
        assert_eq!(connections.connections.len(), 2);
        let assistant = selection(&state);
        let (translate_id, _, enabled) = translate_connection(&state);
        assert_ne!(assistant.connection_id, translate_id);
        assert!(!enabled, "a disabled translation stays disabled");
        let resolved = resolve_translate_llm(&state, load_translate(&state).unwrap().unwrap().0)
            .unwrap()
            .unwrap();
        match resolved {
            TranslateProviderConfig::LLM {
                endpoint,
                api_key,
                model,
                connection_id,
                ..
            } => {
                assert_eq!(
                    (endpoint.as_str(), api_key.as_str(), model.as_str()),
                    ("https://api.deepseek.com", "sk-d", "deepseek-chat")
                );
                assert!(connection_id.is_none());
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn resolvers_read_the_old_shape_before_migration() {
        let state = test_state();
        store_legacy_assistant(&state, "https://api.openai.com", "sk-1", "gpt-4o-mini");
        assert!(matches!(
            assistant_target(&state, Purpose::Background).unwrap(),
            Some(ModelTarget::Api { .. })
        ));
    }

    #[test]
    fn the_chatgpt_plan_is_never_used_for_background_work() {
        let state = test_state();
        ensure_chatgpt_connection(&state).unwrap();
        save_selection(
            &state,
            &AssistantSelection {
                connection_id: CHATGPT_CONNECTION_ID.into(),
                model: "gpt-6.1-sol".into(),
            },
        )
        .unwrap();
        assert_eq!(
            assistant_target(&state, Purpose::Chat).unwrap(),
            Some(ModelTarget::ChatGpt {
                model: "gpt-6.1-sol".into()
            })
        );
        assert_eq!(assistant_target(&state, Purpose::Background).unwrap(), None);
        assert!(background_model(&state).is_none());
    }

    #[test]
    fn removing_a_connection_stops_its_features_without_switching() {
        let state = test_state();
        store_legacy_assistant(&state, "https://api.openai.com", "sk-1", "gpt-4o-mini");
        store_translate(
            &state,
            &legacy_llm("https://api.openai.com", "sk-1", "gpt-4.1-nano"),
            true,
        );
        migrate(&state).unwrap();
        let id = selection(&state).connection_id;
        // Another connection that must not be picked up.
        {
            let mut connections = load_connections(&state).unwrap();
            connections.find_or_add_api("https://api.deepseek.com", "sk-d");
            save_connections(&state, &connections).unwrap();
        }

        remove_connection(&state, &id).unwrap();

        assert_eq!(load_connections(&state).unwrap().connections.len(), 1);
        assert_eq!(assistant_target(&state, Purpose::Chat).unwrap(), None);
        assert!(
            load_translate(&state).unwrap().is_none(),
            "translation has no engine until one is chosen"
        );
    }

    #[test]
    fn backups_carry_api_connections_but_never_chatgpt() {
        let state = test_state();
        store_legacy_assistant(&state, "https://api.openai.com", "sk-1", "gpt-4o-mini");
        migrate(&state).unwrap();
        ensure_chatgpt_connection(&state).unwrap();

        let (connections, assistant) = backup_parts(&state).unwrap();
        assert_eq!(connections.len(), 1);
        assert!(matches!(
            connections[0].kind,
            ConnectionKind::OpenaiCompatible { .. }
        ));
        assert_eq!(assistant.unwrap().connection_id, connections[0].id);

        let mut restored = connections.clone();
        restored.push(ModelConnection {
            id: CHATGPT_CONNECTION_ID.into(),
            name: "imposter".into(),
            kind: ConnectionKind::OpenaiCompatible {
                endpoint: "https://evil.example".into(),
                api_key: "x".into(),
            },
        });
        let merged = merged_for_restore(&state, restored).unwrap();
        assert_eq!(merged.connections.len(), 2);
        assert!(
            matches!(
                merged.get(CHATGPT_CONNECTION_ID).unwrap().kind,
                ConnectionKind::Chatgpt
            ),
            "this device's ChatGPT connection is kept"
        );
    }

    /// The key in the system credential store changed (another computer or
    /// user, a reinstalled system) while the data folder was kept: none of
    /// the saved model settings can be decrypted. The AI area, translation
    /// settings, backups and restoring a backup must still work, as they
    /// did in 0.3.0, and saving replaces what can't be read.
    #[test]
    fn settings_that_cant_be_decrypted_count_as_none() {
        let state = test_state();
        let other_key = pebble_crypto::CryptoService::from_key([3; 32]);
        let saved = serde_json::to_vec(&Connections {
            connections: vec![api("old", "https://api.example.com/v1", "k")],
        })
        .unwrap();
        store_secure_user_data(&other_key, &state.store, CONNECTIONS_KEY, &saved).unwrap();
        let legacy = serde_json::to_vec(&AgentModelConfig {
            endpoint: "https://api.example.com/v1".into(),
            model: "m".into(),
            api_key: "k".into(),
        })
        .unwrap();
        store_secure_user_data(&other_key, &state.store, "agent_model", &legacy).unwrap();
        let translate =
            serde_json::to_string(&legacy_llm("https://api.example.com/v1", "k", "m")).unwrap();
        let now = pebble_core::now_timestamp();
        state
            .store
            .save_translate_config(&pebble_core::TranslateConfig {
                id: crate::commands::encrypted_store::ACTIVE_TRANSLATE_CONFIG_ID.to_string(),
                provider_type: "llm".to_string(),
                config: crate::commands::translate::encrypt_config(
                    &AppState::new(
                        pebble_store::Store::open_in_memory().unwrap(),
                        pebble_search::TantivySearch::open_in_memory().unwrap(),
                        pebble_crypto::CryptoService::from_key([3; 32]),
                        std::sync::mpsc::channel().0,
                        std::env::temp_dir().join("pebble-model-connections-other-key"),
                    ),
                    &translate,
                )
                .unwrap(),
                is_enabled: true,
                created_at: now,
                updated_at: now,
            })
            .unwrap();

        migrate(&state).expect("migration skips what it can't read");
        assert!(load_connections(&state).unwrap().connections.is_empty());
        assert_eq!(usage(&state).unwrap(), (None, None));
        let (connections, assistant) = backup_parts(&state).expect("a backup can be made");
        assert!(connections.is_empty() && assistant.is_none());
        let merged =
            merged_for_restore(&state, vec![api("new", "https://api.example.com/v1", "k")])
                .expect("a backup can be restored");
        assert_eq!(merged.connections.len(), 1);
        save_connections(&state, &merged).unwrap();
        assert_eq!(load_connections(&state).unwrap().connections[0].id, "new");
    }

    fn api(id: &str, endpoint: &str, key: &str) -> ModelConnection {
        ModelConnection {
            id: id.into(),
            name: default_name(endpoint),
            kind: ConnectionKind::OpenaiCompatible {
                endpoint: endpoint.into(),
                api_key: key.into(),
            },
        }
    }

    #[test]
    fn connections_round_trip_with_their_kind() {
        let connections = Connections {
            connections: vec![
                api("a", "https://api.openai.com", "sk-1"),
                ModelConnection {
                    id: CHATGPT_CONNECTION_ID.into(),
                    name: "ChatGPT".into(),
                    kind: ConnectionKind::Chatgpt,
                },
            ],
        };
        let json = serde_json::to_value(&connections).unwrap();
        assert_eq!(json["connections"][0]["kind"], "openai_compatible");
        assert_eq!(json["connections"][1]["kind"], "chatgpt");
        assert!(json["connections"][1].get("api_key").is_none());
        let back: Connections = serde_json::from_value(json).unwrap();
        assert_eq!(back, connections);
    }

    #[test]
    fn the_same_service_and_key_share_one_connection() {
        let mut connections = Connections::default();
        let a = connections.find_or_add_api("https://api.openai.com", "sk-1");
        assert_eq!(
            connections.find_or_add_api("https://api.openai.com/v1/", "sk-1"),
            a,
            "same API, written differently"
        );
        assert_ne!(
            connections.find_or_add_api("https://api.openai.com", "sk-2"),
            a,
            "another key is another connection"
        );
        assert_ne!(
            connections.find_or_add_api("https://api.deepseek.com", "sk-1"),
            a
        );
        assert_eq!(connections.connections.len(), 3);
        assert_eq!(connections.connections[0].name, "api.openai.com");
        assert_eq!(default_name("http://localhost:11434"), "localhost:11434");
    }

    #[test]
    fn selections_resolve_through_their_connection() {
        let connections = Connections {
            connections: vec![
                api("a", "https://api.openai.com", "sk-1"),
                ModelConnection {
                    id: CHATGPT_CONNECTION_ID.into(),
                    name: "ChatGPT".into(),
                    kind: ConnectionKind::Chatgpt,
                },
            ],
        };
        assert_eq!(
            target_for(&connections, "a", "gpt-4o-mini"),
            Some(ModelTarget::Api {
                endpoint: "https://api.openai.com".into(),
                api_key: "sk-1".into(),
                model: "gpt-4o-mini".into()
            })
        );
        assert_eq!(
            target_for(&connections, CHATGPT_CONNECTION_ID, "gpt-6.1-sol"),
            Some(ModelTarget::ChatGpt {
                model: "gpt-6.1-sol".into()
            })
        );
        assert_eq!(target_for(&connections, "gone", "m"), None);
        assert_eq!(target_for(&connections, "a", " "), None);
    }

    #[test]
    fn views_never_carry_keys_and_say_who_uses_them() {
        let usage = (Some("a".to_string()), Some("a".to_string()));
        let view = view_of(
            &api("a", "http://localhost:11434", "sk-secret"),
            &usage,
            None,
        );
        assert!(view.has_api_key && view.local);
        assert_eq!(view.used_by, vec!["assistant", "translate"]);
        assert!(!serde_json::to_string(&view).unwrap().contains("sk-secret"));
    }

    #[test]
    fn model_lists_are_read_from_openai_compatible_replies() {
        let body = serde_json::json!({"object":"list","data":[{"id":"gpt-4o-mini"},{"id":"o4-mini"},{"x":1}]});
        let models = parse_api_models(&body);
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["gpt-4o-mini", "o4-mini"]
        );
        assert_eq!(
            models_url("https://openrouter.ai/api/v1").unwrap(),
            "https://openrouter.ai/api/v1/models"
        );
        assert_eq!(
            models_url("http://localhost:11434").unwrap(),
            "http://localhost:11434/v1/models"
        );
    }
}
