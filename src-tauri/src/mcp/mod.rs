//! Local MCP (#107, M4): Pebble listens on a private local socket (a named
//! pipe on Windows) only while the user has it turned on. MCP clients
//! reach it through the `--mcp` bridge.
//!
//! - **Pairing**: a new client asks to pair; Pebble asks the user, who
//!   picks the accounts and a level for each. Pebble then issues a token
//!   and keeps only its SHA-256 hash.
//! - **Every call** carries the token and is checked against the grant
//!   (see [`tools`]); calls are rate limited per client and recorded in
//!   the audit log without content.
//! - **Trust boundary**: any process of the same user can ask to pair, so
//!   every new pairing needs the user's approval in Pebble. Both ends check
//!   that the other runs as this user (socket in a private folder plus a
//!   peer check on Unix; an owner-only pipe plus a server check on
//!   Windows; see [`pebble_mcp::local`]). What can't be checked: the client
//!   name is self-reported and any program running as the user can read
//!   the stored token, so a grant really means "programs of this user",
//!   not "only this app". The pairing dialog and Settings say so.

pub mod server;
pub mod tools;

use std::path::Path;

use sha2::{Digest, Sha256};

pub const PAIR_EVENT: &str = "mcp:pair-request";
pub const CHANGED_EVENT: &str = "mcp:changed";

pub fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// A fresh random token (256 bits).
pub fn new_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!("pmcp_{}", hex::encode(bytes))
}

fn short_hash(text: &str) -> String {
    hex::encode(&Sha256::digest(text.as_bytes())[..6])
}

/// Where Pebble listens for this profile. Unix socket paths must stay
/// short (about 100 bytes), so long data directories fall back to a
/// per-user private folder (never a shared temporary folder directly; the
/// listener checks the folder before binding). On Windows the pipe name
/// carries the user's SID, so users don't share a name.
pub fn endpoint_for(data_dir: &Path) -> String {
    #[cfg(windows)]
    {
        let user = pebble_mcp::local::current_user_sid().unwrap_or_default();
        windows_pipe_name(&user, data_dir)
    }
    #[cfg(not(windows))]
    {
        let in_data = data_dir.join("mcp.sock");
        if in_data.to_string_lossy().len() < 100 {
            return in_data.to_string_lossy().into_owned();
        }
        pebble_mcp::local::private_runtime_dir()
            .join(format!("{}.sock", short_hash(&data_dir.to_string_lossy())))
            .to_string_lossy()
            .into_owned()
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn windows_pipe_name(user_sid: &str, data_dir: &Path) -> String {
    let hash = short_hash(&data_dir.to_string_lossy());
    if user_sid.is_empty() {
        format!(r"\\.\pipe\pebble-mcp-{hash}")
    } else {
        format!(r"\\.\pipe\pebble-mcp-{user_sid}-{hash}")
    }
}

/// The program an MCP client should start: inside an AppImage that's the
/// AppImage itself (`$APPIMAGE`), not the temporary mount it runs from.
fn client_program(appimage: Option<std::ffi::OsString>) -> String {
    if let Some(appimage) = appimage.filter(|p| !p.is_empty()) {
        return std::path::PathBuf::from(appimage)
            .to_string_lossy()
            .into_owned();
    }
    std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "pebble".into())
}

/// The command an MCP client should run.
pub fn client_command(endpoint: &str) -> (String, Vec<String>) {
    let appimage = if cfg!(target_os = "linux") {
        std::env::var_os("APPIMAGE")
    } else {
        None
    };
    (
        client_program(appimage),
        vec!["--mcp".into(), "--endpoint".into(), endpoint.to_string()],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_and_only_hashes_are_compared() {
        let a = new_token();
        let b = new_token();
        assert_ne!(a, b);
        assert!(a.starts_with("pmcp_") && a.len() == 5 + 64);
        assert_eq!(token_hash(&a), token_hash(&a));
        assert_ne!(token_hash(&a), a);
    }

    #[test]
    fn endpoints_are_short_and_per_profile() {
        let short = endpoint_for(Path::new("/tmp/p1"));
        let long_dir = "/very/long".repeat(20);
        let long = endpoint_for(Path::new(&long_dir));
        assert_ne!(short, long);
        #[cfg(not(windows))]
        {
            assert_eq!(short, "/tmp/p1/mcp.sock");
            assert!(long.len() < 104, "{long}");
        }
        #[cfg(not(windows))]
        assert!(
            long.contains("pebble-mcp"),
            "a private folder, not the bare temp folder: {long}"
        );
        let (_, args) = client_command(&short);
        assert_eq!(args[0], "--mcp");
        assert_eq!(args[2], short);
    }

    #[test]
    fn windows_pipe_names_carry_the_user() {
        let a = windows_pipe_name("S-1-5-21-1-2-3-1001", Path::new("C:/p"));
        let b = windows_pipe_name("S-1-5-21-1-2-3-1002", Path::new("C:/p"));
        assert_ne!(a, b);
        assert!(
            a.starts_with(r"\\.\pipe\pebble-mcp-S-1-5-21-1-2-3-1001-"),
            "{a}"
        );
        assert!(!a[9..].contains('\\'), "no backslash after the prefix");
    }

    #[test]
    fn appimages_point_at_the_appimage() {
        assert_eq!(
            client_program(Some("/home/me/Pebble.AppImage".into())),
            "/home/me/Pebble.AppImage"
        );
        let exe = std::env::current_exe().unwrap();
        assert_eq!(client_program(None), exe.to_string_lossy());
        assert_eq!(client_program(Some("".into())), exe.to_string_lossy());
    }
}
