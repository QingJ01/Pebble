//! Settings → AI & Translation → "Continue with ChatGPT" (#155).

use crate::chatgpt::{auth, ChatGptError};
use crate::commands::model_connections::{
    ConnectionsView, RemovedConnection, CHATGPT_CONNECTION_ID,
};
use crate::state::AppState;
use pebble_core::PebbleError;
use tauri::State;

type CmdResult<T> = std::result::Result<T, PebbleError>;

/// Sign in in the system browser; resolves once the user is back (or the
/// sign-in is declined, cancelled or times out after five minutes).
/// `new_account` links another ChatGPT account than the one used before.
#[tauri::command]
pub async fn chatgpt_sign_in(
    state: State<'_, AppState>,
    new_account: Option<bool>,
) -> CmdResult<ConnectionsView> {
    match auth::sign_in(&state, new_account.unwrap_or(false)).await {
        Ok(()) => {}
        Err(ChatGptError::Cancelled) => {}
        Err(error) => return Err(error.into()),
    }
    crate::commands::model_connections::get_model_connections(state).await
}

#[tauri::command]
pub async fn chatgpt_cancel_sign_in() -> CmdResult<()> {
    auth::cancel_sign_in();
    Ok(())
}

/// Sign out and remove the ChatGPT connection; the features that used it
/// stop (nothing switches to another service). Says whether OpenAI
/// confirmed revoking Pebble's access.
#[tauri::command]
pub async fn chatgpt_sign_out(state: State<'_, AppState>) -> CmdResult<RemovedConnection> {
    let revocation = auth::sign_out(&state).await?;
    crate::commands::model_connections::remove_connection(&state, CHATGPT_CONNECTION_ID)?;
    Ok(RemovedConnection::after(revocation))
}

/// The one-time "You're using your ChatGPT plan" notice was seen.
#[tauri::command]
pub async fn chatgpt_ack_welcome(state: State<'_, AppState>) -> CmdResult<()> {
    auth::ack_welcome(&state).await
}
