use crate::commands::network::get_global_proxy_raw;
use crate::state::AppState;
use pebble_translate::TranslateService;
use semver::Version;
use serde::Serialize;
use std::time::Duration;
use tauri::State;

const LATEST_RELEASE_API: &str = "https://api.github.com/repos/QingJ01/Pebble/releases/latest";
const RELEASES_PAGE: &str = "https://github.com/QingJ01/Pebble/releases";
/// A check that can't reach GitHub gives up instead of spinning on.
const UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, PartialEq, Serialize)]
pub struct UpdateInfo {
    /// The version this copy of Pebble is.
    pub current_version: String,
    pub latest_version: String,
    pub release_url: String,
    pub is_newer: bool,
}

/// Compare the latest GitHub release with this build. Both must be
/// `MAJOR.MINOR.PATCH` (release tags are `vX.Y.Z`); anything else is an
/// error, never a reported update.
fn update_info(release: &serde_json::Value, current: &str) -> Result<UpdateInfo, String> {
    let tag = release["tag_name"]
        .as_str()
        .ok_or("GitHub's reply has no release tag")?;
    let latest = tag.trim_start_matches('v');
    let latest_version = Version::parse(latest)
        .map_err(|_| format!("The latest release has an unexpected tag: {tag}"))?;
    let current_version = Version::parse(current)
        .map_err(|_| format!("This build has an unexpected version: {current}"))?;
    // Only Pebble's own release pages are opened from here.
    let release_url = release["html_url"]
        .as_str()
        .filter(|url| url.starts_with(&format!("{RELEASES_PAGE}/")))
        .unwrap_or(RELEASES_PAGE)
        .to_string();
    Ok(UpdateInfo {
        is_newer: latest_version > current_version,
        current_version: current.to_string(),
        latest_version: latest.to_string(),
        release_url,
    })
}

/// Ask GitHub for the latest release. Goes through the global proxy, like
/// Pebble's other requests.
async fn latest_release(
    client: &reqwest::Client,
    url: &str,
    timeout: Duration,
) -> Result<serde_json::Value, String> {
    let response = client
        .get(url)
        .header(reqwest::header::USER_AGENT, "Pebble-Email-Client")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .timeout(timeout)
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                "GitHub didn't answer in time".to_string()
            } else {
                format!("Couldn't reach GitHub: {}", e.without_url())
            }
        })?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("GitHub answered HTTP {status}"));
    }
    response
        .json()
        .await
        .map_err(|e| format!("GitHub's reply couldn't be read: {}", e.without_url()))
}

/// Check GitHub for a newer Pebble release than this build.
#[tauri::command]
pub async fn check_for_update(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<UpdateInfo, String> {
    let proxy = get_global_proxy_raw(&state.crypto, &state.store).map_err(|e| e.to_string())?;
    let client =
        TranslateService::http_client_with_proxy(proxy.as_ref()).map_err(|e| e.to_string())?;
    let release = latest_release(&client, LATEST_RELEASE_API, UPDATE_CHECK_TIMEOUT).await?;
    update_info(&release, &app.package_info().version.to_string())
}

#[tauri::command]
pub fn open_default_mail_settings() -> Result<(), String> {
    #[cfg(windows)]
    {
        register_as_mail_client()?;
        opener::open("ms-settings:defaultapps").map_err(|e| format!("Failed to open settings: {e}"))
    }
    #[cfg(not(windows))]
    {
        Err("This feature is only available on Windows".to_string())
    }
}

#[cfg(windows)]
fn register_as_mail_client() -> Result<(), String> {
    use windows_registry::CURRENT_USER;

    let exe_path = tauri::utils::platform::current_exe()
        .map_err(|e| format!("Failed to get exe path: {e}"))?;
    let exe = exe_path.to_string_lossy();
    let open_cmd = format!("\"{exe}\" \"%1\"");

    // Register as a mail client
    let client_key = CURRENT_USER
        .create(r"SOFTWARE\Clients\Mail\Pebble")
        .map_err(|e| e.to_string())?;
    client_key
        .set_string("", "Pebble")
        .map_err(|e| e.to_string())?;

    let shell_key = CURRENT_USER
        .create(r"SOFTWARE\Clients\Mail\Pebble\shell\open\command")
        .map_err(|e| e.to_string())?;
    shell_key
        .set_string("", format!("\"{exe}\""))
        .map_err(|e| e.to_string())?;

    // Register capabilities
    let caps_key = CURRENT_USER
        .create(r"SOFTWARE\Clients\Mail\Pebble\Capabilities")
        .map_err(|e| e.to_string())?;
    caps_key
        .set_string("ApplicationName", "Pebble")
        .map_err(|e| e.to_string())?;
    caps_key
        .set_string("ApplicationDescription", "Pebble Email Client")
        .map_err(|e| e.to_string())?;

    let url_key = CURRENT_USER
        .create(r"SOFTWARE\Clients\Mail\Pebble\Capabilities\UrlAssociations")
        .map_err(|e| e.to_string())?;
    url_key
        .set_string("mailto", "Pebble.Url.mailto")
        .map_err(|e| e.to_string())?;

    // Register mailto protocol handler class
    let class_key = CURRENT_USER
        .create(r"SOFTWARE\Classes\Pebble.Url.mailto")
        .map_err(|e| e.to_string())?;
    class_key
        .set_string("", "Pebble Email URL")
        .map_err(|e| e.to_string())?;
    class_key
        .set_string("URL Protocol", "")
        .map_err(|e| e.to_string())?;

    let class_cmd_key = CURRENT_USER
        .create(r"SOFTWARE\Classes\Pebble.Url.mailto\shell\open\command")
        .map_err(|e| e.to_string())?;
    class_cmd_key
        .set_string("", &open_cmd)
        .map_err(|e| e.to_string())?;

    // Register in RegisteredApplications
    let reg_apps_key = CURRENT_USER
        .create(r"SOFTWARE\RegisteredApplications")
        .map_err(|e| e.to_string())?;
    reg_apps_key
        .set_string("Pebble", r"SOFTWARE\Clients\Mail\Pebble\Capabilities")
        .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub fn sync_titlebar_theme(window: tauri::WebviewWindow, theme: String) -> Result<(), String> {
    use tauri::window::Color;

    let color = match theme.as_str() {
        "dark" => Color(0x1e, 0x1e, 0x1e, 0xff),
        _ => Color(0xf8, 0xf7, 0xf5, 0xff),
    };
    window
        .set_background_color(Some(color))
        .map_err(|e| format!("Failed to set background color: {e}"))
}

#[tauri::command]
pub fn open_external_url(url: String) -> Result<(), String> {
    // Only allow safe URL schemes to prevent command injection via opener::open / ShellExecuteW
    if !url.starts_with("https://") && !url.starts_with("http://") && !url.starts_with("mailto:") {
        return Err("Only https://, http://, and mailto: URLs are permitted".to_string());
    }
    opener::open(&url).map_err(|e| format!("Failed to open URL: {e}"))
}

#[tauri::command]
pub fn health_check(state: State<'_, AppState>) -> Result<String, String> {
    match state.store.list_accounts() {
        Ok(accounts) => Ok(format!(
            "Pebble is healthy. {} account(s) configured.",
            accounts.len()
        )),
        Err(e) => Err(format!("Health check failed: {}", e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(tag: &str) -> serde_json::Value {
        json!({"tag_name": tag, "html_url": format!("{RELEASES_PAGE}/tag/{tag}")})
    }

    #[test]
    fn only_a_higher_version_is_an_update() {
        let newer = update_info(&release("v0.4.0"), "0.3.0").unwrap();
        assert!(newer.is_newer);
        assert_eq!(newer.latest_version, "0.4.0");
        assert_eq!(newer.current_version, "0.3.0");
        assert_eq!(newer.release_url, format!("{RELEASES_PAGE}/tag/v0.4.0"));

        assert!(!update_info(&release("v0.3.0"), "0.3.0").unwrap().is_newer);
        assert!(!update_info(&release("v0.2.9"), "0.3.0").unwrap().is_newer);
        assert!(update_info(&release("v0.10.0"), "0.9.1").unwrap().is_newer);
    }

    #[test]
    fn unreadable_versions_are_errors_not_updates() {
        assert!(update_info(&release("nightly"), "0.3.0").is_err());
        // The old check called this an update: the strings differ.
        assert!(update_info(&release("v0.3.0"), "").is_err());
        assert!(update_info(&json!({"html_url": RELEASES_PAGE}), "0.3.0").is_err());
    }

    #[test]
    fn only_pebble_release_pages_are_opened() {
        let mut elsewhere = release("v0.4.0");
        elsewhere["html_url"] = json!("https://example.com/pebble/releases/tag/v0.4.0");
        assert_eq!(
            update_info(&elsewhere, "0.3.0").unwrap().release_url,
            RELEASES_PAGE
        );
        let mut lookalike = release("v0.4.0");
        lookalike["html_url"] = json!("https://github.com/QingJ01/Pebble/releases.evil.example/x");
        assert_eq!(
            update_info(&lookalike, "0.3.0").unwrap().release_url,
            RELEASES_PAGE
        );
    }

    /// A local stand-in for GitHub: answers once with `status` and `body`
    /// after `delay`, and returns the request it got.
    async fn github(
        status: u16,
        body: &str,
        delay: Duration,
    ) -> (String, tokio::task::JoinHandle<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/repos/QingJ01/Pebble/releases/latest",
            listener.local_addr().unwrap()
        );
        let body = body.to_string();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0u8; 4096];
            let n = stream.read(&mut request).await.unwrap();
            tokio::time::sleep(delay).await;
            let reply = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes()).await;
            String::from_utf8_lossy(&request[..n]).to_string()
        });
        (url, server)
    }

    #[tokio::test]
    async fn github_is_asked_with_a_user_agent() {
        let client = TranslateService::http_client_with_proxy(None).unwrap();
        let (url, server) = github(200, r#"{"tag_name":"v0.4.0"}"#, Duration::ZERO).await;
        let release = latest_release(&client, &url, UPDATE_CHECK_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(release["tag_name"], "v0.4.0");
        let request = server.await.unwrap().to_ascii_lowercase();
        assert!(
            request.contains("user-agent: pebble-email-client"),
            "{request}"
        );

        let (url, _) = github(403, r#"{"message":"rate limited"}"#, Duration::ZERO).await;
        let error = latest_release(&client, &url, UPDATE_CHECK_TIMEOUT)
            .await
            .unwrap_err();
        assert!(error.contains("403"), "{error}");
    }

    #[tokio::test]
    async fn a_check_that_gets_no_answer_gives_up() {
        let client = TranslateService::http_client_with_proxy(None).unwrap();
        let (url, _server) = github(200, "{}", Duration::from_secs(30)).await;
        let error = latest_release(&client, &url, Duration::from_millis(200))
            .await
            .unwrap_err();
        assert!(error.contains("in time"), "{error}");
    }
}
