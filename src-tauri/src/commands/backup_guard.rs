//! Keeps one device's settings backup from silently replacing another's.
//!
//! Every device writes the same file on the WebDAV server. Before uploading,
//! the remote copy is compared with what this device wrote or restored last;
//! anything else is reported as a conflict instead of being overwritten.

use crate::commands::encrypted_store::{load_secure_user_data, store_secure_user_data};
use crate::state::AppState;
use pebble_core::PebbleError;
use pebble_store::cloud_sync::SettingsBackup;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Also the key for `lock_secure_user_data_key`: hold it from the check to the
/// upload so a manual and an automatic backup cannot interleave.
pub(crate) const BACKUP_SYNC_STATE_KEY: &str = "backup-sync-state";

/// The backup on the server that an upload would have replaced.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RemoteBackupInfo {
    pub exported_at: i64,
    pub account_count: usize,
}

/// Result of a manual backup. `conflict` is set when nothing was uploaded.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct BackupUploadResult {
    pub conflict: Option<RemoteBackupInfo>,
}

/// Identifies one backup file, wherever it is stored.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct BackupOrigin {
    /// Missing in backups made before devices were recorded.
    device_id: Option<String>,
    exported_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct BackupSyncState {
    /// Random, and only used to recognise this device's own backups.
    pub device_id: String,
    /// This device has uploaded a backup carrying its `device_id`.
    #[serde(default)]
    uploaded: bool,
    #[serde(default)]
    restored: Option<BackupOrigin>,
    /// Why automatic backup is on hold, if it is.
    #[serde(default)]
    pub conflict: Option<RemoteBackupInfo>,
}

impl BackupSyncState {
    fn new() -> Self {
        Self {
            device_id: pebble_core::new_id(),
            uploaded: false,
            restored: None,
            conflict: None,
        }
    }

    pub(crate) fn record_upload(&mut self) {
        self.uploaded = true;
        self.conflict = None;
    }

    pub(crate) fn record_restore(&mut self, backup: &SettingsBackup) {
        self.restored = Some(BackupOrigin {
            device_id: backup.device_id.clone(),
            exported_at: backup.exported_at,
        });
        // Restoring some other file leaves the one on the server unseen.
        if self
            .conflict
            .as_ref()
            .is_some_and(|conflict| conflict.exported_at == backup.exported_at)
        {
            self.conflict = None;
        }
    }
}

/// The saved state, or `None` if this device has none yet. A state that can no
/// longer be read is dropped: the worst case is one extra question.
pub(crate) fn load_state(state: &AppState) -> Result<Option<BackupSyncState>, PebbleError> {
    match load_secure_user_data(&state.crypto, &state.store, BACKUP_SYNC_STATE_KEY) {
        Ok(Some(json)) => Ok(serde_json::from_slice(&json)
            .inspect_err(|e| tracing::warn!("[backup] ignoring invalid sync state: {e}"))
            .ok()),
        Ok(None) => Ok(None),
        Err(e @ PebbleError::Auth(_)) => {
            tracing::warn!("[backup] ignoring unreadable sync state: {e}");
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

pub(crate) fn save_state(state: &AppState, sync: &BackupSyncState) -> Result<(), PebbleError> {
    let json = serde_json::to_vec(sync)
        .map_err(|e| PebbleError::Internal(format!("Failed to serialize backup state: {e}")))?;
    store_secure_user_data(&state.crypto, &state.store, BACKUP_SYNC_STATE_KEY, &json)
}

pub(crate) fn load_or_create_state(state: &AppState) -> Result<BackupSyncState, PebbleError> {
    if let Some(sync) = load_state(state)? {
        return Ok(sync);
    }
    let sync = BackupSyncState::new();
    save_state(state, &sync)?;
    Ok(sync)
}

/// The few fields every backup version has, so that a backup made by a newer
/// Pebble is protected too.
#[derive(Deserialize)]
struct BackupHeader {
    exported_at: i64,
    #[serde(default)]
    device_id: Option<String>,
    accounts: Vec<serde::de::IgnoredAny>,
}

/// Returns the remote backup if replacing it with `local` could lose another
/// device's data. A file that is not a Pebble backup has nothing to protect.
pub(crate) fn find_conflict(
    sync: &BackupSyncState,
    remote: &[u8],
    local: &SettingsBackup,
) -> Option<RemoteBackupInfo> {
    let header: BackupHeader = serde_json::from_slice(remote).ok()?;
    if header.device_id.as_deref() == Some(sync.device_id.as_str()) {
        return None;
    }
    let origin = BackupOrigin {
        device_id: header.device_id,
        exported_at: header.exported_at,
    };
    if sync.restored.as_ref() == Some(&origin) {
        return None;
    }
    // Upgrading from a version that did not record devices: the file is most
    // likely this device's own, so don't ask if it holds nothing unknown here.
    if origin.device_id.is_none()
        && !sync.uploaded
        && sync.restored.is_none()
        && serde_json::from_slice::<SettingsBackup>(remote)
            .is_ok_and(|remote| contains_all_of(local, &remote))
    {
        return None;
    }
    Some(RemoteBackupInfo {
        exported_at: header.exported_at,
        account_count: header.accounts.len(),
    })
}

/// Whether everything in `remote` is in `local` with the same contents. An
/// entry that differs may have been edited on another device, so it counts as
/// missing. Credentials are encrypted and can only be compared by number.
fn contains_all_of(local: &SettingsBackup, remote: &SettingsBackup) -> bool {
    fn entries<T: Serialize>(items: &[T]) -> Option<HashSet<String>> {
        items
            .iter()
            .map(|i| serde_json::to_string(i).ok())
            .collect()
    }
    fn covers<T: Serialize>(local: &[T], remote: &[T]) -> bool {
        matches!(
            (entries(local), entries(remote)),
            (Some(local), Some(remote)) if remote.is_subset(&local)
        )
    }
    let covers_secrets = match (&remote.encrypted_secrets, &local.encrypted_secrets) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(_), Some(_)) => match (&remote.secret_summary, &local.secret_summary) {
            (Some(remote), Some(local)) => {
                remote.account_auth_count <= local.account_auth_count
                    && (!remote.has_translate_config || local.has_translate_config)
            }
            _ => false,
        },
    };
    covers_secrets
        && covers(&local.accounts, &remote.accounts)
        && covers(&local.rules, &remote.rules)
        && covers(&local.kanban_cards, &remote.kanban_cards)
        && covers(
            local.contacts.as_deref().unwrap_or_default(),
            remote.contacts.as_deref().unwrap_or_default(),
        )
        && remote
            .kanban_context_notes
            .iter()
            .all(|(id, note)| local.kanban_context_notes.get(id) == Some(note))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backup(device_id: Option<&str>, exported_at: i64, accounts: &[&str]) -> SettingsBackup {
        let accounts: Vec<_> = accounts
            .iter()
            .map(|id| {
                serde_json::json!({
                    "id": id,
                    "email": format!("{id}@example.com"),
                    "display_name": id,
                    "provider": "imap",
                })
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "version": 3,
            "exported_at": exported_at,
            "device_id": device_id,
            "accounts": accounts,
            "rules": [],
            "kanban_cards": [],
            "contacts": [],
            "translate_config": null,
        }))
        .unwrap()
    }

    fn bytes(backup: &SettingsBackup) -> Vec<u8> {
        serde_json::to_vec(backup).unwrap()
    }

    #[test]
    fn own_backup_is_replaced_without_asking() {
        let sync = BackupSyncState::new();
        let remote = backup(Some(&sync.device_id), 1, &["a"]);
        assert_eq!(
            find_conflict(&sync, &bytes(&remote), &backup(None, 2, &[])),
            None
        );
    }

    #[test]
    fn another_devices_backup_is_a_conflict_until_restored() {
        let mut sync = BackupSyncState::new();
        let remote = backup(Some("other"), 10, &["a", "b"]);
        let local = backup(None, 20, &["a", "b"]);
        let conflict = find_conflict(&sync, &bytes(&remote), &local);
        assert_eq!(
            conflict,
            Some(RemoteBackupInfo {
                exported_at: 10,
                account_count: 2
            })
        );

        sync.conflict = conflict;
        sync.record_restore(&backup(Some("other"), 5, &["a"]));
        assert!(sync.conflict.is_some(), "an older copy was restored");
        assert!(find_conflict(&sync, &bytes(&remote), &local).is_some());

        sync.record_restore(&remote);
        assert!(sync.conflict.is_none());
        assert_eq!(find_conflict(&sync, &bytes(&remote), &local), None);

        // The other device backed up again since.
        let newer = backup(Some("other"), 30, &["a", "b"]);
        assert!(find_conflict(&sync, &bytes(&newer), &local).is_some());
    }

    #[test]
    fn unmarked_backup_is_adopted_once_and_only_if_nothing_would_be_lost() {
        let mut sync = BackupSyncState::new();
        let local = backup(None, 20, &["a", "b"]);
        let own = bytes(&backup(None, 10, &["a"]));
        assert_eq!(find_conflict(&sync, &own, &local), None);
        assert!(find_conflict(&sync, &bytes(&backup(None, 10, &["c"])), &local).is_some());

        // After this device's first marked upload, an unmarked file can only
        // come from another device that still runs an older version.
        sync.record_upload();
        assert!(find_conflict(&sync, &own, &local).is_some());
    }

    #[test]
    fn unmarked_backup_with_different_contents_or_more_credentials_is_a_conflict() {
        let sync = BackupSyncState::new();
        let local = backup(None, 20, &["a"]);
        let conflicts = |remote: &SettingsBackup, local: &SettingsBackup| {
            find_conflict(&sync, &bytes(remote), local).is_some()
        };

        let mut renamed = backup(None, 10, &["a"]);
        renamed.accounts[0].display_name = "Edited elsewhere".into();
        assert!(conflicts(&renamed, &local));

        let mut with_note = backup(None, 10, &["a"]);
        with_note
            .kanban_context_notes
            .insert("m1".into(), "theirs".into());
        let mut other_note = local.clone();
        other_note
            .kanban_context_notes
            .insert("m1".into(), "ours".into());
        assert!(conflicts(&with_note, &other_note));
        assert!(!conflicts(&with_note, &with_note));

        let with_secrets = |count| {
            let mut backup = backup(None, 10, &["a"]);
            backup.encrypted_secrets = Some(serde_json::json!({}));
            backup.secret_summary = Some(pebble_store::cloud_sync::BackupSecretSummary {
                account_auth_count: count,
                has_translate_config: false,
            });
            backup
        };
        assert!(conflicts(&with_secrets(1), &local));
        assert!(conflicts(&with_secrets(2), &with_secrets(1)));
        assert!(!conflicts(&with_secrets(1), &with_secrets(1)));
    }

    #[test]
    fn newer_schema_is_protected_and_other_files_are_not() {
        let sync = BackupSyncState::new();
        let local = backup(None, 1, &[]);
        let newer = br#"{"version":99,"exported_at":7,"accounts":[{"new":true}],"rules":{}}"#;
        assert!(find_conflict(&sync, newer, &local).is_some());
        assert_eq!(find_conflict(&sync, b"", &local), None);
        assert_eq!(find_conflict(&sync, b"<html></html>", &local), None);
    }
}
