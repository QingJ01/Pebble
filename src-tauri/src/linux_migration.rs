//! One-time fixes for the Linux rename: the package and its launcher file are
//! now `pebble-mail` / `Pebble Mail.desktop` (see tauri.linux.conf.json).
//!
//! The decisions take their inputs (environment, file contents, an exists
//! check) as arguments, so the tests run on every platform; only the calls
//! that read the real environment are Linux-only.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const MAILTO: &str = "x-scheme-handler/mailto";
const OLD_DESKTOP: &str = "Pebble.desktop";
const NEW_DESKTOP: &str = "Pebble Mail.desktop";

/// The lines of a mimeapps.list, line endings kept, each with the text after
/// the `=` when it's an `x-scheme-handler/mailto` key in `[Default Applications]`.
fn lines_with_mailto_default(mimeapps: &str) -> impl Iterator<Item = (&str, Option<&str>)> {
    let mut in_defaults = false;
    mimeapps.split_inclusive('\n').map(move |line| {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_defaults = trimmed == "[Default Applications]";
            return (line, None);
        }
        let value = line
            .split_once('=')
            .filter(|(key, _)| in_defaults && key.trim() == MAILTO)
            .map(|(_, value)| value);
        (line, value)
    })
}

/// The first mailto handler in a mimeapps.list's `[Default Applications]` section.
fn mailto_default(mimeapps: &str) -> Option<&str> {
    let value = lines_with_mailto_default(mimeapps).find_map(|(_, value)| value)?;
    value.split(';').map(str::trim).find(|v| !v.is_empty())
}

/// The mimeapps.list with `Pebble.desktop` replaced by `Pebble Mail.desktop`
/// wherever a mailto default lists it (a later item is a fallback, dead once
/// the old package is gone), every other byte kept; `None` if none lists it.
fn replace_old_mailto_default(mimeapps: &str) -> Option<String> {
    let mut replaced = false;
    let mut out = String::with_capacity(mimeapps.len() + NEW_DESKTOP.len());
    for (line, value) in lines_with_mailto_default(mimeapps) {
        let Some(value) = value else {
            out.push_str(line);
            continue;
        };
        out.push_str(&line[..line.len() - value.len()]);
        for (i, item) in value.split(';').enumerate() {
            if i > 0 {
                out.push(';');
            }
            if item.trim() == OLD_DESKTOP {
                out.push_str(&item.replacen(OLD_DESKTOP, NEW_DESKTOP, 1));
                replaced = true;
            } else {
                out.push_str(item);
            }
        }
    }
    replaced.then_some(out)
}

/// An environment variable, with an empty value counted as unset (as the XDG
/// Base Directory spec does).
fn env_var(var: &impl Fn(&str) -> Option<OsString>, name: &str) -> Option<OsString> {
    var(name).filter(|value| !value.is_empty())
}

fn config_home(var: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    env_var(var, "XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env_var(var, "HOME").map(|home| PathBuf::from(home).join(".config")))
}

fn user_mimeapps_list(var: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    config_home(var).map(|config| config.join("mimeapps.list"))
}

/// The user's desktop-specific lists: `<desktop>-mimeapps.list` in the config
/// dir for each `$XDG_CURRENT_DESKTOP` entry (':'-separated), lowercased, as
/// the MIME Applications spec says. Desktops read them before mimeapps.list,
/// so a default there wins.
fn desktop_mimeapps_lists(var: &impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let (Some(config), Some(desktops)) = (config_home(var), env_var(var, "XDG_CURRENT_DESKTOP"))
    else {
        return Vec::new();
    };
    let mut names: Vec<String> = Vec::new();
    for name in desktops.to_string_lossy().split(':') {
        let name = name.to_ascii_lowercase();
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    names
        .iter()
        .map(|name| config.join(format!("{name}-mimeapps.list")))
        .collect()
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
/// one, in the user's mimeapps.list and in their desktop-specific lists
/// (gnome-mimeapps.list…), each on its own. Reads the lists directly:
/// `xdg-mime query` skips an entry whose file no longer exists (GNOME reports a
/// fallback app instead). The system-wide lists aren't the user's, and the
/// deprecated ones in `$XDG_DATA_HOME/applications` are left out.
#[cfg(target_os = "linux")]
pub fn migrate_mailto_default() {
    migrate_mailto_default_in(|name| std::env::var_os(name), || Command::new("xdg-mime"));
}

/// Makes the move only after a package upgrade: `Pebble Mail.desktop` is
/// installed and `Pebble.desktop` is gone. A default that still works, like a
/// hand-made `Pebble.desktop` for an AppImage, is left alone, and nothing is
/// changed when running from an AppImage. mimeapps.list is changed with
/// `xdg-mime default`, which writes only that file, so a desktop-specific list
/// is rewritten in place with just the old launcher's name replaced.
fn migrate_mailto_default_in(
    var: impl Fn(&str) -> Option<OsString>,
    xdg_mime: impl FnOnce() -> Command,
) -> bool {
    if in_appimage(&var) {
        return false;
    }
    let in_mimeapps_list = user_mimeapps_list(&var)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .is_some_and(|contents| mailto_default(&contents) == Some(OLD_DESKTOP));
    let desktop_lists: Vec<(PathBuf, String)> = desktop_mimeapps_lists(&var)
        .into_iter()
        .filter_map(|path| {
            let replaced = replace_old_mailto_default(&std::fs::read_to_string(&path).ok()?)?;
            Some((path, replaced))
        })
        .collect();
    if !in_mimeapps_list && desktop_lists.is_empty() {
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
    let mut moved = false;
    for (path, replaced) in desktop_lists {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match write_atomically(&path, &replaced) {
            Ok(()) => {
                tracing::info!(
                    "Moved the mailto default in {name} from {OLD_DESKTOP} to {NEW_DESKTOP}"
                );
                moved = true;
            }
            Err(e) => tracing::warn!("Could not move the mailto default in {name}: {e}"),
        }
    }
    if in_mimeapps_list {
        moved |= set_mailto_default_with_xdg_mime(xdg_mime);
    }
    moved
}

fn set_mailto_default_with_xdg_mime(xdg_mime: impl FnOnce() -> Command) -> bool {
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

/// Replaces a file's contents through a temp file in its directory and a
/// rename, so it's never left half-written, and keeps its permissions. A
/// symlink (dotfiles, home-manager) is followed: the link stays, its target
/// changes, and a read-only target fails instead of being replaced.
fn write_atomically(path: &Path, contents: &str) -> std::io::Result<()> {
    let path = std::fs::canonicalize(path)?;
    let permissions = std::fs::metadata(&path)?.permissions();
    let mut tmp_name = OsString::from(".");
    tmp_name.push(path.file_name().unwrap_or_default());
    tmp_name.push(format!(".pebble-{}.tmp", std::process::id()));
    let tmp = path.with_file_name(tmp_name);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut file| {
            file.write_all(contents.as_bytes())?;
            file.set_permissions(permissions)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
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

    #[test]
    fn replaces_only_the_old_launcher_in_mailto_defaults() {
        let list = "# by hand\r\n[Added Associations]\r\nx-scheme-handler/mailto=Pebble.desktop;\r\n\r\n\
                    [Default Applications]\r\ntext/html=Pebble.desktop\r\n\
                    x-scheme-handler/mailto = thunderbird.desktop; Pebble.desktop ;Pebble.desktop.bak\r\n\
                    [Other]\r\nx-scheme-handler/mailto=Pebble.desktop";
        let moved = "# by hand\r\n[Added Associations]\r\nx-scheme-handler/mailto=Pebble.desktop;\r\n\r\n\
                     [Default Applications]\r\ntext/html=Pebble.desktop\r\n\
                     x-scheme-handler/mailto = thunderbird.desktop; Pebble Mail.desktop ;Pebble.desktop.bak\r\n\
                     [Other]\r\nx-scheme-handler/mailto=Pebble.desktop";
        assert_eq!(replace_old_mailto_default(list).as_deref(), Some(moved));
        assert_eq!(
            replace_old_mailto_default(
                "[Default Applications]\nx-scheme-handler/mailto=Pebble.desktop"
            )
            .as_deref(),
            Some("[Default Applications]\nx-scheme-handler/mailto=Pebble Mail.desktop")
        );
        for list in [
            "[Default Applications]\nx-scheme-handler/mailto=thunderbird.desktop;\n",
            "[Default Applications]\nx-scheme-handler/mailto=Pebble Mail.desktop;\n",
            "[Added Associations]\nx-scheme-handler/mailto=Pebble.desktop;\n",
            "[Default Applications]\n#x-scheme-handler/mailto=Pebble.desktop;\n",
        ] {
            assert_eq!(replace_old_mailto_default(list), None, "{list}");
        }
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

    #[test]
    fn finds_a_list_for_each_current_desktop() {
        let set = env(&[
            ("HOME", "/home/u".into()),
            ("XDG_CONFIG_HOME", "/config".into()),
            ("XDG_CURRENT_DESKTOP", "ubuntu:GNOME::gnome:".into()),
        ]);
        assert_eq!(
            desktop_mimeapps_lists(&lookup(&set)),
            ["ubuntu-mimeapps.list", "gnome-mimeapps.list"]
                .map(|name| Path::new("/config").join(name))
        );

        let home = env(&[
            ("HOME", "/home/u".into()),
            ("XDG_CURRENT_DESKTOP", "KDE".into()),
        ]);
        assert_eq!(
            desktop_mimeapps_lists(&lookup(&home)),
            [Path::new("/home/u")
                .join(".config")
                .join("kde-mimeapps.list")]
        );

        let no_desktop = env(&[("HOME", "/home/u".into())]);
        assert!(desktop_mimeapps_lists(&lookup(&no_desktop)).is_empty());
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

        /// The scratch environment on the given desktop(s).
        fn env_on(&self, desktops: &str) -> HashMap<&'static str, OsString> {
            let mut env = self.env();
            env.insert("XDG_CURRENT_DESKTOP", desktops.into());
            env
        }

        /// Writes a file in the config dir, dated in the past so that a rewrite
        /// shows even when the bytes come out the same.
        fn write_config(&self, name: &str, contents: &str) {
            let path = self.root.join("config").join(name);
            std::fs::write(&path, contents).unwrap();
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(LONG_AGO)
                .unwrap();
        }

        fn read_config(&self, name: &str) -> String {
            std::fs::read_to_string(self.root.join("config").join(name)).unwrap()
        }

        /// Asserts a config file still has these bytes and was never rewritten.
        fn assert_untouched(&self, name: &str, contents: &str) {
            assert_eq!(self.read_config(name), contents, "{name}");
            let modified = std::fs::metadata(self.root.join("config").join(name))
                .and_then(|meta| meta.modified())
                .unwrap();
            assert_eq!(modified, LONG_AGO, "{name} was rewritten");
        }

        /// The names in the config dir, sorted.
        fn config_names(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(self.root.join("config"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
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

    const LONG_AGO: std::time::SystemTime = std::time::UNIX_EPOCH;

    fn no_xdg_mime() -> Command {
        panic!("the mailto default must be left alone");
    }

    /// A command standing in for xdg-mime that notes it ran; it can't start.
    fn noted_xdg_mime(ran: &std::cell::Cell<bool>) -> impl FnOnce() -> Command + '_ {
        || {
            ran.set(true);
            Command::new("pebble-test-no-such-command")
        }
    }

    /// A desktop-specific list as someone might keep it by hand, and the same
    /// list after the move.
    const GNOME_LIST: &str = "# Mail and the web\n\
                              [Added Associations]\nx-scheme-handler/mailto=Pebble.desktop;\n\n\
                              [Default Applications]\ntext/html=firefox.desktop\n\
                              x-scheme-handler/mailto=Pebble.desktop;thunderbird.desktop;\n\
                              x-scheme-handler/https=firefox.desktop;\n";
    const GNOME_LIST_MOVED: &str = "# Mail and the web\n\
                                    [Added Associations]\nx-scheme-handler/mailto=Pebble.desktop;\n\n\
                                    [Default Applications]\ntext/html=firefox.desktop\n\
                                    x-scheme-handler/mailto=Pebble Mail.desktop;thunderbird.desktop;\n\
                                    x-scheme-handler/https=firefox.desktop;\n";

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
    fn moves_an_old_default_kept_in_the_desktops_own_list() {
        let scratch = Scratch::new("desktop-list");
        scratch.install("data-dir", NEW_DESKTOP);
        scratch.write_config("gnome-mimeapps.list", GNOME_LIST);
        // Only the unix permission checks below use the path.
        #[cfg(unix)]
        let list = scratch.root.join("config/gnome-mimeapps.list");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&list, std::fs::Permissions::from_mode(0o600)).unwrap();
        }

        // mimeapps.list has no old default, so xdg-mime isn't run.
        assert!(migrate_mailto_default_in(
            lookup(&scratch.env_on("GNOME")),
            no_xdg_mime
        ));
        assert_eq!(scratch.read_config("gnome-mimeapps.list"), GNOME_LIST_MOVED);
        // No temp file left behind, and no mimeapps.list made.
        assert_eq!(scratch.config_names(), ["gnome-mimeapps.list"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&list).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn moves_the_default_in_each_current_desktops_list() {
        let scratch = Scratch::new("desktop-lists");
        scratch.install("data-dir", NEW_DESKTOP);
        scratch.write_config(
            "ubuntu-mimeapps.list",
            "[Default Applications]\nx-scheme-handler/mailto=Pebble.desktop\n",
        );
        scratch.write_config("gnome-mimeapps.list", GNOME_LIST);

        assert!(migrate_mailto_default_in(
            lookup(&scratch.env_on("ubuntu:GNOME")),
            no_xdg_mime
        ));
        assert_eq!(
            scratch.read_config("ubuntu-mimeapps.list"),
            "[Default Applications]\nx-scheme-handler/mailto=Pebble Mail.desktop\n"
        );
        assert_eq!(scratch.read_config("gnome-mimeapps.list"), GNOME_LIST_MOVED);
    }

    #[test]
    fn moves_the_default_in_mimeapps_list_and_a_desktop_list() {
        let scratch = Scratch::new("both-lists");
        scratch.install("data-dir", NEW_DESKTOP);
        scratch.set_mailto_default(OLD_DESKTOP);
        scratch.write_config("gnome-mimeapps.list", GNOME_LIST);

        let ran = std::cell::Cell::new(false);
        migrate_mailto_default_in(lookup(&scratch.env_on("GNOME")), noted_xdg_mime(&ran));
        assert!(ran.get());
        assert_eq!(scratch.read_config("gnome-mimeapps.list"), GNOME_LIST_MOVED);
    }

    #[test]
    fn leaves_a_desktop_list_without_the_old_default_alone() {
        let scratch = Scratch::new("desktop-list-other");
        scratch.install("data-dir", NEW_DESKTOP);
        let list = "[Added Associations]\nx-scheme-handler/mailto=Pebble.desktop;\n\n\
                    [Default Applications]\nx-scheme-handler/mailto=thunderbird.desktop;\n";
        scratch.write_config("gnome-mimeapps.list", list);
        let env = scratch.env_on("GNOME");

        assert!(!migrate_mailto_default_in(lookup(&env), no_xdg_mime));
        scratch.assert_untouched("gnome-mimeapps.list", list);

        // An old default in mimeapps.list still moves, on its own.
        scratch.set_mailto_default(OLD_DESKTOP);
        let ran = std::cell::Cell::new(false);
        migrate_mailto_default_in(lookup(&env), noted_xdg_mime(&ran));
        assert!(ran.get());
        scratch.assert_untouched("gnome-mimeapps.list", list);
    }

    #[test]
    fn keeps_a_desktop_lists_default_unless_after_a_package_upgrade() {
        let scratch = Scratch::new("desktop-list-guards");
        scratch.write_config("gnome-mimeapps.list", GNOME_LIST);
        let env = scratch.env_on("GNOME");

        // The new launcher isn't installed.
        assert!(!migrate_mailto_default_in(lookup(&env), no_xdg_mime));
        scratch.assert_untouched("gnome-mimeapps.list", GNOME_LIST);

        // The old launcher still is: a hand-made one, e.g. for an AppImage.
        scratch.install("data-dir", NEW_DESKTOP);
        scratch.install("data-home", OLD_DESKTOP);
        assert!(!migrate_mailto_default_in(lookup(&env), no_xdg_mime));
        scratch.assert_untouched("gnome-mimeapps.list", GNOME_LIST);

        // With the old launcher gone, running from an AppImage still stops it.
        std::fs::remove_file(
            scratch
                .root
                .join("data-home/applications")
                .join(OLD_DESKTOP),
        )
        .unwrap();
        for (name, value) in [
            ("APPIMAGE", "/home/u/Apps/pebble-mail.AppImage"),
            ("APPDIR", "/tmp/.mount_PebbleX"),
        ] {
            let mut env = env.clone();
            env.insert(name, value.into());
            assert!(!migrate_mailto_default_in(lookup(&env), no_xdg_mime));
        }
        scratch.assert_untouched("gnome-mimeapps.list", GNOME_LIST);

        // Outside one, it's a package upgrade.
        assert!(migrate_mailto_default_in(lookup(&env), no_xdg_mime));
        assert_eq!(scratch.read_config("gnome-mimeapps.list"), GNOME_LIST_MOVED);
    }

    /// A list linked from a dotfiles repo stays a link; its target changes.
    #[cfg(unix)]
    #[test]
    fn rewrites_a_symlinked_desktop_list_through_the_link() {
        let scratch = Scratch::new("desktop-list-link");
        scratch.install("data-dir", NEW_DESKTOP);
        let target = scratch.root.join("dotfiles/gnome-mimeapps.list");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, GNOME_LIST).unwrap();
        let link = scratch.root.join("config/gnome-mimeapps.list");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert!(migrate_mailto_default_in(
            lookup(&scratch.env_on("GNOME")),
            no_xdg_mime
        ));
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), GNOME_LIST_MOVED);
        assert_eq!(
            std::fs::read_dir(target.parent().unwrap()).unwrap().count(),
            1,
            "a temp file was left behind"
        );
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
