//! The user's ChatGPT plan as a model connection (#155).
//!
//! `auth` signs in and keeps the tokens; `responses` talks to the public
//! Responses API (`stream: true`, `store: false`), for the assistant's chat
//! (as an [`crate::agent::llm::Llm`]) and for translation. The plan is only
//! used for what the user asks for: automatic work never resolves to it
//! (`commands::model_connections::Purpose::Background`), it is never offered
//! to MCP clients, and a failure never falls back to a paid API.

pub mod auth;
pub mod responses;

use pebble_core::PebbleError;

/// Why a ChatGPT plan request didn't go through, worded for the user.
#[derive(Debug, Clone, PartialEq)]
pub enum ChatGptError {
    NotSignedIn,
    /// Signed in, but the user didn't allow Pebble to use their plan.
    PlanNotAllowed,
    /// The sign-in is no longer valid.
    SignInAgain,
    NotEligible,
    UsageLimit,
    Unavailable,
    /// The plan route rejected part of the request (`error.param`).
    Unsupported(String),
    /// The user declined in the browser.
    Declined,
    Cancelled,
    /// The user signed in with another account than the one linked.
    OtherAccount(String),
    Network(String),
    Api {
        status: Option<u16>,
        message: String,
    },
}

const SETTINGS: &str = "Settings → AI & Translation";

impl std::fmt::Display for ChatGptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotSignedIn => write!(f, "ChatGPT isn't connected. Sign in with ChatGPT in {SETTINGS}."),
            Self::PlanNotAllowed => write!(f, "Pebble isn't allowed to use your ChatGPT plan. Sign in again in {SETTINGS} and allow plan use."),
            Self::SignInAgain => write!(f, "Your ChatGPT sign-in has expired or was revoked. Sign in again in {SETTINGS}."),
            Self::NotEligible => write!(f, "This ChatGPT plan can't be used in Pebble. Choose another connection in {SETTINGS}, such as one with your own API key."),
            Self::UsageLimit => write!(f, "You've reached your ChatGPT plan's usage limit. Manage usage at {} or choose another connection in {SETTINGS}.", auth::USAGE_URL),
            Self::Unavailable => write!(f, "ChatGPT plan usage is unavailable right now. Try again in a moment."),
            Self::Unsupported(param) if param.is_empty() => write!(f, "Your ChatGPT plan doesn't support part of this request."),
            Self::Unsupported(param) => write!(f, "Your ChatGPT plan doesn't support part of this request ({param})."),
            Self::Declined => write!(f, "The ChatGPT sign-in was declined."),
            Self::Cancelled => write!(f, "The ChatGPT sign-in was cancelled."),
            Self::OtherAccount(email) if email.is_empty() => write!(f, "That's a different ChatGPT account from the one linked to Pebble. Sign in with the linked account, or choose \"Use another account\"."),
            Self::OtherAccount(email) => write!(f, "That's a different ChatGPT account from the one linked to Pebble ({email}). Sign in with it, or choose \"Use another account\"."),
            Self::Network(message) => f.write_str(message),
            Self::Api { status: Some(status), message } => write!(f, "ChatGPT: HTTP {status}: {message}"),
            Self::Api { status: None, message } => write!(f, "ChatGPT: {message}"),
        }
    }
}

impl From<PebbleError> for ChatGptError {
    fn from(error: PebbleError) -> Self {
        Self::Network(crate::commands::model_connections::error_text(error))
    }
}

impl From<ChatGptError> for PebbleError {
    fn from(error: ChatGptError) -> Self {
        let message = error.to_string();
        match error {
            ChatGptError::NotSignedIn
            | ChatGptError::PlanNotAllowed
            | ChatGptError::SignInAgain
            | ChatGptError::Declined
            | ChatGptError::OtherAccount(_) => PebbleError::Auth(message),
            ChatGptError::Network(_) | ChatGptError::Unavailable => PebbleError::Network(message),
            _ => PebbleError::Validation(message),
        }
    }
}
