//! One-time fixes for the Linux rename: the package and its launcher file are
//! now `pebble-mail` / `Pebble Mail.desktop` (see tauri.linux.conf.json).
//!
//! The decisions take their inputs (environment, file contents, an exists
//! check) as arguments, so the tests run on every platform; only the calls
//! that read the real environment are Linux-only.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;

const MAILTO: &str = "x-scheme-handler/mailto";
const OLD_DESKTOP: &str = "Pebble.desktop";
const NEW_DESKTOP: &str = "Pebble Mail.desktop";

/// The first mailto handler in a mimeapps.list's `[Default Applications]` section.
fn mailto_default(mimeapps: &str) -> Option<&str> {
    let mut in_defaults = false;
    for line in mimeapps.lines().map(str::trim) {
        if line.starts_with('[') {
            in_defaults = line == "[Default Applications]";
            continue;
        }
        let value = line
            .strip_prefix(MAILTO)
            .and_then(|rest| rest.trim_start().strip_prefix('='));
        if let (true, Some(value)) = (in_defaults, value) {
            return value.split(';').map(str::trim).find(|v| !v.is_empty());
        }
    }
    None
}

/// An environment variable, with an empty value counted as unset (as the XDG
/// Base Directory spec does).
fn env_var(var: &impl Fn(&str) -> Option<OsString>, name: &str) -> Option<OsString> {
    var(name).filter(|value| !value.is_empty())
}

fn user_mimeapps_list(var: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let config = env_var(var, "XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env_var(var, "HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(config.join("mimeapps.list"))
}

/// Whether Pebble runs from an AppImage. Its AppRun prepends the image's own
/// `usr/share`, which ships `Pebble Mail.desktop`, to `XDG_DATA_DIRS`
/// (linuxdeploy-plugin-gtk), so nothing there says what is installed.
fn in_appimage(var: &impl Fn(&str) -> Option<OsString>) -> bool {
    env_var(var, "APPIMAGE").is_some() || env_var(var, "APPDIR").is_some()
}

/// The `applications` directories launchers are installed in: `$XDG_DATA_HOME`
/// (else `~/.local/share`), then each `$XDG_DATA_DIRS` entry (else
/// `/usr/local/share:/usr/share`). Anything under `$APPDIR` is the AppImage's
/// own copy, not an installed launcher, so it's left out.
fn applications_dirs(var: &impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let data_home = env_var(var, "XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            env_var(var, "HOME").map(|home| PathBuf::from(home).join(".local").join("share"))
        });
    let data_dirs: Vec<PathBuf> = match env_var(var, "XDG_DATA_DIRS") {
        // ':'-separated on Linux, as the spec says.
        Some(dirs) => std::env::split_paths(&dirs).collect(),
        None => vec!["/usr/local/share".into(), "/usr/share".into()],
    };
    let appdir = env_var(var, "APPDIR").map(PathBuf::from);
    data_home
        .into_iter()
        .chain(data_dirs)
        // The spec says to ignore relative entries; this also drops empty ones.
        .filter(|dir| dir.has_root())
        .filter(|dir| {
            !appdir
                .as_ref()
                .is_some_and(|appdir| dir.starts_with(appdir))
        })
        .map(|dir| dir.join("applications"))
        .collect()
}

/// Point a mailto default that still names the old launcher file at the new
/// one. Reads mimeapps.list directly: `xdg-mime query` skips an entry whose
/// file no longer exists (GNOME reports a fallback app instead).
// shortcut: only the user's mimeapps.list, not desktop-specific ones
// (gnome-mimeapps.list…); extend if someone's default lives there.
#[cfg(target_os = "linux")]
pub fn migrate_mailto_default() {
    migrate_mailto_default_in(|name| std::env::var_os(name), || Command::new("xdg-mime"));
}

/// Makes the move only after a package upgrade: `Pebble Mail.desktop` is
/// installed and `Pebble.desktop` is gone. A default that still works, like a
/// hand-made `Pebble.desktop` for an AppImage, is left alone, and nothing is
/// changed when running from an AppImage.
fn migrate_mailto_default_in(
    var: impl Fn(&str) -> Option<OsString>,
    xdg_mime: impl FnOnce() -> Command,
) -> bool {
    if in_appimage(&var) {
        return false;
    }
    let Some(contents) =
        user_mimeapps_list(&var).and_then(|path| std::fs::read_to_string(path).ok())
    else {
        return false;
    };
    if mailto_default(&contents) != Some(OLD_DESKTOP) {
        return false;
    }
    let dirs = applications_dirs(&var);
    let installed = |name: &str| dirs.iter().any(|dir| dir.join(name).exists());
    if !installed(NEW_DESKTOP) || installed(OLD_DESKTOP) {
        tracing::debug!(
            "Left the mailto default at {OLD_DESKTOP}: {NEW_DESKTOP} isn't installed, \
             or {OLD_DESKTOP} still is"
        );
        return false;
    }
    match xdg_mime().args(["default", NEW_DESKTOP, MAILTO]).status() {
        Ok(status) if status.success() => {
            tracing::info!("Moved the mailto default from {OLD_DESKTOP} to {NEW_DESKTOP}");
            true
        }
        Ok(status) => {
            tracing::warn!("xdg-mime exited with {status} while moving the mailto default");
            false
        }
        Err(e) => {
            tracing::warn!("Could not run xdg-mime to move the mailto default: {e}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::Path;

    #[test]
    fn reads_the_mailto_default_only_from_default_applications() {
        let list = "[Added Associations]\nx-scheme-handler/mailto=Other.desktop;\n\n\
                    [Default Applications]\ntext/html=firefox.desktop\n\
                    x-scheme-handler/mailto = Pebble.desktop;thunderbird.desktop;\n";
        assert_eq!(mailto_default(list), Some("Pebble.desktop"));
        assert_eq!(
            mailto_default("[Added Associations]\nx-scheme-handler/mailto=Pebble.desktop\n"),
            None
        );
        assert_eq!(
            mailto_default("[Default Applications]\nx-scheme-handler/mailtox=Pebble.desktop\n"),
            None
        );
    }

    fn env(pairs: &[(&'static str, OsString)]) -> HashMap<&'static str, OsString> {
        pairs.iter().cloned().collect()
    }

    fn lookup<'a>(
        env: &'a HashMap<&'static str, OsString>,
    ) -> impl Fn(&str) -> Option<OsString> + 'a {
        |name: &str| env.get(name).cloned()
    }

    #[test]
    fn searches_the_xdg_application_dirs() {
        let defaults = env(&[("HOME", "/home/u".into())]);
        assert_eq!(
            applications_dirs(&lookup(&defaults)),
            [
                Path::new("/home/u").join(".local").join("share"),
                PathBuf::from("/usr/local/share"),
                PathBuf::from("/usr/share"),
            ]
            .map(|dir| dir.join("applications"))
        );

        let data_dirs = std::env::join_paths(["/opt/share", "", "relative/share", "/usr/share"]);
        let set = env(&[
            ("HOME", "/home/u".into()),
            ("XDG_DATA_HOME", "/data".into()),
            ("XDG_DATA_DIRS", data_dirs.unwrap()),
        ]);
        assert_eq!(
            applications_dirs(&lookup(&set)),
            ["/data", "/opt/share", "/usr/share"].map(|dir| Path::new(dir).join("applications"))
        );
    }

    #[test]
    fn leaves_the_appimage_dir_out_of_the_search() {
        let data_dirs = std::env::join_paths(["/tmp/.mount_PebbleX/usr/share", "/usr/share"]);
        let appimage = env(&[
            ("XDG_DATA_HOME", "/data".into()),
            ("XDG_DATA_DIRS", data_dirs.unwrap()),
            ("APPDIR", "/tmp/.mount_PebbleX".into()),
        ]);
        assert_eq!(
            applications_dirs(&lookup(&appimage)),
            ["/data", "/usr/share"].map(|dir| Path::new(dir).join("applications"))
        );
    }

    /// A scratch config dir, data home and data dir; removed when dropped.
    struct Scratch {
        root: PathBuf,
    }

    impl Scratch {
        fn new(test: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "pebble-linux-migration-{test}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            for dir in ["config", "data-home/applications", "data-dir/applications"] {
                std::fs::create_dir_all(root.join(dir)).unwrap();
            }
            Self { root }
        }

        fn env(&self) -> HashMap<&'static str, OsString> {
            env(&[
                ("XDG_CONFIG_HOME", self.root.join("config").into()),
                ("XDG_DATA_HOME", self.root.join("data-home").into()),
                (
                    "XDG_DATA_DIRS",
                    std::env::join_paths([self.root.join("data-dir")]).unwrap(),
                ),
            ])
        }

        fn set_mailto_default(&self, desktop: &str) {
            let list = format!("[Default Applications]\nx-scheme-handler/mailto={desktop}\n");
            std::fs::write(self.root.join("config/mimeapps.list"), list).unwrap();
        }

        fn mailto_default(&self) -> Option<String> {
            let list = std::fs::read_to_string(self.root.join("config/mimeapps.list")).unwrap();
            mailto_default(&list).map(str::to_owned)
        }

        /// Installs a launcher in `data-home` or `data-dir`.
        fn install(&self, data: &str, desktop: &str) {
            let entry = "[Desktop Entry]\nType=Application\nName=Pebble\nExec=true %u\n\
                         MimeType=x-scheme-handler/mailto;\n";
            std::fs::write(
                self.root.join(data).join("applications").join(desktop),
                entry,
            )
            .unwrap();
        }

        /// The real xdg-mime, writing to this scratch config.
        fn xdg_mime(&self) -> Command {
            let mut command = Command::new("xdg-mime");
            command.envs(self.env());
            command
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn no_xdg_mime() -> Command {
        panic!("the mailto default must be left alone");
    }

    /// Runs the real xdg-mime against a scratch config directory; skipped
    /// where xdg-utils isn't installed.
    #[test]
    fn moves_only_an_old_pebble_default() {
        if Command::new("xdg-mime").arg("--version").output().is_err() {
            return;
        }
        let scratch = Scratch::new("moves");
        // After a package upgrade: the new launcher is installed, the old one gone.
        scratch.install("data-dir", NEW_DESKTOP);

        scratch.set_mailto_default("thunderbird.desktop");
        assert!(!migrate_mailto_default_in(
            lookup(&scratch.env()),
            no_xdg_mime
        ));
        assert_eq!(
            scratch.mailto_default().as_deref(),
            Some("thunderbird.desktop")
        );

        scratch.set_mailto_default(OLD_DESKTOP);
        assert!(migrate_mailto_default_in(lookup(&scratch.env()), || {
            scratch.xdg_mime()
        }));
        assert_eq!(scratch.mailto_default().as_deref(), Some(NEW_DESKTOP));
    }

    #[test]
    fn runs_xdg_mime_after_a_package_upgrade() {
        let scratch = Scratch::new("upgrade");
        scratch.set_mailto_default(OLD_DESKTOP);
        scratch.install("data-dir", NEW_DESKTOP);

        let ran = std::cell::Cell::new(false);
        // Only whether it runs matters here, so a command that can't start.
        migrate_mailto_default_in(lookup(&scratch.env()), || {
            ran.set(true);
            Command::new("pebble-test-no-such-command")
        });
        assert!(ran.get());
    }

    #[test]
    fn keeps_the_default_when_the_new_launcher_is_missing() {
        let scratch = Scratch::new("no-new-launcher");
        scratch.set_mailto_default(OLD_DESKTOP);

        assert!(!migrate_mailto_default_in(
            lookup(&scratch.env()),
            no_xdg_mime
        ));
        assert_eq!(scratch.mailto_default().as_deref(), Some(OLD_DESKTOP));
    }

    #[test]
    fn keeps_the_default_while_the_old_launcher_exists() {
        let scratch = Scratch::new("old-launcher");
        scratch.set_mailto_default(OLD_DESKTOP);
        scratch.install("data-dir", NEW_DESKTOP);
        // A hand-made launcher, e.g. for an AppImage.
        scratch.install("data-home", OLD_DESKTOP);

        assert!(!migrate_mailto_default_in(
            lookup(&scratch.env()),
            no_xdg_mime
        ));
        assert_eq!(scratch.mailto_default().as_deref(), Some(OLD_DESKTOP));
    }

    #[test]
    fn skips_the_migration_inside_an_appimage() {
        let scratch = Scratch::new("appimage");
        scratch.set_mailto_default(OLD_DESKTOP);
        scratch.install("data-dir", NEW_DESKTOP);

        for (name, value) in [
            ("APPIMAGE", "/home/u/Apps/pebble-mail.AppImage"),
            ("APPDIR", "/tmp/.mount_PebbleX"),
        ] {
            let mut env = scratch.env();
            env.insert(name, value.into());
            assert!(!migrate_mailto_default_in(lookup(&env), no_xdg_mime));
        }
        assert_eq!(scratch.mailto_default().as_deref(), Some(OLD_DESKTOP));
    }
}
