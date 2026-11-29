//! Making sure both ends of the local connection belong to the same user.
//!
//! - **Unix**: the socket lives in a folder only the user can write to
//!   ([`prepare_socket_dir`]); the bridge checks that the process listening
//!   on it runs as the same user ([`check_unix_peer`]) before it sends a
//!   token.
//! - **Windows**: the pipe name carries the user's SID, the pipe is created
//!   with a DACL that only lets the user (and SYSTEM) open it
//!   ([`create_private_pipe`]), and the bridge checks that the process
//!   serving the pipe runs as the same user ([`check_pipe_server`]).
//!
//! What this can't do: any program running as the same user can read
//! Pebble's data and pretend to be any MCP client, so a token only proves
//! "a program of this user that the user once approved", never which app.

use std::time::{Duration, Instant};

/// Message prefix for an endpoint that failed the same-user check; the
/// bridge shows it instead of "Pebble isn't reachable".
pub const UNTRUSTED: &str = "Refused to talk to the program at Pebble's address";

/// Windows' ERROR_PIPE_BUSY: every pipe instance is taken for the moment.
pub const ERROR_PIPE_BUSY: i32 = 231;

/// Run `open` until it stops failing with "pipe busy", for up to `budget`.
/// Pebble creates the next pipe instance right after a client connects, so
/// a second client arriving in that gap only has to wait a moment.
pub async fn retry_while_busy<T>(
    mut open: impl FnMut() -> std::io::Result<T>,
    budget: Duration,
) -> std::io::Result<T> {
    let deadline = Instant::now() + budget;
    loop {
        match open() {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            other => return other,
        }
    }
}

#[cfg(unix)]
pub fn current_uid() -> u32 {
    // SAFETY: getuid has no preconditions and can't fail.
    unsafe { libc::getuid() }
}

/// Create the socket's folder if needed (0700), and make sure nobody else
/// can put a socket there: it must be a real folder owned by this user and
/// writable by no one else. A folder of ours that others may write to is
/// tightened; one owned by someone else is refused.
#[cfg(unix)]
pub fn prepare_socket_dir(dir: &std::path::Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    if let Err(e) = builder.create(dir) {
        return Err(format!(
            "can't create the folder for Pebble's MCP socket ({e})"
        ));
    }
    let meta = std::fs::symlink_metadata(dir)
        .map_err(|e| format!("can't check the folder for Pebble's MCP socket ({e})"))?;
    if !meta.file_type().is_dir() {
        return Err("the folder for Pebble's MCP socket isn't a real folder".into());
    }
    if meta.uid() != current_uid() {
        return Err(
            "the folder for Pebble's MCP socket belongs to another user; MCP stays off".into(),
        );
    }
    if meta.mode() & 0o022 != 0 {
        let mode = meta.mode() & 0o7777 & !0o022;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode))
            .map_err(|e| format!("can't protect the folder for Pebble's MCP socket ({e})"))?;
    }
    Ok(())
}

/// A per-user private folder for the socket when the data folder's path is
/// too long for a Unix socket: `$XDG_RUNTIME_DIR` when set, otherwise
/// `pebble-mcp-<uid>` in the system's temporary folder (created 0700 and
/// checked by [`prepare_socket_dir`] before use, never used directly).
#[cfg(unix)]
pub fn private_runtime_dir() -> std::path::PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => std::path::PathBuf::from(dir).join("pebble-mcp"),
        _ => std::env::temp_dir().join(format!("pebble-mcp-{}", current_uid())),
    }
}

/// The bridge's check before it sends a token: the listening process must
/// run as this user.
#[cfg(unix)]
pub fn check_unix_peer(stream: &tokio::net::UnixStream) -> Result<(), String> {
    let cred = stream
        .peer_cred()
        .map_err(|e| format!("{UNTRUSTED}: can't tell who is listening ({e})"))?;
    peer_uid_matches(cred.uid())
}

#[cfg(unix)]
pub fn peer_uid_matches(uid: u32) -> Result<(), String> {
    if uid == current_uid() {
        Ok(())
    } else {
        Err(format!(
            "{UNTRUSTED}: it belongs to another user of this computer. Open Pebble and turn MCP off and on again."
        ))
    }
}

/// The executable of a running process, when the system says.
pub fn process_path(pid: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/exe"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    }
    #[cfg(target_os = "macos")]
    {
        let mut buf = vec![0u8; 4096];
        // SAFETY: the buffer is valid for its whole length.
        let len = unsafe {
            libc::proc_pidpath(
                pid as libc::c_int,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len() as u32,
            )
        };
        if len <= 0 {
            return None;
        }
        buf.truncate(len as usize);
        Some(String::from_utf8_lossy(&buf).into_owned())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        None
    }
}

/// The parent of a running process, when the system says.
pub fn parent_pid(pid: u32) -> Option<u32> {
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // "pid (comm) state ppid …"; comm may contain spaces or ')'.
        let rest = &stat[stat.rfind(')')? + 1..];
        rest.split_whitespace().nth(1)?.parse().ok()
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: proc_bsdinfo is plain data; the size passed matches it.
        unsafe {
            let mut info: libc::proc_bsdinfo = std::mem::zeroed();
            let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
            let got = libc::proc_pidinfo(
                pid as libc::c_int,
                libc::PROC_PIDTBSDINFO,
                0,
                &mut info as *mut _ as *mut libc::c_void,
                size,
            );
            (got == size).then_some(info.pbi_ppid)
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        None
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        EqualSid, GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    /// The TOKEN_USER of a process, as the raw buffer Windows filled.
    pub(super) fn token_user(process: HANDLE) -> Option<Vec<u8>> {
        // SAFETY: handles are checked and closed; buffers are sized by the
        // first GetTokenInformation call.
        unsafe {
            let mut token: HANDLE = null_mut();
            if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
                return None;
            }
            let mut len = 0u32;
            GetTokenInformation(token, TokenUser, null_mut(), 0, &mut len);
            let mut buf = vec![0u8; len.max(1) as usize];
            let ok = GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr() as *mut c_void,
                len,
                &mut len,
            ) != 0;
            CloseHandle(token);
            (ok && buf.len() >= std::mem::size_of::<TOKEN_USER>()).then_some(buf)
        }
    }

    fn sid_of(buf: &[u8]) -> *mut c_void {
        // SAFETY: `buf` came from GetTokenInformation(TokenUser).
        unsafe { (*(buf.as_ptr() as *const TOKEN_USER)).User.Sid }
    }

    /// This user's SID as text ("S-1-5-21-…").
    pub fn current_user_sid() -> Option<String> {
        // SAFETY: GetCurrentProcess returns a pseudo handle that needs no
        // closing; the string Windows allocates is freed with LocalFree.
        unsafe {
            let buf = token_user(GetCurrentProcess())?;
            let mut text: *mut u16 = null_mut();
            if ConvertSidToStringSidW(sid_of(&buf), &mut text) == 0 || text.is_null() {
                return None;
            }
            let mut len = 0;
            while *text.add(len) != 0 {
                len += 1;
            }
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text as *mut c_void);
            Some(sid)
        }
    }

    /// Whether `process` runs as the same user as this one.
    pub(super) fn same_user(process: HANDLE) -> bool {
        // SAFETY: see token_user.
        unsafe {
            let (Some(ours), Some(theirs)) = (token_user(GetCurrentProcess()), token_user(process))
            else {
                return false;
            };
            EqualSid(sid_of(&ours), sid_of(&theirs)) != 0
        }
    }

    /// Whether process `pid` runs as the same user as this one.
    pub(super) fn pid_is_same_user(pid: u32) -> bool {
        // SAFETY: the handle is checked and closed.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return false;
            }
            let same = same_user(process);
            CloseHandle(process);
            same
        }
    }

    /// Create a pipe instance only this user and SYSTEM may open.
    pub fn create_private_pipe(
        options: &tokio::net::windows::named_pipe::ServerOptions,
        name: &str,
    ) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
        let sid = current_user_sid()
            .ok_or_else(|| std::io::Error::other("can't find the current user"))?;
        // Protected DACL: full access for SYSTEM and this user, nobody else.
        let sddl: Vec<u16> = format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: the descriptor Windows allocates lives until LocalFree,
        // after the pipe was created with it.
        unsafe {
            let mut descriptor: *mut c_void = null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            let mut attributes = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let created = options.create_with_security_attributes_raw(
                name,
                &mut attributes as *mut SECURITY_ATTRIBUTES as *mut c_void,
            );
            LocalFree(descriptor);
            created
        }
    }
}

#[cfg(windows)]
pub use win::{create_private_pipe, current_user_sid};

/// The bridge's check before it sends a token: the process serving the
/// pipe must run as this user.
#[cfg(windows)]
pub fn check_pipe_server(
    client: &tokio::net::windows::named_pipe::NamedPipeClient,
) -> Result<(), String> {
    use std::os::windows::io::AsRawHandle;
    let mut pid = 0u32;
    // SAFETY: the handle belongs to `client`, which outlives the call.
    let ok = unsafe {
        windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId(
            client.as_raw_handle() as windows_sys::Win32::Foundation::HANDLE,
            &mut pid,
        )
    } != 0;
    if ok && win::pid_is_same_user(pid) {
        Ok(())
    } else {
        Err(format!(
            "{UNTRUSTED}: it doesn't run as this user. Open Pebble and turn MCP off and on again."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn busy_pipes_are_retried_briefly_then_given_up() {
        let tries = AtomicUsize::new(0);
        let opened = retry_while_busy(
            || {
                if tries.fetch_add(1, Ordering::SeqCst) < 2 {
                    Err(std::io::Error::from_raw_os_error(ERROR_PIPE_BUSY))
                } else {
                    Ok("pipe")
                }
            },
            Duration::from_secs(2),
        )
        .await;
        assert_eq!(opened.unwrap(), "pipe");
        assert_eq!(tries.load(Ordering::SeqCst), 3);

        let started = Instant::now();
        let busy = retry_while_busy::<()>(
            || Err(std::io::Error::from_raw_os_error(ERROR_PIPE_BUSY)),
            Duration::from_millis(200),
        )
        .await;
        assert_eq!(busy.unwrap_err().raw_os_error(), Some(ERROR_PIPE_BUSY));
        assert!(started.elapsed() < Duration::from_secs(1));

        let other = AtomicUsize::new(0);
        let missing = retry_while_busy::<()>(
            || {
                other.fetch_add(1, Ordering::SeqCst);
                Err(std::io::Error::from(std::io::ErrorKind::NotFound))
            },
            Duration::from_secs(2),
        )
        .await;
        assert!(missing.is_err());
        assert_eq!(
            other.load(Ordering::SeqCst),
            1,
            "other errors aren't retried"
        );
    }

    #[cfg(unix)]
    #[test]
    fn socket_folders_must_be_ours_and_private() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("pebble-mcp-dir-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("a/b");
        prepare_socket_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "created private");

        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        prepare_socket_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode & 0o022, 0, "others can't write any more");

        let link = base.join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        assert!(prepare_socket_dir(&link).is_err(), "symlinks are refused");

        assert!(peer_uid_matches(current_uid()).is_ok());
        let other = peer_uid_matches(current_uid().wrapping_add(1)).unwrap_err();
        assert!(other.starts_with(UNTRUSTED));
        assert!(
            private_runtime_dir()
                .to_string_lossy()
                .contains("pebble-mcp"),
            "never the bare temp folder"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn finds_this_process_and_its_parent() {
        let me = std::process::id();
        let path = process_path(me).expect("own path");
        let exe = std::env::current_exe().unwrap();
        assert_eq!(
            std::fs::canonicalize(&path).unwrap(),
            std::fs::canonicalize(exe).unwrap()
        );
        let parent = parent_pid(me).expect("a parent");
        assert!(parent > 0 && parent != me);
    }
}
