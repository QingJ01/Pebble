//! Sign in with ChatGPT (#155): the open-source app flow of
//! <https://developers.openai.com/siwc/token-sharing-open-source>.
//!
//! - OAuth authorization code with PKCE (S256) in the system browser, back
//!   to a loopback listener on `127.0.0.1` (never `localhost`). The first
//!   sign-in registers Pebble with `client_id=dynamic_agent_client`; the
//!   callback returns the issued `client_id`, which later sign-ins reuse.
//! - The ID token comes straight from the token endpoint over TLS, so its
//!   issuer is vouched for by TLS (OpenID Connect Core §3.1.3.7, item 6); its
//!   audience, expiry and nonce are still checked.
//! - Plan use needs the `chatgpt.tokens.use.direct` scope; a sign-in without
//!   it is kept but never used for requests.
//! - Tokens are stored encrypted in `secure_user_data` on this device only:
//!   never in backups or cloud sync, never sent to the webview or logged.
//!   Access tokens last an hour; refresh tokens rotate on every refresh, so
//!   refreshes are serialised and each replacement is stored.
//! - Pebble never reads another app's (e.g. Codex's) sign-in files.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::{info, warn};

use super::ChatGptError;
use crate::commands::encrypted_store::{load_secure_user_data, store_secure_user_data};
use crate::commands::model_connections::{
    ensure_chatgpt_connection, ChatGptAccountView, ModelOption,
};
use crate::commands::network::get_global_proxy_raw;
use crate::state::AppState;
use pebble_core::{now_timestamp, PebbleError};
use pebble_translate::TranslateService;

pub const ISSUER: &str = "https://auth.openai.com";
const AUTHORIZE_URL: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN_URL: &str = "https://auth.openai.com/api/accounts/oauth/token";
const DISCOVERY_URL: &str = "https://auth.openai.com/.well-known/openid-configuration";
/// The API the plan is used through; also the OAuth `resource`.
pub const API_BASE: &str = "https://api.openai.com/v1";
const SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
pub const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
const REGISTRATION_CLIENT_ID: &str = "dynamic_agent_client";
const AGENT_NAME: &str = "Pebble";
const CALLBACK_PATH: &str = "/auth/callback";
/// The port of OpenAI's example; any free port works when it is taken.
const PREFERRED_PORT: u16 = 1455;
/// Where the user sees and manages their plan's usage.
pub const USAGE_URL: &str = "https://chatgpt.com/settings/usage";

const REGISTRATION_KEY: &str = "chatgpt.registration";
const SESSION_KEY: &str = "chatgpt.session";
/// Refresh this long before the access token expires.
const REFRESH_MARGIN_SECS: i64 = 120;
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

/// Kept across sign-outs: this host's id and the client id OpenAI issued
/// for it, with the account it was issued for.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Registration {
    /// `urn:uuid:…`, chosen once before the first sign-in. Not a secret.
    ext_agent_host_id: String,
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    subject: Option<String>,
    #[serde(default)]
    email: Option<String>,
    /// The one-time "You're using your ChatGPT plan" notice was seen.
    #[serde(default)]
    welcome_seen: bool,
}

/// A signed-in account's tokens.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Session {
    client_id: String,
    subject: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    id_token: String,
    access_token: String,
    refresh_token: String,
    /// Unix seconds.
    expires_at: i64,
    #[serde(default)]
    earliest_refresh_at: Option<i64>,
    #[serde(default)]
    scopes: Vec<String>,
    saved_at: i64,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("subject", &self.subject)
            .field("expires_at", &self.expires_at)
            .field("scopes", &self.scopes)
            .finish_non_exhaustive()
    }
}

impl Session {
    fn plan_use(&self) -> bool {
        self.scopes.iter().any(|scope| scope == PLAN_SCOPE)
    }
}

fn load<T: for<'de> Deserialize<'de>>(
    state: &AppState,
    key: &str,
) -> Result<Option<T>, PebbleError> {
    Ok(load_secure_user_data(&state.crypto, &state.store, key)?
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()))
}

fn save<T: Serialize>(state: &AppState, key: &str, value: &T) -> Result<(), PebbleError> {
    let bytes = serde_json::to_vec(value).map_err(|e| PebbleError::Internal(e.to_string()))?;
    store_secure_user_data(&state.crypto, &state.store, key, &bytes)
}

fn load_registration(state: &AppState) -> Result<Option<Registration>, PebbleError> {
    load(state, REGISTRATION_KEY)
}

pub(crate) fn load_session(state: &AppState) -> Result<Option<Session>, PebbleError> {
    load(state, SESSION_KEY)
}

fn clear_session(state: &AppState) -> Result<(), PebbleError> {
    state.store.delete_secure_user_data(SESSION_KEY)
}

/// The signed-in account for the settings; `None` before any sign-in.
pub fn account_view(state: &AppState) -> Result<Option<ChatGptAccountView>, PebbleError> {
    if let Some(session) = load_session(state)? {
        return Ok(Some(ChatGptAccountView {
            signed_in: true,
            email: session.email.clone(),
            plan_use: session.plan_use(),
        }));
    }
    Ok(load_registration(state)?
        .and_then(|r| r.email)
        .map(|email| ChatGptAccountView {
            signed_in: false,
            email,
            plan_use: false,
        }))
}

pub fn welcome_pending(state: &AppState) -> Result<bool, PebbleError> {
    let signed_in_with_plan = load_session(state)?.is_some_and(|s| s.plan_use());
    Ok(signed_in_with_plan && !load_registration(state)?.is_some_and(|r| r.welcome_seen))
}

pub fn ack_welcome(state: &AppState) -> Result<(), PebbleError> {
    let Some(mut registration) = load_registration(state)? else {
        return Ok(());
    };
    registration.welcome_seen = true;
    save(state, REGISTRATION_KEY, &registration)
}

pub(crate) fn http_client(state: &AppState) -> Result<reqwest::Client, ChatGptError> {
    let proxy = get_global_proxy_raw(&state.crypto, &state.store)
        .map_err(|e| ChatGptError::Network(e.to_string()))?;
    TranslateService::http_client_with_proxy(proxy.as_ref())
        .map_err(|e| ChatGptError::Network(e.to_string()))
}

fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf)
}

/// `(verifier, challenge)` for PKCE S256.
fn pkce_pair() -> (String, String) {
    let verifier = random_token(48);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

pub(crate) struct AuthorizeRequest<'a> {
    pub client_id: Option<&'a str>,
    pub host_id: &'a str,
    pub redirect_uri: &'a str,
    pub state: &'a str,
    pub nonce: &'a str,
    pub challenge: &'a str,
    pub login_hint: Option<&'a str>,
    pub id_token_hint: Option<&'a str>,
}

/// The authorization URL: a registration (no client id yet) or a returning
/// sign-in with the issued client id.
pub(crate) fn authorize_url(request: &AuthorizeRequest<'_>) -> String {
    let mut url = url::Url::parse(AUTHORIZE_URL).expect("valid authorize URL");
    {
        let mut query = url.query_pairs_mut();
        match request.client_id {
            Some(client_id) => {
                query.append_pair("client_id", client_id);
            }
            None => {
                query.append_pair("client_id", REGISTRATION_CLIENT_ID);
                query.append_pair("agent_name_hint", AGENT_NAME);
            }
        }
        query
            .append_pair("ext_agent_host_id", request.host_id)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", request.redirect_uri)
            .append_pair("scope", SCOPES)
            .append_pair("resource", API_BASE)
            .append_pair("state", request.state)
            .append_pair("nonce", request.nonce)
            .append_pair("code_challenge", request.challenge)
            .append_pair("code_challenge_method", "S256");
        if request.client_id.is_some() {
            if let Some(hint) = request.id_token_hint.filter(|h| !h.is_empty()) {
                query.append_pair("id_token_hint", hint);
            }
            if let Some(hint) = request.login_hint.filter(|h| !h.is_empty()) {
                query.append_pair("login_hint", hint);
            }
        }
    }
    url.to_string()
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    id_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    earliest_refresh_at: Option<serde_json::Value>,
}

/// Unix seconds from a number (seconds or milliseconds) or an RFC 3339 time.
fn timestamp_of(value: &serde_json::Value) -> Option<i64> {
    match value {
        serde_json::Value::Number(n) => {
            n.as_i64()
                .map(|t| if t > 100_000_000_000 { t / 1000 } else { t })
        }
        serde_json::Value::String(s) => chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|t| t.timestamp()),
        _ => None,
    }
}

/// The checked claims of an ID token.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct IdClaims {
    pub subject: String,
    pub email: String,
}

/// Check an ID token from the token endpoint: issuer, audience (the issued
/// client id), expiry and the nonce of this attempt.
pub(crate) fn check_id_token(
    id_token: &str,
    client_id: &str,
    nonce: &str,
    now: i64,
) -> Result<IdClaims, ChatGptError> {
    let invalid =
        |why: &str| ChatGptError::Network(format!("OpenAI's sign-in reply was not valid ({why})"));
    let payload = id_token.split('.').nth(1).ok_or_else(|| invalid("token"))?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .map_err(|_| invalid("token"))?;
    let claims: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| invalid("token"))?;
    let text = |name: &str| {
        claims
            .get(name)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
    };
    if text("iss").trim_end_matches('/') != ISSUER {
        return Err(invalid("issuer"));
    }
    let audience_ok = match claims.get("aud") {
        Some(serde_json::Value::String(aud)) => aud == client_id,
        Some(serde_json::Value::Array(auds)) => auds.iter().any(|a| a.as_str() == Some(client_id)),
        _ => false,
    };
    if !audience_ok {
        return Err(invalid("audience"));
    }
    if claims.get("exp").and_then(|v| v.as_i64()).unwrap_or(0) + 60 < now {
        return Err(invalid("expired"));
    }
    if text("nonce") != nonce {
        return Err(invalid("nonce"));
    }
    let subject = text("sub").to_string();
    if subject.is_empty() {
        return Err(invalid("subject"));
    }
    Ok(IdClaims {
        subject,
        email: text("email").to_string(),
    })
}

/// The OAuth error code of a token endpoint reply (`{"error":"…"}` or
/// `{"error":{"code":"…"}}`).
fn oauth_error_code(body: &str) -> Option<String> {
    let json: serde_json::Value = serde_json::from_str(body).ok()?;
    match json.get("error")? {
        serde_json::Value::String(code) => Some(code.clone()),
        other => other
            .get("code")
            .and_then(|c| c.as_str())
            .map(str::to_string),
    }
}

/// Refresh errors after which only a new sign-in helps.
fn refresh_is_terminal(code: &str) -> bool {
    matches!(
        code,
        "invalid_grant"
            | "invalid_refresh_token"
            | "token_expired"
            | "refresh_token_expired"
            | "refresh_token_invalidated"
            | "refresh_token_reused"
            | "invalid_client"
    )
}

async fn post_token_form(
    client: &reqwest::Client,
    form: &[(&str, &str)],
) -> Result<TokenResponse, (Option<String>, String)> {
    let response = client
        .post(TOKEN_URL)
        .timeout(HTTP_TIMEOUT)
        .form(form)
        .send()
        .await
        .map_err(|e| (None, e.without_url().to_string()))?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err((oauth_error_code(&body), format!("HTTP {status}")));
    }
    serde_json::from_str(&body).map_err(|_| (None, "unreadable reply".to_string()))
}

/// Cancels a sign-in that is waiting for the browser.
fn sign_in_cancel() -> &'static Mutex<Option<Arc<tokio::sync::Notify>>> {
    static CANCEL: OnceLock<Mutex<Option<Arc<tokio::sync::Notify>>>> = OnceLock::new();
    CANCEL.get_or_init(Default::default)
}

pub fn cancel_sign_in() {
    if let Some(notify) = sign_in_cancel()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
    {
        notify.notify_one();
    }
}

/// Serialises refreshes (the refresh token rotates) and sign-out.
fn token_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(Default::default)
}

/// Sign in in the system browser and store the tokens. `new_account`
/// registers again instead of reusing the client id issued for the account
/// signed in before (to link another ChatGPT account).
pub async fn sign_in(state: &AppState, new_account: bool) -> Result<(), ChatGptError> {
    // A new attempt replaces one still waiting for the browser.
    cancel_sign_in();
    let cancel = Arc::new(tokio::sync::Notify::new());
    *sign_in_cancel().lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::clone(&cancel));

    let mut registration = load_registration(state)?.unwrap_or_default();
    if registration.ext_agent_host_id.is_empty() {
        registration.ext_agent_host_id = format!("urn:uuid:{}", pebble_core::new_id());
        save(state, REGISTRATION_KEY, &registration)?;
    }
    if new_account {
        registration.client_id = None;
        registration.subject = None;
        registration.email = None;
    }
    let returning_client = registration.client_id.clone();
    let previous_session = load_session(state)?;

    let bound = match pebble_oauth::redirect::bind_redirect_listener(PREFERRED_PORT).await {
        Ok(bound) => bound,
        Err(_) => pebble_oauth::redirect::bind_redirect_listener(0)
            .await
            .map_err(|e| ChatGptError::Network(format!("Couldn't start the sign-in: {e}")))?,
    };
    let redirect_uri = format!("http://127.0.0.1:{}{CALLBACK_PATH}", bound.port);
    let oauth_state = random_token(32);
    let nonce = random_token(32);
    let (verifier, challenge) = pkce_pair();
    let id_token_hint = previous_session
        .as_ref()
        .filter(|s| Some(&s.client_id) == returning_client.as_ref())
        .map(|s| s.id_token.clone());
    let url = authorize_url(&AuthorizeRequest {
        client_id: returning_client.as_deref(),
        host_id: &registration.ext_agent_host_id,
        redirect_uri: &redirect_uri,
        state: &oauth_state,
        nonce: &nonce,
        challenge: &challenge,
        login_hint: registration.email.as_deref(),
        id_token_hint: id_token_hint.as_deref(),
    });
    opener::open(&url)
        .map_err(|e| ChatGptError::Network(format!("Couldn't open the browser: {e}")))?;

    let redirect = tokio::select! {
        redirect = bound.wait_on_path(&oauth_state, CALLBACK_PATH) => redirect,
        _ = cancel.notified() => return Err(ChatGptError::Cancelled),
    };
    sign_in_cancel()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take();
    let redirect = redirect.map_err(|e| {
        if e.to_string().contains("access_denied") {
            ChatGptError::Declined
        } else {
            ChatGptError::Network(format!("The sign-in didn't finish: {e}"))
        }
    })?;

    let client_id = match (&returning_client, redirect.param("client_id")) {
        (None, Some(issued)) if !issued.is_empty() => issued.to_string(),
        (None, _) => {
            return Err(ChatGptError::Network(
                "OpenAI didn't finish registering Pebble. Try again.".into(),
            ))
        }
        (Some(saved), Some(issued)) if !issued.is_empty() && issued != saved => {
            return Err(ChatGptError::Network(
                "OpenAI returned another client id than the one Pebble registered. Try again."
                    .into(),
            ))
        }
        (Some(saved), _) => saved.clone(),
    };
    // Kept before the exchange: a failed exchange is retried with this id.
    if returning_client.is_none() {
        registration.client_id = Some(client_id.clone());
        save(state, REGISTRATION_KEY, &registration)?;
    }

    let client = http_client(state)?;
    let tokens = post_token_form(
        &client,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &client_id),
            ("code", &redirect.code),
            ("code_verifier", &verifier),
            ("redirect_uri", &redirect_uri),
            ("resource", API_BASE),
        ],
    )
    .await
    .map_err(|(code, detail)| {
        ChatGptError::Network(format!(
            "OpenAI didn't accept the sign-in ({}). Try again.",
            code.unwrap_or(detail)
        ))
    })?;

    let now = now_timestamp();
    let id_token = tokens.id_token.clone().unwrap_or_default();
    let claims = check_id_token(&id_token, &client_id, &nonce, now)?;
    if returning_client.is_some() {
        if let Some(expected) = registration.subject.as_deref() {
            if expected != claims.subject {
                return Err(ChatGptError::OtherAccount(
                    registration.email.clone().unwrap_or_default(),
                ));
            }
        }
    }
    let refresh_token = tokens.refresh_token.clone().ok_or_else(|| {
        ChatGptError::Network("OpenAI's sign-in reply had no refresh token".into())
    })?;
    let scopes: Vec<String> = tokens
        .scope
        .as_deref()
        .or(redirect.param("scope"))
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let session = Session {
        client_id: client_id.clone(),
        subject: claims.subject.clone(),
        email: claims.email.clone(),
        id_token,
        access_token: tokens.access_token,
        refresh_token,
        expires_at: now + tokens.expires_in.unwrap_or(3600),
        earliest_refresh_at: tokens.earliest_refresh_at.as_ref().and_then(timestamp_of),
        scopes,
        saved_at: now,
    };
    {
        let _guard = token_lock().lock().await;
        save(state, SESSION_KEY, &session)?;
    }
    registration.client_id = Some(client_id);
    registration.subject = Some(claims.subject);
    registration.email = Some(claims.email);
    save(state, REGISTRATION_KEY, &registration)?;
    ensure_chatgpt_connection(state)?;
    info!(plan_use = session.plan_use(), "Signed in with ChatGPT");
    Ok(())
}

/// A current access token for plan use, refreshed when it is about to
/// expire.
pub async fn access_token(state: &AppState) -> Result<String, ChatGptError> {
    let _guard = token_lock().lock().await;
    let session = load_session(state)?.ok_or(ChatGptError::NotSignedIn)?;
    if !session.plan_use() {
        return Err(ChatGptError::PlanNotAllowed);
    }
    let now = now_timestamp();
    let fresh = session.expires_at - REFRESH_MARGIN_SECS > now;
    let too_early =
        session.earliest_refresh_at.is_some_and(|t| t > now) && session.expires_at > now;
    if fresh || too_early {
        return Ok(session.access_token);
    }
    refresh(state, session).await
}

async fn refresh(state: &AppState, session: Session) -> Result<String, ChatGptError> {
    let client = http_client(state)?;
    let reply = post_token_form(
        &client,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", &session.client_id),
            ("refresh_token", &session.refresh_token),
            ("resource", API_BASE),
        ],
    )
    .await;
    let tokens = match reply {
        Ok(tokens) => tokens,
        Err((Some(code), _)) if refresh_is_terminal(&code) => {
            warn!("ChatGPT refresh was refused ({code}); signing out locally");
            clear_session(state)?;
            if code == "invalid_client" {
                if let Some(mut registration) = load_registration(state)? {
                    registration.client_id = None;
                    save(state, REGISTRATION_KEY, &registration)?;
                }
            }
            return Err(ChatGptError::SignInAgain);
        }
        Err((code, detail)) => {
            return Err(ChatGptError::Network(format!(
                "Couldn't renew the ChatGPT sign-in ({})",
                code.unwrap_or(detail)
            )))
        }
    };
    let now = now_timestamp();
    let mut updated = session;
    updated.access_token = tokens.access_token;
    if let Some(refresh_token) = tokens.refresh_token {
        updated.refresh_token = refresh_token;
    }
    if let Some(id_token) = tokens.id_token {
        updated.id_token = id_token;
    }
    if let Some(scope) = tokens.scope {
        updated.scopes = scope.split_whitespace().map(str::to_string).collect();
    }
    updated.expires_at = now + tokens.expires_in.unwrap_or(3600);
    updated.earliest_refresh_at = tokens.earliest_refresh_at.as_ref().and_then(timestamp_of);
    updated.saved_at = now;
    save(state, SESSION_KEY, &updated)?;
    if !updated.plan_use() {
        return Err(ChatGptError::PlanNotAllowed);
    }
    Ok(updated.access_token)
}

/// Sign out: revoke the refresh token at OpenAI (best effort, retried once)
/// and forget the tokens. The registration (host id, client id) is kept.
pub async fn sign_out(state: &AppState) -> Result<(), PebbleError> {
    cancel_sign_in();
    let _guard = token_lock().lock().await;
    let Some(session) = load_session(state)? else {
        return Ok(());
    };
    if let Ok(client) = http_client(state) {
        for attempt in 0..2 {
            match revoke(&client, &session).await {
                Ok(()) => break,
                Err(error) => {
                    warn!(
                        "ChatGPT token revocation failed (attempt {}): {error}",
                        attempt + 1
                    );
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
        }
    }
    clear_session(state)
}

async fn revoke(client: &reqwest::Client, session: &Session) -> Result<(), String> {
    let discovery: serde_json::Value = client
        .get(DISCOVERY_URL)
        .timeout(HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?
        .json()
        .await
        .map_err(|e| e.without_url().to_string())?;
    let Some(endpoint) = discovery
        .get("revocation_endpoint")
        .and_then(|e| e.as_str())
        .filter(|e| e.starts_with("https://"))
    else {
        return Ok(());
    };
    let response = client
        .post(endpoint)
        .timeout(HTTP_TIMEOUT)
        .form(&[
            ("token", session.refresh_token.as_str()),
            ("token_type_hint", "refresh_token"),
            ("client_id", session.client_id.as_str()),
        ])
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if response.status().is_server_error() {
        return Err(format!("HTTP {}", response.status()));
    }
    Ok(())
}

/// The plan's models, in the server's order: `display_name` to show, `slug`
/// to send.
pub(crate) fn parse_models(body: &serde_json::Value) -> Vec<ModelOption> {
    if let Some(models) = body.get("models").and_then(|m| m.as_array()) {
        return models
            .iter()
            .filter(|m| {
                m.get("visibility")
                    .and_then(|v| v.as_str())
                    .unwrap_or("list")
                    == "list"
            })
            .filter_map(|m| {
                let slug = m
                    .get("slug")
                    .or_else(|| m.get("id"))
                    .and_then(|s| s.as_str())?;
                let label = m
                    .get("display_name")
                    .and_then(|d| d.as_str())
                    .filter(|d| !d.is_empty())
                    .unwrap_or(slug);
                Some(ModelOption {
                    id: slug.to_string(),
                    label: label.to_string(),
                })
            })
            .collect();
    }
    crate::commands::model_connections::parse_api_models(body)
}

pub async fn list_models(state: &AppState) -> Result<Vec<ModelOption>, ChatGptError> {
    let token = access_token(state).await?;
    let client = http_client(state)?;
    let response = client
        .get(format!("{API_BASE}/models"))
        .timeout(HTTP_TIMEOUT)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| ChatGptError::Network(e.without_url().to_string()))?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(super::responses::api_error(status.as_u16(), &body));
    }
    let json: serde_json::Value = serde_json::from_str(&body)
        .map_err(|_| ChatGptError::Network("Unreadable model list".into()))?;
    Ok(parse_models(&json))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jwt(claims: serde_json::Value) -> String {
        let enc = |v: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v);
        format!(
            "{}.{}.sig",
            enc(br#"{"alg":"RS256"}"#),
            enc(claims.to_string().as_bytes())
        )
    }

    #[test]
    fn registration_and_returning_urls_carry_the_right_parameters() {
        let first = authorize_url(&AuthorizeRequest {
            client_id: None,
            host_id: "urn:uuid:1",
            redirect_uri: "http://127.0.0.1:1455/auth/callback",
            state: "s",
            nonce: "n",
            challenge: "c",
            login_hint: Some("a@b.c"),
            id_token_hint: Some("old"),
        });
        let url = url::Url::parse(&first).unwrap();
        let pairs: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(url.host_str(), Some("auth.openai.com"));
        assert_eq!(pairs["client_id"], "dynamic_agent_client");
        assert_eq!(pairs["agent_name_hint"], "Pebble");
        assert_eq!(pairs["ext_agent_host_id"], "urn:uuid:1");
        assert_eq!(pairs["redirect_uri"], "http://127.0.0.1:1455/auth/callback");
        assert_eq!(pairs["resource"], "https://api.openai.com/v1");
        assert_eq!(pairs["code_challenge_method"], "S256");
        assert!(pairs["scope"].split(' ').any(|s| s == PLAN_SCOPE));
        assert!(!pairs.contains_key("login_hint") && !pairs.contains_key("id_token_hint"));

        let again = authorize_url(&AuthorizeRequest {
            client_id: Some("oaiapp_1"),
            host_id: "urn:uuid:1",
            redirect_uri: "http://127.0.0.1:5000/auth/callback",
            state: "s",
            nonce: "n",
            challenge: "c",
            login_hint: Some("a@b.c"),
            id_token_hint: Some("old"),
        });
        let pairs: std::collections::HashMap<_, _> = url::Url::parse(&again)
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect();
        assert_eq!(pairs["client_id"], "oaiapp_1");
        assert!(!pairs.contains_key("agent_name_hint"));
        assert_eq!(pairs["login_hint"], "a@b.c");
        assert_eq!(pairs["id_token_hint"], "old");
    }

    #[test]
    fn pkce_challenge_is_the_s256_of_the_verifier() {
        let (verifier, challenge) = pkce_pair();
        assert!(verifier.len() >= 43);
        let expected = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(Sha256::digest(verifier.as_bytes()));
        assert_eq!(challenge, expected);
    }

    #[test]
    fn id_tokens_are_checked() {
        let good = json!({"iss":"https://auth.openai.com","aud":"oaiapp_1","exp":2000,"nonce":"n","sub":"user-1","email":"a@b.c"});
        assert_eq!(
            check_id_token(&jwt(good.clone()), "oaiapp_1", "n", 1000).unwrap(),
            IdClaims {
                subject: "user-1".into(),
                email: "a@b.c".into()
            }
        );
        let mut array_aud = good.clone();
        array_aud["aud"] = json!(["x", "oaiapp_1"]);
        assert!(check_id_token(&jwt(array_aud), "oaiapp_1", "n", 1000).is_ok());
        assert!(
            check_id_token(&jwt(good.clone()), "oaiapp_2", "n", 1000).is_err(),
            "audience"
        );
        assert!(
            check_id_token(&jwt(good.clone()), "oaiapp_1", "other", 1000).is_err(),
            "nonce"
        );
        assert!(
            check_id_token(&jwt(good.clone()), "oaiapp_1", "n", 5000).is_err(),
            "expired"
        );
        let mut issuer = good;
        issuer["iss"] = json!("https://evil.example");
        assert!(
            check_id_token(&jwt(issuer), "oaiapp_1", "n", 1000).is_err(),
            "issuer"
        );
        assert!(check_id_token("not-a-jwt", "oaiapp_1", "n", 1000).is_err());
    }

    #[test]
    fn refresh_errors_are_classified() {
        assert_eq!(
            oauth_error_code(r#"{"error":"invalid_grant"}"#).as_deref(),
            Some("invalid_grant")
        );
        assert_eq!(
            oauth_error_code(r#"{"error":{"code":"refresh_token_reused"}}"#).as_deref(),
            Some("refresh_token_reused")
        );
        assert!(refresh_is_terminal("refresh_token_reused"));
        assert!(!refresh_is_terminal("temporarily_unavailable"));
        assert_eq!(timestamp_of(&json!(1_700_000_000)), Some(1_700_000_000));
        assert_eq!(
            timestamp_of(&json!(1_700_000_000_000_i64)),
            Some(1_700_000_000)
        );
        assert_eq!(
            timestamp_of(&json!("2026-01-01T00:00:00Z")),
            Some(1_767_225_600)
        );
    }

    #[test]
    fn plan_models_keep_listed_ones_in_order() {
        let body = json!({"models":[
            {"slug":"gpt-6.1-sol","display_name":"GPT-6.1 Sol","visibility":"list"},
            {"slug":"internal","display_name":"Hidden","visibility":"hide"},
            {"slug":"gpt-6.2-sol","display_name":"","visibility":"list"}
        ]});
        let models = parse_models(&body);
        assert_eq!(
            models
                .iter()
                .map(|m| (m.id.as_str(), m.label.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("gpt-6.1-sol", "GPT-6.1 Sol"),
                ("gpt-6.2-sol", "gpt-6.2-sol")
            ]
        );
    }

    #[test]
    fn sessions_never_debug_print_tokens() {
        let session = Session {
            client_id: "c".into(),
            subject: "s".into(),
            email: "e".into(),
            id_token: "id-secret".into(),
            access_token: "access-secret".into(),
            refresh_token: "refresh-secret".into(),
            expires_at: 1,
            earliest_refresh_at: None,
            scopes: vec![PLAN_SCOPE.into()],
            saved_at: 1,
        };
        let printed = format!("{session:?}");
        assert!(!printed.contains("secret"), "{printed}");
        assert!(session.plan_use());
    }

    use serde_json::json;
}
