//! Sign in with ChatGPT (#155): the open-source app flow of
//! <https://developers.openai.com/siwc/token-sharing-open-source>.
//!
//! - OAuth authorization code with PKCE (S256) in the system browser, back
//!   to a loopback listener on `127.0.0.1` (never `localhost`). An account's
//!   first sign-in registers Pebble with `client_id=dynamic_agent_client`;
//!   the callback returns the issued `client_id`, which that account's later
//!   sign-ins reuse.
//! - The ID token's RS256 signature is checked against OpenAI's published
//!   keys (the `jwks_uri` of its discovery document), then its issuer,
//!   audience, expiry, issue time and the nonce of this attempt. Nothing of
//!   the sign-in is stored before that.
//! - Each issued client id keeps its own account record and tokens, never
//!   keyed by email. A sign-in becomes the account Pebble uses only once it
//!   is verified, and only while it is still the current attempt: a cancel,
//!   a newer sign-in or a sign-out in the meantime wins, up to the last
//!   write.
//! - Plan use needs the `chatgpt.tokens.use.direct` scope; a sign-in without
//!   it is kept but never used for requests.
//! - Tokens are stored encrypted in `secure_user_data` on this device only:
//!   never in backups or cloud sync, never sent to the webview or logged.
//!   Access tokens last an hour; refresh tokens rotate on every refresh, so
//!   refreshes are serialised and each replacement is stored.
//! - Signing out revokes the refresh tokens. Only an HTTP 200 from the
//!   revocation endpoint counts as revoked; otherwise the tokens are still
//!   forgotten here and the user is told to disconnect Pebble in ChatGPT.
//! - Pebble never reads another app's (e.g. Codex's) sign-in files.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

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
use pebble_crypto::CryptoService;
use pebble_store::Store;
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
/// Where the user sees and manages their plan's usage, and each app's
/// access to it (where Pebble can be disconnected by hand).
pub const USAGE_URL: &str = "https://chatgpt.com/settings/usage";

const PROFILES_KEY: &str = "chatgpt.profiles";
/// Followed by the issued client id: one token record per client.
const SESSION_KEY_PREFIX: &str = "chatgpt.session.";
/// Refresh this long before the access token expires.
const REFRESH_MARGIN_SECS: i64 = 120;
/// Clock difference allowed when checking an ID token's times.
const CLOCK_SKEW_SECS: i64 = 60;
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
/// How long fetched signing keys are reused; a token signed with a key
/// that isn't among them fetches them again at once.
const KEYS_TTL: Duration = Duration::from_secs(60 * 60);
/// Waits before retrying a revocation that failed on the network or with a
/// 5xx or 429 reply.
const REVOKE_RETRY_DELAYS: [Duration; 2] =
    [Duration::from_millis(500), Duration::from_millis(1500)];

/// This host's ChatGPT registrations, kept across sign-outs: a record per
/// issued client id with the verified account it was issued for. Stored
/// encrypted on this device only.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Profiles {
    /// `urn:uuid:…`, chosen once before the first sign-in. Not a secret.
    ext_agent_host_id: String,
    #[serde(default)]
    accounts: Vec<Account>,
    /// The issued client id of the account Pebble uses.
    #[serde(default)]
    active: Option<String>,
    /// The one-time "You're using your ChatGPT plan" notice was seen.
    #[serde(default)]
    welcome_seen: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Account {
    client_id: String,
    /// The verified `sub` of the account's ID token: its identity.
    subject: String,
    /// Shown, and sent as `login_hint`; never used to tell accounts apart.
    #[serde(default)]
    email: String,
}

impl Profiles {
    fn active_account(&self) -> Option<&Account> {
        let active = self.active.as_deref()?;
        self.accounts.iter().find(|a| a.client_id == active)
    }
}

/// A signed-in account's tokens, stored under its client id.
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

/// Where the accounts and tokens are kept: the app's encrypted store.
pub(crate) trait Secrets {
    fn crypto(&self) -> &CryptoService;
    fn store(&self) -> &Store;
}

impl Secrets for AppState {
    fn crypto(&self) -> &CryptoService {
        &self.crypto
    }
    fn store(&self) -> &Store {
        &self.store
    }
}

/// The same store as `AppState`, owned, for work that has to finish on its
/// own task (see `access_token`).
#[derive(Clone)]
struct Vault {
    crypto: Arc<CryptoService>,
    store: Arc<Store>,
}

impl Vault {
    fn of(state: &AppState) -> Self {
        Self {
            crypto: Arc::clone(&state.crypto),
            store: Arc::clone(&state.store),
        }
    }
}

impl Secrets for Vault {
    fn crypto(&self) -> &CryptoService {
        &self.crypto
    }
    fn store(&self) -> &Store {
        &self.store
    }
}

fn load<T: for<'de> Deserialize<'de>>(
    state: &impl Secrets,
    key: &str,
) -> Result<Option<T>, PebbleError> {
    Ok(load_secure_user_data(state.crypto(), state.store(), key)?
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()))
}

fn save<T: Serialize>(state: &impl Secrets, key: &str, value: &T) -> Result<(), PebbleError> {
    let bytes = serde_json::to_vec(value).map_err(|e| PebbleError::Internal(e.to_string()))?;
    store_secure_user_data(state.crypto(), state.store(), key, &bytes)
}

fn load_profiles(state: &impl Secrets) -> Result<Profiles, PebbleError> {
    Ok(load(state, PROFILES_KEY)?.unwrap_or_default())
}

fn save_profiles(state: &impl Secrets, profiles: &Profiles) -> Result<(), PebbleError> {
    save(state, PROFILES_KEY, profiles)
}

fn session_key(client_id: &str) -> String {
    format!("{SESSION_KEY_PREFIX}{client_id}")
}

fn load_session_of(state: &impl Secrets, client_id: &str) -> Result<Option<Session>, PebbleError> {
    Ok(load::<Session>(state, &session_key(client_id))?.filter(|s| s.client_id == client_id))
}

fn save_session(state: &impl Secrets, session: &Session) -> Result<(), PebbleError> {
    save(state, &session_key(&session.client_id), session)
}

fn clear_session_of(state: &impl Secrets, client_id: &str) -> Result<(), PebbleError> {
    state
        .store()
        .delete_secure_user_data(&session_key(client_id))
}

/// The tokens of the account Pebble uses.
pub(crate) fn load_session(state: &impl Secrets) -> Result<Option<Session>, PebbleError> {
    match load_profiles(state)?.active {
        Some(client_id) => load_session_of(state, &client_id),
        None => Ok(None),
    }
}

/// The account Pebble uses, for the settings; `None` before any sign-in.
pub fn account_view(state: &AppState) -> Result<Option<ChatGptAccountView>, PebbleError> {
    let profiles = load_profiles(state)?;
    let Some(account) = profiles.active_account() else {
        return Ok(None);
    };
    Ok(Some(match load_session_of(state, &account.client_id)? {
        Some(session) => ChatGptAccountView {
            signed_in: true,
            email: session.email.clone(),
            plan_use: session.plan_use(),
        },
        None => ChatGptAccountView {
            signed_in: false,
            email: account.email.clone(),
            plan_use: false,
        },
    }))
}

pub fn welcome_pending(state: &AppState) -> Result<bool, PebbleError> {
    let signed_in_with_plan = load_session(state)?.is_some_and(|s| s.plan_use());
    Ok(signed_in_with_plan && !load_profiles(state)?.welcome_seen)
}

pub async fn ack_welcome(state: &AppState) -> Result<(), PebbleError> {
    let _guard = token_lock().lock().await;
    let mut profiles = load_profiles(state)?;
    profiles.welcome_seen = true;
    save_profiles(state, &profiles)
}

pub(crate) fn http_client(state: &impl Secrets) -> Result<reqwest::Client, ChatGptError> {
    let proxy = get_global_proxy_raw(state.crypto(), state.store())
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

/// OpenAI's OpenID configuration, fetched over TLS from the issuer.
#[derive(Debug, Clone, Deserialize)]
struct Discovery {
    issuer: String,
    #[serde(default)]
    jwks_uri: Option<String>,
    #[serde(default)]
    revocation_endpoint: Option<String>,
}

async fn discovery(client: &reqwest::Client) -> Result<Discovery, String> {
    let response = client
        .get(DISCOVERY_URL)
        .timeout(HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    response
        .json()
        .await
        .map_err(|e| e.without_url().to_string())
}

/// One of OpenAI's published signing keys (a JWK).
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Jwk {
    kty: String,
    #[serde(default)]
    kid: String,
    #[serde(default)]
    alg: Option<String>,
    #[serde(default, rename = "use")]
    key_use: Option<String>,
    #[serde(default)]
    n: String,
    #[serde(default)]
    e: String,
}

#[derive(Deserialize)]
struct JwkSet {
    keys: Vec<Jwk>,
}

/// The verified claims of an ID token.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct IdClaims {
    pub subject: String,
    pub email: String,
}

/// Why an ID token was refused.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum IdTokenError {
    /// Signed with a key that isn't in the set: fetch the keys again.
    UnknownKey,
    Invalid(&'static str),
}

/// Verify an ID token: its RS256 signature with the published key its `kid`
/// names, then issuer (exactly discovery's), audience (the issued client
/// id, also as `azp`), expiry, issue time, the nonce of this attempt and a
/// subject.
pub(crate) fn verify_id_token(
    id_token: &str,
    keys: &[Jwk],
    issuer: &str,
    client_id: &str,
    nonce: &str,
    now: i64,
) -> Result<IdClaims, IdTokenError> {
    use IdTokenError::Invalid;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let json = |part: &str| -> Option<serde_json::Value> {
        serde_json::from_slice(&b64.decode(part.trim_end_matches('=')).ok()?).ok()
    };
    let parts: Vec<&str> = id_token.split('.').collect();
    let [header, payload, signature] = parts[..] else {
        return Err(Invalid("token"));
    };
    let header = json(header).ok_or(Invalid("token"))?;
    if header.get("alg").and_then(|a| a.as_str()) != Some("RS256") {
        return Err(Invalid("algorithm"));
    }
    let kid = header
        .get("kid")
        .and_then(|k| k.as_str())
        .filter(|k| !k.is_empty())
        .ok_or(Invalid("key id"))?;
    let key = keys
        .iter()
        .find(|k| {
            k.kty == "RSA"
                && k.kid == kid
                && k.key_use.as_deref().is_none_or(|u| u == "sig")
                && k.alg.as_deref().is_none_or(|a| a == "RS256")
        })
        .ok_or(IdTokenError::UnknownKey)?;
    let modulus = b64.decode(&key.n).map_err(|_| Invalid("key"))?;
    let exponent = b64.decode(&key.e).map_err(|_| Invalid("key"))?;
    let signature = b64
        .decode(signature.trim_end_matches('='))
        .map_err(|_| Invalid("signature"))?;
    let signed = &id_token[..id_token.len() - parts[2].len() - 1];
    ring::signature::RsaPublicKeyComponents {
        n: &modulus,
        e: &exponent,
    }
    .verify(
        &ring::signature::RSA_PKCS1_2048_8192_SHA256,
        signed.as_bytes(),
        &signature,
    )
    .map_err(|_| Invalid("signature"))?;

    let claims = json(payload).ok_or(Invalid("token"))?;
    let text = |name: &str| {
        claims
            .get(name)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
    };
    let number = |name: &str| claims.get(name).and_then(|v| v.as_i64());
    if text("iss") != issuer {
        return Err(Invalid("issuer"));
    }
    let (audience_ok, several_audiences) = match claims.get("aud") {
        Some(serde_json::Value::String(aud)) => (aud == client_id, false),
        Some(serde_json::Value::Array(auds)) => (
            auds.iter().any(|a| a.as_str() == Some(client_id)),
            auds.len() > 1,
        ),
        _ => (false, false),
    };
    if !audience_ok {
        return Err(Invalid("audience"));
    }
    let azp = claims.get("azp").and_then(|v| v.as_str());
    if azp.is_some_and(|azp| azp != client_id) || (several_audiences && azp.is_none()) {
        return Err(Invalid("authorized party"));
    }
    if !number("exp").is_some_and(|exp| exp + CLOCK_SKEW_SECS > now) {
        return Err(Invalid("expired"));
    }
    if !number("iat").is_some_and(|iat| iat <= now + CLOCK_SKEW_SECS) {
        return Err(Invalid("issue time"));
    }
    if nonce.is_empty() || text("nonce") != nonce {
        return Err(Invalid("nonce"));
    }
    let subject = text("sub").to_string();
    if subject.is_empty() {
        return Err(Invalid("subject"));
    }
    Ok(IdClaims {
        subject,
        email: text("email").to_string(),
    })
}

/// OpenAI's signing keys as last fetched.
struct KeyCache {
    uri: String,
    fetched: Instant,
    keys: Vec<Jwk>,
}

fn key_cache() -> &'static Mutex<Option<KeyCache>> {
    static CACHE: OnceLock<Mutex<Option<KeyCache>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

async fn fetch_keys(client: &reqwest::Client, uri: &str) -> Result<Vec<Jwk>, String> {
    let response = client
        .get(uri)
        .timeout(HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    let set: JwkSet = response
        .json()
        .await
        .map_err(|e| e.without_url().to_string())?;
    Ok(set.keys)
}

/// Verify an ID token from the token endpoint against OpenAI's published
/// keys, reusing them for an hour unless the token names another key.
async fn validate_id_token(
    client: &reqwest::Client,
    id_token: &str,
    client_id: &str,
    nonce: &str,
) -> Result<IdClaims, ChatGptError> {
    let fail = |why: &str| {
        ChatGptError::Network(format!(
            "OpenAI's sign-in reply couldn't be verified ({why}). Try again."
        ))
    };
    let refused = |error: IdTokenError| match error {
        IdTokenError::UnknownKey => fail("unknown signing key"),
        IdTokenError::Invalid(why) => fail(why),
    };
    let config = discovery(client).await.map_err(|e| fail(&e))?;
    if config.issuer != ISSUER {
        return Err(fail("unexpected issuer"));
    }
    let uri = config
        .jwks_uri
        .filter(|uri| uri.starts_with("https://"))
        .ok_or_else(|| fail("no signing keys"))?;
    let now = now_timestamp();
    let cached = key_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .filter(|c| c.uri == uri && c.fetched.elapsed() < KEYS_TTL)
        .map(|c| c.keys.clone());
    if let Some(keys) = cached {
        match verify_id_token(id_token, &keys, &config.issuer, client_id, nonce, now) {
            // OpenAI rotated its keys since they were fetched.
            Err(IdTokenError::UnknownKey) => {}
            other => return other.map_err(refused),
        }
    }
    let keys = fetch_keys(client, &uri).await.map_err(|e| fail(&e))?;
    *key_cache().lock().unwrap_or_else(|p| p.into_inner()) = Some(KeyCache {
        uri,
        fetched: Instant::now(),
        keys: keys.clone(),
    });
    verify_id_token(id_token, &keys, &config.issuer, client_id, nonce, now).map_err(refused)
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
    token_url: &str,
    form: &[(&str, &str)],
) -> Result<TokenResponse, (Option<String>, String)> {
    let response = client
        .post(token_url)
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

/// One sign-in attempt. Cancelling it (the user's Cancel, a newer sign-in
/// or a sign-out) stops it wherever it is waiting and keeps it from
/// storing anything afterwards.
struct Attempt {
    cancelled: AtomicBool,
    wake: tokio::sync::Notify,
}

impl Attempt {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.wake.notify_waiters();
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Resolves once the attempt is cancelled.
    async fn cancelled(&self) {
        loop {
            // Registered before the check, so a cancel in between still wakes it.
            let woken = self.wake.notified();
            if self.is_cancelled() {
                return;
            }
            woken.await;
        }
    }
}

fn current_attempt() -> &'static Mutex<Option<Arc<Attempt>>> {
    static CURRENT: OnceLock<Mutex<Option<Arc<Attempt>>>> = OnceLock::new();
    CURRENT.get_or_init(Default::default)
}

/// Start an attempt, cancelling one still running.
fn begin_attempt() -> Arc<Attempt> {
    let attempt = Arc::new(Attempt {
        cancelled: AtomicBool::new(false),
        wake: tokio::sync::Notify::new(),
    });
    let previous = current_attempt()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .replace(Arc::clone(&attempt));
    if let Some(previous) = previous {
        previous.cancel();
    }
    attempt
}

/// Neither cancelled nor replaced by a newer attempt.
fn is_current(attempt: &Arc<Attempt>) -> bool {
    !attempt.is_cancelled()
        && current_attempt()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, attempt))
}

/// Forgets an attempt once it is over, unless a newer one replaced it.
struct AttemptOver(Arc<Attempt>);

impl Drop for AttemptOver {
    fn drop(&mut self) {
        let mut current = current_attempt().lock().unwrap_or_else(|p| p.into_inner());
        if current.as_ref().is_some_and(|c| Arc::ptr_eq(c, &self.0)) {
            *current = None;
        }
    }
}

pub fn cancel_sign_in() {
    if let Some(attempt) = current_attempt()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
    {
        attempt.cancel();
    }
}

/// Serialises everything that writes the ChatGPT records: refreshes (the
/// refresh token rotates), storing a sign-in, and sign-out.
fn token_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(Default::default)
}

/// This host's `ext_agent_host_id`, chosen and stored on first use.
async fn host_id(state: &AppState) -> Result<String, PebbleError> {
    let _guard = token_lock().lock().await;
    let mut profiles = load_profiles(state)?;
    if profiles.ext_agent_host_id.is_empty() {
        profiles.ext_agent_host_id = format!("urn:uuid:{}", pebble_core::new_id());
        save_profiles(state, &profiles)?;
    }
    Ok(profiles.ext_agent_host_id)
}

/// Sign in in the system browser and store the tokens. `new_account`
/// registers a new client instead of signing in again to the account in
/// use (to link another ChatGPT account); the account in use changes only
/// once the new one is verified.
pub async fn sign_in(state: &AppState, new_account: bool) -> Result<(), ChatGptError> {
    let attempt = begin_attempt();
    let _over = AttemptOver(Arc::clone(&attempt));
    tokio::select! {
        result = run_sign_in(state, new_account, &attempt) => result,
        _ = attempt.cancelled() => Err(ChatGptError::Cancelled),
    }
}

async fn run_sign_in(
    state: &AppState,
    new_account: bool,
    attempt: &Arc<Attempt>,
) -> Result<(), ChatGptError> {
    let host_id = host_id(state).await?;
    let returning = if new_account {
        None
    } else {
        load_profiles(state)?.active_account().cloned()
    };
    let id_token_hint = match &returning {
        Some(account) => load_session_of(state, &account.client_id)?.map(|s| s.id_token),
        None => None,
    };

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
    let url = authorize_url(&AuthorizeRequest {
        client_id: returning.as_ref().map(|a| a.client_id.as_str()),
        host_id: &host_id,
        redirect_uri: &redirect_uri,
        state: &oauth_state,
        nonce: &nonce,
        challenge: &challenge,
        login_hint: returning.as_ref().map(|a| a.email.as_str()),
        id_token_hint: id_token_hint.as_deref(),
    });
    opener::open(&url)
        .map_err(|e| ChatGptError::Network(format!("Couldn't open the browser: {e}")))?;

    let redirect = bound
        .wait_on_path(&oauth_state, CALLBACK_PATH)
        .await
        .map_err(|e| {
            if e.to_string().contains("access_denied") {
                ChatGptError::Declined
            } else {
                ChatGptError::Network(format!("The sign-in didn't finish: {e}"))
            }
        })?;

    let client_id = match (&returning, redirect.param("client_id")) {
        (None, Some(issued)) if !issued.is_empty() => issued.to_string(),
        (None, _) => {
            return Err(ChatGptError::Network(
                "OpenAI didn't finish registering Pebble. Try again.".into(),
            ))
        }
        (Some(account), Some(issued)) if !issued.is_empty() && issued != account.client_id => {
            return Err(ChatGptError::Network(
                "OpenAI returned another client id than the one Pebble registered. Try again."
                    .into(),
            ))
        }
        (Some(account), _) => account.client_id.clone(),
    };

    let client = http_client(state)?;
    let tokens = post_token_form(
        &client,
        TOKEN_URL,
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

    let id_token = tokens.id_token.clone().unwrap_or_default();
    let claims = validate_id_token(&client, &id_token, &client_id, &nonce).await?;
    if let Some(account) = &returning {
        if account.subject != claims.subject {
            return Err(ChatGptError::OtherAccount(account.email.clone()));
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
    let now = now_timestamp();
    let session = Session {
        client_id,
        subject: claims.subject,
        email: claims.email,
        id_token,
        access_token: tokens.access_token,
        refresh_token,
        expires_at: now + tokens.expires_in.unwrap_or(3600),
        earliest_refresh_at: tokens.earliest_refresh_at.as_ref().and_then(timestamp_of),
        scopes,
        saved_at: now,
    };
    let plan_use = session.plan_use();
    let replaced = commit_sign_in(state, attempt, session).await?;
    info!(plan_use, "Signed in with ChatGPT");
    for old in replaced {
        // The same account under an older client: nothing uses it any more.
        if let Err(why) = revoke(&client, &old, &REVOKE_RETRY_DELAYS).await {
            warn!("Couldn't revoke a replaced ChatGPT sign-in ({why})");
        }
    }
    Ok(())
}

/// Store a verified sign-in and make it the account Pebble uses, unless
/// the attempt was cancelled or replaced meanwhile: a sign-out cancels the
/// attempt before it takes the lock this holds, so whichever comes second
/// wins. Other accounts' records and tokens stay as they are. Returns the
/// tokens of the same account under other client ids, which it drops.
async fn commit_sign_in(
    state: &AppState,
    attempt: &Arc<Attempt>,
    session: Session,
) -> Result<Vec<Session>, ChatGptError> {
    let _guard = token_lock().lock().await;
    if !is_current(attempt) {
        return Err(ChatGptError::Cancelled);
    }
    let mut profiles = load_profiles(state)?;
    let mut replaced = Vec::new();
    for old in profiles
        .accounts
        .iter()
        .filter(|a| a.subject == session.subject && a.client_id != session.client_id)
    {
        if let Some(old_session) = load_session_of(state, &old.client_id)? {
            replaced.push(old_session);
        }
    }
    // The tokens first: if switching fails, the account in use is unchanged.
    save_session(state, &session)?;
    profiles
        .accounts
        .retain(|a| a.client_id == session.client_id || a.subject != session.subject);
    let account = Account {
        client_id: session.client_id.clone(),
        subject: session.subject.clone(),
        email: session.email.clone(),
    };
    match profiles
        .accounts
        .iter_mut()
        .find(|a| a.client_id == account.client_id)
    {
        Some(existing) => *existing = account,
        None => profiles.accounts.push(account),
    }
    profiles.active = Some(session.client_id.clone());
    save_profiles(state, &profiles)?;
    for old in &replaced {
        clear_session_of(state, &old.client_id)?;
    }
    ensure_chatgpt_connection(state)?;
    Ok(replaced)
}

/// A current access token for plan use, refreshed when it is about to
/// expire.
///
/// OpenAI replaces the refresh token on every refresh and the old one stops
/// working. So the refresh, and saving its result, run on their own task:
/// a caller that stops waiting (the user pressed Stop) can't drop it
/// halfway and leave only the old token stored, which would end in another
/// browser sign-in.
pub async fn access_token(state: &AppState) -> Result<String, ChatGptError> {
    current_token(Vault::of(state), TOKEN_URL.to_string()).await
}

async fn current_token(vault: Vault, token_url: String) -> Result<String, ChatGptError> {
    tauri::async_runtime::spawn(async move {
        // Held on that task too: no other refresh can start with the old
        // token while this one is still out.
        let _guard = token_lock().lock().await;
        token_now(&vault, &token_url).await
    })
    .await
    .map_err(|e| ChatGptError::Network(format!("Couldn't renew the ChatGPT sign-in ({e})")))?
}

async fn token_now(vault: &Vault, token_url: &str) -> Result<String, ChatGptError> {
    let session = load_session(vault)?.ok_or(ChatGptError::NotSignedIn)?;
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
    refresh(vault, token_url, session).await
}

async fn refresh(
    state: &impl Secrets,
    token_url: &str,
    session: Session,
) -> Result<String, ChatGptError> {
    let client = http_client(state)?;
    let reply = post_token_form(
        &client,
        token_url,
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
            clear_session_of(state, &session.client_id)?;
            if code == "invalid_client" {
                // The client itself is gone: the next sign-in registers again.
                let mut profiles = load_profiles(state)?;
                profiles
                    .accounts
                    .retain(|a| a.client_id != session.client_id);
                if profiles.active.as_deref() == Some(session.client_id.as_str()) {
                    profiles.active = None;
                }
                save_profiles(state, &profiles)?;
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
    save_session(state, &updated)?;
    if !updated.plan_use() {
        return Err(ChatGptError::PlanNotAllowed);
    }
    Ok(updated.access_token)
}

/// What signing out did at OpenAI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revocation {
    /// No tokens were stored.
    NotNeeded,
    /// OpenAI answered HTTP 200 for every refresh token.
    Confirmed,
    /// The tokens are gone from this computer, but OpenAI didn't confirm
    /// revoking Pebble's access (network failure or an error reply).
    Unconfirmed,
}

/// Sign out of every ChatGPT account stored on this computer (Pebble shows
/// the one in use): cancel a sign-in in progress, revoke each refresh
/// token, then forget the tokens whatever OpenAI answered. The account
/// records (client ids, host id) are kept for the next sign-in.
pub async fn sign_out(state: &AppState) -> Result<Revocation, PebbleError> {
    cancel_sign_in();
    let _guard = token_lock().lock().await;
    let mut sessions = Vec::new();
    for account in &load_profiles(state)?.accounts {
        if let Some(session) = load_session_of(state, &account.client_id)? {
            sessions.push(session);
        }
    }
    if sessions.is_empty() {
        return Ok(Revocation::NotNeeded);
    }
    let client = http_client(state);
    let mut confirmed = true;
    for session in &sessions {
        let revoked = match &client {
            Ok(client) => revoke(client, session, &REVOKE_RETRY_DELAYS).await,
            Err(error) => Err(error.to_string()),
        };
        if let Err(why) = revoked {
            warn!("OpenAI didn't confirm revoking Pebble's ChatGPT access ({why})");
            confirmed = false;
        }
    }
    for session in &sessions {
        clear_session_of(state, &session.client_id)?;
    }
    Ok(if confirmed {
        Revocation::Confirmed
    } else {
        Revocation::Unconfirmed
    })
}

/// A failed step of a revocation.
#[derive(Debug)]
enum RevokeError {
    /// Network failure, 5xx or 429: worth trying again.
    Retry(String),
    Final(String),
}

/// Run `step` until it succeeds, retrying a [`RevokeError::Retry`] after
/// each delay in turn.
async fn with_retries<T, F, Fut>(delays: &[Duration], mut step: F) -> Result<T, String>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, RevokeError>>,
{
    let mut waits = delays.iter();
    loop {
        match step().await {
            Ok(value) => return Ok(value),
            Err(RevokeError::Final(why)) => return Err(why),
            Err(RevokeError::Retry(why)) => match waits.next() {
                Some(wait) => tokio::time::sleep(*wait).await,
                None => return Err(why),
            },
        }
    }
}

/// Revoke a session's refresh token at the endpoint OpenAI's discovery
/// names. `Ok` only when OpenAI answered HTTP 200.
async fn revoke(
    client: &reqwest::Client,
    session: &Session,
    delays: &[Duration],
) -> Result<(), String> {
    let endpoint = with_retries(delays, || async {
        discovery(client)
            .await
            .map_err(RevokeError::Retry)?
            .revocation_endpoint
            .filter(|e| e.starts_with("https://"))
            .ok_or_else(|| RevokeError::Final("OpenAI lists no revocation endpoint".into()))
    })
    .await?;
    with_retries(delays, || revoke_at(client, &endpoint, session)).await
}

async fn revoke_at(
    client: &reqwest::Client,
    endpoint: &str,
    session: &Session,
) -> Result<(), RevokeError> {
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
        .map_err(|e| RevokeError::Retry(e.without_url().to_string()))?;
    let status = response.status();
    if status == reqwest::StatusCode::OK {
        return Ok(());
    }
    let why = format!("HTTP {status}");
    if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        Err(RevokeError::Retry(why))
    } else {
        Err(RevokeError::Final(why))
    }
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

    use ring::signature::{RsaKeyPair, RsaPublicKeyComponents, RSA_PKCS1_SHA256};

    /// A key made for these tests only (`testdata/`), standing in for
    /// OpenAI's signing key.
    const TEST_KEY: &[u8] = include_bytes!("testdata/id-token-test-key.pk8");

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    }

    fn test_jwk(kid: &str) -> Jwk {
        let pair = RsaKeyPair::from_pkcs8(TEST_KEY).unwrap();
        let public: RsaPublicKeyComponents<Vec<u8>> = pair.public().into();
        Jwk {
            kty: "RSA".into(),
            kid: kid.into(),
            alg: Some("RS256".into()),
            key_use: Some("sig".into()),
            n: b64(&public.n),
            e: b64(&public.e),
        }
    }

    /// An ID token signed with the test key.
    fn signed(header: serde_json::Value, claims: serde_json::Value) -> String {
        let pair = RsaKeyPair::from_pkcs8(TEST_KEY).unwrap();
        let input = format!(
            "{}.{}",
            b64(header.to_string().as_bytes()),
            b64(claims.to_string().as_bytes())
        );
        let mut signature = vec![0; pair.public().modulus_len()];
        pair.sign(
            &RSA_PKCS1_SHA256,
            &ring::rand::SystemRandom::new(),
            input.as_bytes(),
            &mut signature,
        )
        .unwrap();
        format!("{input}.{}", b64(&signature))
    }

    fn good_claims() -> serde_json::Value {
        json!({"iss":"https://auth.openai.com","aud":"oaiapp_1","exp":2000,"iat":900,"nonce":"n","sub":"user-1","email":"a@b.c"})
    }

    fn rs256() -> serde_json::Value {
        json!({"alg":"RS256","kid":"key-1","typ":"JWT"})
    }

    fn verify(token: &str) -> Result<IdClaims, IdTokenError> {
        verify_id_token(token, &[test_jwk("key-1")], ISSUER, "oaiapp_1", "n", 1000)
    }

    fn test_state() -> AppState {
        let (snooze_stop_tx, _snooze_stop_rx) = std::sync::mpsc::channel();
        AppState::new(
            pebble_store::Store::open_in_memory().unwrap(),
            pebble_search::TantivySearch::open_in_memory().unwrap(),
            pebble_crypto::CryptoService::from_key([53; 32]),
            snooze_stop_tx,
            std::env::temp_dir().join("pebble-chatgpt-auth-test"),
        )
    }

    fn session(client_id: &str, subject: &str, email: &str) -> Session {
        Session {
            client_id: client_id.into(),
            subject: subject.into(),
            email: email.into(),
            id_token: "id".into(),
            access_token: format!("access-{client_id}"),
            refresh_token: format!("refresh-{client_id}"),
            expires_at: i64::MAX / 2,
            earliest_refresh_at: None,
            scopes: vec![PLAN_SCOPE.into()],
            saved_at: 1,
        }
    }

    /// The sign-in attempt is process-wide: tests that start one take turns.
    async fn attempt_turn() -> tokio::sync::MutexGuard<'static, ()> {
        static TURN: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
        TURN.get_or_init(Default::default).lock().await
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
    fn id_tokens_need_a_valid_signature_from_a_published_key() {
        let token = signed(rs256(), good_claims());
        assert_eq!(
            verify(&token).unwrap(),
            IdClaims {
                subject: "user-1".into(),
                email: "a@b.c".into()
            }
        );

        // The payload changed after signing.
        let mut forged = good_claims();
        forged["sub"] = json!("someone-else");
        let parts: Vec<&str> = token.split('.').collect();
        let tampered = format!(
            "{}.{}.{}",
            parts[0],
            b64(forged.to_string().as_bytes()),
            parts[2]
        );
        assert_eq!(verify(&tampered), Err(IdTokenError::Invalid("signature")));

        // Unsigned, or signed with something else than RS256.
        let unsigned = format!(
            "{}.{}.",
            b64(br#"{"alg":"none","kid":"key-1"}"#),
            b64(good_claims().to_string().as_bytes())
        );
        assert_eq!(verify(&unsigned), Err(IdTokenError::Invalid("algorithm")));
        let hs256 = signed(json!({"alg":"HS256","kid":"key-1"}), good_claims());
        assert_eq!(verify(&hs256), Err(IdTokenError::Invalid("algorithm")));
        let no_kid = signed(json!({"alg":"RS256"}), good_claims());
        assert_eq!(verify(&no_kid), Err(IdTokenError::Invalid("key id")));

        // A key OpenAI doesn't (yet) list: the keys are fetched again.
        let rotated = signed(json!({"alg":"RS256","kid":"key-2"}), good_claims());
        assert_eq!(verify(&rotated), Err(IdTokenError::UnknownKey));
        // The right kid with another key's material is still refused.
        let mut other = test_jwk("key-1");
        other.n = b64(&[0xC5; 256]);
        assert_eq!(
            verify_id_token(&token, &[other], ISSUER, "oaiapp_1", "n", 1000),
            Err(IdTokenError::Invalid("signature"))
        );
        assert_eq!(verify("not-a-jwt"), Err(IdTokenError::Invalid("token")));
    }

    #[test]
    fn signed_id_tokens_still_need_the_right_claims() {
        let refused = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut claims = good_claims();
            change(&mut claims);
            verify(&signed(rs256(), claims)).unwrap_err()
        };
        assert_eq!(
            refused(&|c| c["iss"] = json!("https://auth.openai.com/")),
            IdTokenError::Invalid("issuer")
        );
        assert_eq!(
            refused(&|c| c["aud"] = json!("oaiapp_2")),
            IdTokenError::Invalid("audience")
        );
        assert_eq!(
            refused(&|c| c["aud"] = json!(["oaiapp_1", "x"])),
            IdTokenError::Invalid("authorized party")
        );
        assert_eq!(
            refused(&|c| c["azp"] = json!("x")),
            IdTokenError::Invalid("authorized party")
        );
        assert_eq!(
            refused(&|c| c["exp"] = json!(900)),
            IdTokenError::Invalid("expired")
        );
        assert_eq!(
            refused(&|c| {
                c.as_object_mut().unwrap().remove("exp");
            }),
            IdTokenError::Invalid("expired")
        );
        assert_eq!(
            refused(&|c| c["iat"] = json!(5000)),
            IdTokenError::Invalid("issue time")
        );
        assert_eq!(
            refused(&|c| {
                c.as_object_mut().unwrap().remove("iat");
            }),
            IdTokenError::Invalid("issue time")
        );
        assert_eq!(
            refused(&|c| c["nonce"] = json!("other")),
            IdTokenError::Invalid("nonce")
        );
        assert_eq!(
            refused(&|c| c["sub"] = json!("")),
            IdTokenError::Invalid("subject")
        );

        let mut both = good_claims();
        both["aud"] = json!(["oaiapp_1", "x"]);
        both["azp"] = json!("oaiapp_1");
        assert!(verify(&signed(rs256(), both)).is_ok());
        assert_eq!(
            verify_id_token(
                &signed(rs256(), good_claims()),
                &[test_jwk("key-1")],
                ISSUER,
                "oaiapp_1",
                "",
                1000
            ),
            Err(IdTokenError::Invalid("nonce"))
        );
    }

    #[tokio::test]
    async fn a_verified_sign_in_becomes_the_account_in_use_and_keeps_the_others() {
        let _turn = attempt_turn().await;
        let state = test_state();

        let first = begin_attempt();
        commit_sign_in(&state, &first, session("oaiapp_a", "user-a", "a@b.c"))
            .await
            .unwrap();
        assert_eq!(account_view(&state).unwrap().unwrap().email, "a@b.c");

        let second = begin_attempt();
        let replaced = commit_sign_in(&state, &second, session("oaiapp_b", "user-b", "b@b.c"))
            .await
            .unwrap();
        assert!(replaced.is_empty());
        let profiles = load_profiles(&state).unwrap();
        assert_eq!(profiles.active.as_deref(), Some("oaiapp_b"));
        assert_eq!(profiles.accounts.len(), 2, "{profiles:?}");
        // Each client keeps its own tokens; nothing was combined.
        assert_eq!(
            load_session_of(&state, "oaiapp_a")
                .unwrap()
                .unwrap()
                .refresh_token,
            "refresh-oaiapp_a"
        );
        assert_eq!(
            load_session(&state).unwrap().unwrap().refresh_token,
            "refresh-oaiapp_b"
        );
        assert_eq!(account_view(&state).unwrap().unwrap().email, "b@b.c");
    }

    #[tokio::test]
    async fn the_same_account_under_a_new_client_replaces_its_old_record() {
        let _turn = attempt_turn().await;
        let state = test_state();
        commit_sign_in(
            &state,
            &begin_attempt(),
            session("oaiapp_old", "user-a", "a@b.c"),
        )
        .await
        .unwrap();
        let replaced = commit_sign_in(
            &state,
            &begin_attempt(),
            session("oaiapp_new", "user-a", "a@b.c"),
        )
        .await
        .unwrap();
        assert_eq!(replaced.len(), 1);
        assert_eq!(replaced[0].client_id, "oaiapp_old");
        let profiles = load_profiles(&state).unwrap();
        assert_eq!(profiles.accounts.len(), 1);
        assert_eq!(profiles.active.as_deref(), Some("oaiapp_new"));
        assert!(load_session_of(&state, "oaiapp_old").unwrap().is_none());
    }

    #[tokio::test]
    async fn cancelled_or_replaced_attempts_store_nothing() {
        let _turn = attempt_turn().await;
        let state = test_state();
        commit_sign_in(
            &state,
            &begin_attempt(),
            session("oaiapp_a", "user-a", "a@b.c"),
        )
        .await
        .unwrap();

        let cancelled = begin_attempt();
        cancel_sign_in();
        assert!(matches!(
            commit_sign_in(&state, &cancelled, session("oaiapp_b", "user-b", "b@b.c")).await,
            Err(ChatGptError::Cancelled)
        ));

        let older = begin_attempt();
        let newer = begin_attempt();
        assert!(
            older.is_cancelled(),
            "a newer sign-in cancels the older one"
        );
        assert!(matches!(
            commit_sign_in(&state, &older, session("oaiapp_b", "user-b", "b@b.c")).await,
            Err(ChatGptError::Cancelled)
        ));
        // Neither touched the account in use or stored tokens.
        assert_eq!(
            load_profiles(&state).unwrap().active.as_deref(),
            Some("oaiapp_a")
        );
        assert!(load_session_of(&state, "oaiapp_b").unwrap().is_none());

        commit_sign_in(&state, &newer, session("oaiapp_c", "user-c", "c@b.c"))
            .await
            .unwrap();
        assert_eq!(
            load_profiles(&state).unwrap().active.as_deref(),
            Some("oaiapp_c")
        );
    }

    #[tokio::test]
    async fn signing_out_while_the_tokens_are_exchanged_keeps_it_signed_out() {
        let _turn = attempt_turn().await;
        let state = test_state();
        // The browser came back and the code exchange is still running…
        let attempt = begin_attempt();
        let _over = AttemptOver(Arc::clone(&attempt));
        let waiting = {
            let attempt = Arc::clone(&attempt);
            tokio::spawn(async move { attempt.cancelled().await })
        };
        // …when the user signs out. Nothing is stored yet, so nothing to revoke.
        assert_eq!(sign_out(&state).await.unwrap(), Revocation::NotNeeded);
        tokio::time::timeout(Duration::from_secs(1), waiting)
            .await
            .expect("the attempt is woken")
            .unwrap();
        // The exchange finishing afterwards stores nothing.
        assert!(matches!(
            commit_sign_in(&state, &attempt, session("oaiapp_a", "user-a", "a@b.c")).await,
            Err(ChatGptError::Cancelled)
        ));
        assert!(account_view(&state).unwrap().is_none());
        assert!(load_session_of(&state, "oaiapp_a").unwrap().is_none());
        drop(_over);
        assert!(current_attempt().lock().unwrap().is_none());
    }

    /// The form body of one HTTP request.
    async fn read_body(stream: &mut tokio::net::TcpStream) -> String {
        use tokio::io::AsyncReadExt;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = stream.read(&mut chunk).await.unwrap();
            buf.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&buf).to_string();
            if let Some(end) = text.find("\r\n\r\n") {
                let length = text[..end]
                    .to_ascii_lowercase()
                    .lines()
                    .find_map(|l| {
                        l.strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if buf.len() >= end + 4 + length {
                    return text[end + 4..].to_string();
                }
            }
        }
    }

    #[tokio::test]
    async fn a_refresh_is_saved_even_when_the_caller_stops_waiting() {
        use tokio::io::AsyncWriteExt;
        let _turn = attempt_turn().await;
        let state = test_state();
        let mut stale = session("oaiapp_a", "user-a", "a@b.c");
        stale.expires_at = now_timestamp() - 10;
        commit_sign_in(&state, &begin_attempt(), stale)
            .await
            .unwrap();

        // OpenAI's token endpoint, answering once it is told to.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/oauth/token", listener.local_addr().unwrap());
        let received = Arc::new(tokio::sync::Notify::new());
        let (answer, answer_now) = tokio::sync::oneshot::channel::<()>();
        let server = {
            let received = Arc::clone(&received);
            tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let body = read_body(&mut stream).await;
                received.notify_one();
                answer_now.await.unwrap();
                let reply = format!(
                    r#"{{"access_token":"access-new","refresh_token":"refresh-new","expires_in":3600,"scope":"openid {PLAN_SCOPE}"}}"#
                );
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    reply.len()
                );
                stream.write_all(head.as_bytes()).await.unwrap();
                stream.write_all(reply.as_bytes()).await.unwrap();
                body
            })
        };

        // The user presses Stop while the refresh is out: the caller is dropped.
        tokio::select! {
            _ = current_token(Vault::of(&state), url.clone()) => panic!("OpenAI hasn't answered yet"),
            _ = received.notified() => {}
        }
        answer.send(()).unwrap();
        let body = server.await.unwrap();
        assert!(body.contains("grant_type=refresh_token"), "{body}");
        assert!(body.contains("refresh_token=refresh-oaiapp_a"), "{body}");

        // The rotated token is still saved, not lost with the caller.
        let saved = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let session = load_session(&state).unwrap().unwrap();
                if session.refresh_token == "refresh-new" {
                    return session;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the refresh finished on its own");
        assert_eq!(saved.access_token, "access-new");
        // The next request uses it without refreshing again (the endpoint is gone).
        assert_eq!(
            current_token(Vault::of(&state), url).await.unwrap(),
            "access-new"
        );
    }

    /// A local revocation endpoint answering each request with the next
    /// status, recording the form bodies.
    async fn revocation_server(statuses: Vec<u16>) -> (String, Arc<Mutex<Vec<String>>>) {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/oauth/revoke", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        tokio::spawn(async move {
            for status in statuses {
                let (mut stream, _) = listener.accept().await.unwrap();
                let body = read_body(&mut stream).await;
                log.lock().unwrap().push(body);
                let reply = format!(
                    "HTTP/1.1 {status} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        (url, seen)
    }

    #[tokio::test]
    async fn only_an_http_200_counts_as_revoked() {
        let client = reqwest::Client::new();
        let quick = [Duration::from_millis(1), Duration::from_millis(1)];
        let tokens = session("oaiapp_a", "user-a", "a@b.c");

        let (url, seen) = revocation_server(vec![200]).await;
        assert!(with_retries(&quick, || revoke_at(&client, &url, &tokens))
            .await
            .is_ok());
        let body = seen.lock().unwrap()[0].clone();
        assert!(body.contains("token=refresh-oaiapp_a"), "{body}");
        assert!(body.contains("token_type_hint=refresh_token"), "{body}");
        assert!(body.contains("client_id=oaiapp_a"), "{body}");

        // A refusal is final and not confirmed.
        let (url, seen) = revocation_server(vec![400]).await;
        assert_eq!(
            with_retries(&quick, || revoke_at(&client, &url, &tokens)).await,
            Err("HTTP 400 Bad Request".to_string())
        );
        assert_eq!(seen.lock().unwrap().len(), 1);

        // Neither is a 204 or a redirect.
        let (url, _) = revocation_server(vec![204]).await;
        assert!(with_retries(&quick, || revoke_at(&client, &url, &tokens))
            .await
            .is_err());

        // Server errors are retried; it counts once OpenAI answers 200.
        let (url, seen) = revocation_server(vec![503, 200]).await;
        assert!(with_retries(&quick, || revoke_at(&client, &url, &tokens))
            .await
            .is_ok());
        assert_eq!(seen.lock().unwrap().len(), 2);

        // …and stay unconfirmed when the retries run out.
        let (url, seen) = revocation_server(vec![503, 502, 500]).await;
        assert!(with_retries(&quick, || revoke_at(&client, &url, &tokens))
            .await
            .is_err());
        assert_eq!(seen.lock().unwrap().len(), 3);

        // A network failure is retried too, then unconfirmed.
        let closed = "http://127.0.0.1:9/oauth/revoke";
        assert!(with_retries(&quick, || revoke_at(&client, closed, &tokens))
            .await
            .is_err());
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
