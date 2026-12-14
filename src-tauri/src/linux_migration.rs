//! One-time fixes for the Linux rename: the package and its launcher file are
//! now `pebble-mail` / `Pebble Mail.desktop` (see tauri.linux.conf.json).
//!
//! The decisions take their inputs (environment, file contents, an exists
//! check) as arguments, so the tests run on every platform; only the calls
//! that read the real environment are Linux-only.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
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

/// The autostart entry tauri-plugin-autostart manages with `.app_name("Pebble")`
/// (lib.rs): auto-launch 0.6 writes `<home>/.config/autostart/<app_name>.desktop`,
/// ignoring `$XDG_CONFIG_HOME`.
pub fn autostart_entry(home: &Path) -> PathBuf {
    home.join(".config/autostart/Pebble.desktop")
}

/// The binary of the packages before the rename. This build never uses it: it's
/// gone, about to be removed, or Fedora's unrelated ACME test server (#114).
const OLD_BINARY: &str = "/usr/bin/pebble";

/// Whether an autostart entry should be rewritten to launch the running binary.
/// auto-launch rewrites the whole file, so that's only done when the entry
/// still launches the old `/usr/bin/pebble`, or a program that is gone (say, a
/// deleted AppImage). An entry the desktop marked as disabled (`Hidden=true`,
/// `X-GNOME-Autostart-enabled=false`…) is left alone, and so is one that still
/// works, whichever install it launches.
pub fn autostart_entry_is_stale(entry: &str, exists: impl Fn(&Path) -> bool) -> bool {
    let mut in_entry = true;
    let mut exec = None;
    for line in entry.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !in_entry {
            continue;
        }
        let (key, value) = (key.trim(), value.trim());
        let disabled = if key == "Hidden" {
            value.eq_ignore_ascii_case("true")
        } else if key.starts_with("X-") && key.ends_with("-Autostart-enabled") {
            value.eq_ignore_ascii_case("false")
        } else {
            false
        };
        if disabled {
            return false;
        }
        if key == "Exec" {
            exec = Some(value);
        }
    }
    exec.is_some_and(|exec| exec_program_is_stale(exec, &exists))
}

/// Whether an `Exec` value starts with `/usr/bin/pebble`, or with an absolute
/// program path that doesn't exist. auto-launch writes `Exec=<path> <args>`
/// unquoted, so a path with spaces (an AppImage in `~/My Apps`) is also tried
/// whole.
fn exec_program_is_stale(exec: &str, exists: &impl Fn(&Path) -> bool) -> bool {
    let (program, whole) = match exec.strip_prefix('"') {
        Some(quoted) => (quoted.split('"').next().unwrap_or_default(), None),
        None => (
            exec.split_whitespace().next().unwrap_or_default(),
            Some(exec),
        ),
    };
    program == OLD_BINARY
        || (program.starts_with('/')
            && !exists(Path::new(program))
            && !whole.is_some_and(|whole| exists(Path::new(whole))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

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

    #[test]
    fn autostart_entry_is_the_one_auto_launch_writes() {
        assert_eq!(
            autostart_entry(Path::new("/home/u")),
            Path::new("/home/u/.config/autostart/Pebble.desktop")
        );
    }

    /// An entry as auto-launch 0.6 writes it for `app_name("Pebble")`.
    fn auto_launch_entry(exec: &str) -> String {
        format!(
            "[Desktop Entry]\nType=Application\nVersion=1.0\nName=Pebble\n\
             Comment=Pebble startup script\nExec={exec} \nStartupNotify=false\nTerminal=false"
        )
    }

    fn only(paths: &'static [&'static str]) -> impl Fn(&Path) -> bool {
        move |path: &Path| paths.iter().any(|existing| path == Path::new(existing))
    }

    #[test]
    fn refreshes_an_autostart_entry_whose_program_is_gone() {
        let installed = only(&["/usr/bin/pebble-mail"]);
        assert!(autostart_entry_is_stale(
            &auto_launch_entry("/usr/bin/pebble"),
            &installed
        ));
        assert!(autostart_entry_is_stale(
            &auto_launch_entry("/home/u/Downloads/pebble-mail_0.2.2_amd64.AppImage"),
            &installed
        ));
        assert!(autostart_entry_is_stale(
            "[Desktop Entry]\nExec = \"/opt/Pebble Mail/pebble-mail\" --hidden\n",
            &installed
        ));
    }

    #[test]
    fn refreshes_an_autostart_entry_for_the_old_binary_even_if_it_exists() {
        // Fedora's ACME test server, or the old package not removed yet.
        let installed = only(&["/usr/bin/pebble", "/usr/bin/pebble-mail"]);
        assert!(autostart_entry_is_stale(
            &auto_launch_entry("/usr/bin/pebble"),
            &installed
        ));
        assert!(!autostart_entry_is_stale(
            &format!("{}\nHidden=true\n", auto_launch_entry("/usr/bin/pebble")),
            &installed
        ));
    }

    #[test]
    fn keeps_an_autostart_entry_that_still_works() {
        let installed = only(&[
            "/usr/bin/pebble-mail",
            "/home/u/My Apps/pebble-mail.AppImage",
        ]);
        assert!(!autostart_entry_is_stale(
            &auto_launch_entry("/usr/bin/pebble-mail"),
            &installed
        ));
        // Another install's entry stays with it.
        assert!(!autostart_entry_is_stale(
            &auto_launch_entry("/home/u/My Apps/pebble-mail.AppImage"),
            &installed
        ));
        assert!(!autostart_entry_is_stale(
            "[Desktop Entry]\nExec=\"/home/u/My Apps/pebble-mail.AppImage\" %u\n",
            &installed
        ));
        // Nothing to check: no Exec, or a bare command looked up on PATH.
        assert!(!autostart_entry_is_stale(
            "[Desktop Entry]\nName=Pebble\n",
            &installed
        ));
        assert!(!autostart_entry_is_stale(
            &auto_launch_entry("pebble"),
            &installed
        ));
    }

    #[test]
    fn keeps_an_autostart_entry_the_desktop_disabled() {
        let installed = only(&["/usr/bin/pebble-mail"]);
        let stale = auto_launch_entry("/usr/bin/pebble");
        for marker in [
            "Hidden=true",
            "X-GNOME-Autostart-enabled=false",
            "X-MATE-Autostart-enabled=false",
            "X-XFCE-Autostart-enabled = False",
        ] {
            assert!(
                !autostart_entry_is_stale(&format!("{stale}\n{marker}\n"), &installed),
                "{marker}"
            );
        }
        // Markers that don't disable it, or that sit outside [Desktop Entry].
        for other in [
            "Hidden=false",
            "X-GNOME-Autostart-enabled=true",
            "[Desktop Action new]\nHidden=true",
        ] {
            assert!(
                autostart_entry_is_stale(&format!("{stale}\n{other}\n"), &installed),
                "{other}"
            );
        }
    }
}
