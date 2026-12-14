//! Reaching the Pebble app and remembering the token.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use crate::protocol::{BridgeRequest, BridgeResponse};

pub type ConnectFuture<'a> =
    Pin<Box<dyn Future<Output = Result<BridgeResponse, String>> + Send + 'a>>;

/// Sends one request to Pebble and returns its answer. `Err` means Pebble
/// couldn't be reached (not running, or MCP turned off).
pub trait Connector: Send + Sync {
    fn send<'a>(&'a self, request: &'a BridgeRequest, wait: Duration) -> ConnectFuture<'a>;
}

/// Where the token for a client is kept.
pub trait TokenStore: Send + Sync {
    fn get(&self, client: &str) -> Option<String>;
    fn set(&self, client: &str, token: &str);
    fn delete(&self, client: &str);
}

/// One request per connection over a Unix socket or Windows named pipe.
pub struct SocketConnector {
    endpoint: String,
}

impl SocketConnector {
    pub fn new(endpoint: String) -> Self {
        Self { endpoint }
    }
}

/// Write the request line, read the answer line.
pub async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    request: &BridgeRequest,
    wait: Duration,
) -> Result<BridgeResponse, String> {
    let (read, mut write) = tokio::io::split(stream);
    let mut line = serde_json::to_string(request).map_err(|e| e.to_string())?;
    line.push('\n');
    write
        .write_all(line.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    write.flush().await.map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(read);
    let mut answer = String::new();
    match tokio::time::timeout(wait, reader.read_line(&mut answer)).await {
        Err(_) => Err("Pebble didn't answer in time".into()),
        Ok(Err(e)) => Err(e.to_string()),
        Ok(Ok(0)) => Err("Pebble closed the connection".into()),
        Ok(Ok(_)) => serde_json::from_str(answer.trim()).map_err(|e| e.to_string()),
    }
}

impl Connector for SocketConnector {
    fn send<'a>(&'a self, request: &'a BridgeRequest, wait: Duration) -> ConnectFuture<'a> {
        Box::pin(async move {
            #[cfg(unix)]
            {
                let stream = tokio::net::UnixStream::connect(&self.endpoint)
                    .await
                    .map_err(|e| format!("can't reach Pebble ({e})"))?;
                // Only Pebble running as this user gets a token or a call.
                crate::local::check_unix_peer(&stream)?;
                exchange(stream, request, wait).await
            }
            #[cfg(windows)]
            {
                use tokio::net::windows::named_pipe::ClientOptions;
                let stream = crate::local::retry_while_busy(
                    || ClientOptions::new().open(&self.endpoint),
                    PIPE_BUSY_WAIT,
                )
                .await
                .map_err(|e| format!("can't reach Pebble ({e})"))?;
                crate::local::check_pipe_server(&stream)?;
                exchange(stream, request, wait).await
            }
        })
    }
}

/// How long to wait for a free pipe instance on Windows.
#[cfg(windows)]
const PIPE_BUSY_WAIT: Duration = Duration::from_secs(2);

/// Tokens in the system keychain, one per client and Pebble profile. When
/// the keychain doesn't work (Linux without a Secret Service: WSL, i3,
/// headless), they go to a file only this user can read instead.
pub struct KeyringTokens {
    endpoint: String,
    fallback: TokenFile,
}

const KEYRING_SERVICE: &str = "com.qingj01.pebble.mcp";

impl KeyringTokens {
    pub fn new(endpoint: String) -> Self {
        Self {
            endpoint,
            fallback: TokenFile::new(TokenFile::default_path()),
        }
    }

    fn key(&self, client: &str) -> String {
        format!("{}|{client}", self.endpoint)
    }

    fn entry(&self, client: &str) -> Option<keyring::Entry> {
        keyring::Entry::new(KEYRING_SERVICE, &self.key(client)).ok()
    }
}

impl TokenStore for KeyringTokens {
    fn get(&self, client: &str) -> Option<String> {
        self.entry(client)
            .and_then(|entry| entry.get_password().ok())
            .or_else(|| self.fallback.get(&self.key(client)))
    }

    fn set(&self, client: &str, token: &str) {
        let in_keychain = self.entry(client).is_some_and(|entry| {
            entry.set_password(token).is_ok() && entry.get_password().ok().as_deref() == Some(token)
        });
        if in_keychain {
            self.fallback.delete(&self.key(client));
            return;
        }
        if let Err(e) = self.fallback.set(&self.key(client), token) {
            eprintln!("pebble-mcp: couldn't save the connection in the keychain or in a private file ({e}); you'll be asked to approve again next time");
        }
    }

    fn delete(&self, client: &str) {
        if let Some(entry) = self.entry(client) {
            let _ = entry.delete_credential();
        }
        self.fallback.delete(&self.key(client));
    }
}

/// Tokens in a JSON file readable only by this user (0600 in a 0700
/// folder), for systems without a working keychain.
pub struct TokenFile {
    path: Option<PathBuf>,
}

impl TokenFile {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self { path }
    }

    /// `$XDG_CONFIG_HOME/pebble-mcp/tokens.json` (or `~/.config/…`);
    /// `%APPDATA%\pebble-mcp\tokens.json` on Windows.
    pub fn default_path() -> Option<PathBuf> {
        let non_empty = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
        #[cfg(windows)]
        let base = non_empty("APPDATA").map(PathBuf::from);
        #[cfg(not(windows))]
        let base = non_empty("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| non_empty("HOME").map(|home| PathBuf::from(home).join(".config")));
        base.map(|dir| dir.join("pebble-mcp").join("tokens.json"))
    }

    fn read(&self) -> BTreeMap<String, String> {
        self.path
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn write(&self, tokens: &BTreeMap<String, String>) -> std::io::Result<()> {
        let path = self
            .path
            .as_ref()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no home folder"))?;
        let dir = path
            .parent()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no folder"))?;
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
            builder.mode(0o700);
            builder.create(dir)?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        #[cfg(not(unix))]
        {
            builder.create(dir)?;
        }
        let text = serde_json::to_string_pretty(tokens).map_err(std::io::Error::other)?;
        // Write a private temporary file, then move it into place.
        let temp = dir.join(format!(".tokens-{}.tmp", std::process::id()));
        let _ = std::fs::remove_file(&temp);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        {
            use std::io::Write;
            let mut file = options.open(&temp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        std::fs::rename(&temp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&temp);
        })
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.read().remove(key)
    }

    pub fn set(&self, key: &str, token: &str) -> std::io::Result<()> {
        let mut tokens = self.read();
        tokens.insert(key.to_string(), token.to_string());
        self.write(&tokens)
    }

    pub fn delete(&self, key: &str) {
        let mut tokens = self.read();
        if tokens.remove(key).is_some() {
            let _ = self.write(&tokens);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_file_is_private_and_keeps_entries_apart() {
        let dir = std::env::temp_dir().join(format!("pebble-mcp-tokens-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("pebble-mcp").join("tokens.json");
        let file = TokenFile::new(Some(path.clone()));
        assert_eq!(file.get("a|Claude"), None);
        file.set("a|Claude", "t1").unwrap();
        file.set("a|Cursor", "t2").unwrap();
        assert_eq!(file.get("a|Claude").as_deref(), Some("t1"));
        file.delete("a|Claude");
        assert_eq!(file.get("a|Claude"), None);
        assert_eq!(file.get("a|Cursor").as_deref(), Some("t2"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode =
                |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(path.parent().unwrap()), 0o700);
        }
        assert!(TokenFile::new(None).set("x", "y").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
