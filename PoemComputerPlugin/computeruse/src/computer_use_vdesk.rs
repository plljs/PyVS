//! Hidden-desktop sandbox for cua-driver (Windows only; stubs elsewhere).
//!
//! [`HiddenDesktop`] creates a private Win32 desktop (`WinSta0\PoemAgent-<pid>-<secs>`) that is
//! never switched to. The cua-driver `mcp` server and the apps it drives run on it, so their
//! windows are invisible to the user. Every spawned process joins one kill-on-close Job Object
//! and is torn down when the [`HiddenDesktop`] is dropped.
//!
//! Safety: this module never calls SwitchDesktop, SendInput, mouse_event, SetCursorPos,
//! SetForegroundWindow or SetThreadDesktop, so it cannot move or steal the user's input.
//!
//! The JSON-RPC framing in [`HiddenDesktopCuaTransport`] duplicates `computer_use_cua.rs` on
//! purpose (that file was off limits for this change); the two can be deduplicated later.

#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// Error text returned by every entry point on non-Windows platforms.
#[cfg(not(windows))]
pub const UNSUPPORTED_MESSAGE: &str = "hidden desktop is only supported on Windows";

/// Desktop name `PoemAgent-<pid>-<unix-secs>`. `seq > 0` appends `-<seq>` so that two desktops
/// created by one process in the same second never collide: CreateDesktopW silently opens an
/// existing desktop of the same name.
pub fn desktop_name(pid: u32, unix_secs: u64, seq: u32) -> String {
    if seq == 0 {
        format!("PoemAgent-{pid}-{unix_secs}")
    } else {
        format!("PoemAgent-{pid}-{unix_secs}-{seq}")
    }
}

/// Refuses pid 0 (System Idle) and this process itself before any handle is opened.
/// The job-membership check is the real safety boundary; this only blocks obviously wrong pids.
pub fn check_not_self_or_system_pid(pid: u32, own_pid: u32) -> Result<(), String> {
    if pid == 0 || pid == own_pid {
        return Err(format!("refusing to terminate pid {pid}"));
    }
    Ok(())
}

/// Appends one argument using the MSVCRT / CommandLineToArgvW quoting rules.
fn push_quoted_arg(out: &mut String, arg: &str) {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(ch);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
}

/// Builds a Windows command line `"exe" arg1 "arg 2"` with correct quoting.
pub fn build_command_line(exe: &str, args: &[String]) -> String {
    let mut out = String::new();
    push_quoted_arg(&mut out, exe);
    for arg in args {
        out.push(' ');
        push_quoted_arg(&mut out, arg);
    }
    out
}

/// Overlays `overrides` on `base` (names match case-insensitively) and sorts the result the way
/// Windows expects an environment block to be ordered. Invalid names (empty or containing '=')
/// are dropped.
pub fn merge_env(
    base: &[(String, String)],
    overrides: &[(String, String)],
) -> Vec<(String, String)> {
    let valid = |key: &str| !key.is_empty() && !key.contains('=');
    let mut merged: Vec<(String, String)> = base
        .iter()
        .filter(|(key, _)| valid(key.as_str()))
        .cloned()
        .collect();
    for (key, value) in overrides {
        if !valid(key.as_str()) {
            continue;
        }
        match merged
            .iter_mut()
            .find(|(existing, _)| existing.eq_ignore_ascii_case(key))
        {
            Some(entry) => entry.1 = value.clone(),
            None => merged.push((key.clone(), value.clone())),
        }
    }
    merged.sort_by_key(|(key, _)| key.to_ascii_uppercase());
    merged
}

/// Encodes entries as a UTF-16 environment block: `K=V\0K=V\0\0`. An empty list encodes as `\0\0`.
pub fn encode_env_block(entries: &[(String, String)]) -> Vec<u16> {
    let mut block: Vec<u16> = Vec::new();
    for (key, value) in entries {
        block.extend(format!("{key}={value}").encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

/// Directories searched for bare application names: the system directory first, then the
/// entries of `PATH`. The current directory is deliberately excluded so that a planted
/// `notepad.exe` in the working directory cannot be launched.
pub fn search_dirs_from_path(path_var: &str, system_dir: Option<PathBuf>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = system_dir.into_iter().collect();
    for part in path_var.split(';') {
        let trimmed = part.trim().trim_matches('"').trim();
        if !trimmed.is_empty() {
            dirs.push(PathBuf::from(trimmed));
        }
    }
    dirs
}

/// Resolves an application name or path to an executable.
///
/// * A value containing a path separator or drive colon is taken as an explicit path.
/// * A bare name is searched in `search_dirs` first, then via `app_path` (App Paths registry).
/// * A name without an extension gets `.exe` appended.
///
/// `exists` and `app_path` are injected so the lookup is testable without a filesystem or registry.
pub fn resolve_app_path(
    name: &str,
    search_dirs: &[PathBuf],
    exists: impl Fn(&Path) -> bool,
    app_path: impl Fn(&str) -> Option<PathBuf>,
) -> Option<PathBuf> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let tail = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let file = if tail.contains('.') {
        name.to_string()
    } else {
        format!("{name}.exe")
    };
    if name.contains(['\\', '/', ':']) {
        let candidate = PathBuf::from(&file);
        return exists(candidate.as_path()).then_some(candidate);
    }
    search_dirs
        .iter()
        .map(|dir| {
            let dir = dir.to_string_lossy();
            PathBuf::from(format!("{}\\{file}", dir.trim_end_matches(['\\', '/'])))
        })
        .find(|candidate| exists(candidate.as_path()))
        .or_else(|| app_path(&file))
}

/// Directories a bare application name may resolve in. Only Windows-owned or admin-owned roots:
/// `%SystemRoot%`, `%SystemRoot%\System32`, `%SystemRoot%\SysWOW64`, `%ProgramFiles%` and
/// `%ProgramFiles(x86)%`. A user-writable `PATH` entry is never in this set.
pub fn trusted_search_dirs(
    system_root: Option<&str>,
    program_files: Option<&str>,
    program_files_x86: Option<&str>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(root) = system_root.map(str::trim).filter(|root| !root.is_empty()) {
        let root = root.trim_end_matches(['\\', '/']);
        dirs.push(PathBuf::from(root));
        dirs.push(PathBuf::from(format!(r"{root}\System32")));
        dirs.push(PathBuf::from(format!(r"{root}\SysWOW64")));
    }
    for dir in [program_files, program_files_x86].into_iter().flatten() {
        let dir = dir.trim().trim_end_matches(['\\', '/']);
        if !dir.is_empty() {
            dirs.push(PathBuf::from(dir));
        }
    }
    dirs
}

/// Whether `path` lies under one of `trusted` roots (case-insensitive, separator-aware).
fn is_under_trusted(path: &Path, trusted: &[PathBuf]) -> bool {
    let normalize = |text: String| text.replace('/', "\\").to_ascii_lowercase();
    let file = normalize(path.to_string_lossy().into_owned());
    trusted.iter().any(|root| {
        let root = normalize(root.to_string_lossy().into_owned());
        let root = root.trim_end_matches('\\');
        !root.is_empty() && file.len() > root.len() && file.starts_with(root) && file.as_bytes()[root.len()] == b'\\'
    })
}

/// Resolves a launch name to an executable, trusting only system directories for bare names.
///
/// * An explicit path (with a separator or drive colon) is taken as is, as in [`resolve_app_path`].
/// * A bare name is searched in `trusted` only. A match in `other` (for example a `PATH` entry
///   a user can write to) is refused with an error that asks for the full path instead.
/// * The App Paths registry value is accepted only when it lies under a trusted root, so a
///   per-user App Paths entry pointing at a user-writable exe is refused too.
pub fn resolve_trusted_app_path(
    name: &str,
    trusted: &[PathBuf],
    other: &[PathBuf],
    exists: impl Fn(&Path) -> bool,
    app_path: impl Fn(&str) -> Option<PathBuf>,
) -> Result<PathBuf, String> {
    let located = locate_app(name, trusted, other, exists, app_path)?;
    if located.trusted {
        return Ok(located.path);
    }
    Err(format!(
        "application `{}` is at {}, which is not in a trusted system directory (SystemRoot, System32, SysWOW64, Program Files); it was not started. To use it, grant and launch it by its full path",
        name.trim(),
        display_path(&located.path)
    ))
}

/// A launch name resolved to a file. `trusted` is false when the file lies outside the trusted
/// roots; such a file may only start after the user approves its exact path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocatedApp {
    pub path: PathBuf,
    pub trusted: bool,
}

/// Locates `name` and reports trust without deciding whether an untrusted file may start.
///
/// Order: trusted roots, then the App Paths registry value, then `other` (untrusted `PATH`
/// entries). A trusted root match always wins over an untrusted one. An explicit path is
/// returned as trusted, as before, because the user typed it.
pub fn locate_app(
    name: &str,
    trusted: &[PathBuf],
    other: &[PathBuf],
    exists: impl Fn(&Path) -> bool,
    app_path: impl Fn(&str) -> Option<PathBuf>,
) -> Result<LocatedApp, String> {
    let name = name.trim();
    if name.contains(['\\', '/', ':']) {
        return resolve_app_path(name, &[], exists, |_| None)
            .map(|path| LocatedApp { path, trusted: true })
            .ok_or_else(|| format!("application `{name}` was not found"));
    }
    if let Some(found) = resolve_app_path(name, trusted, &exists, |_| None) {
        return Ok(LocatedApp { path: found, trusted: true });
    }
    let file = if name.contains('.') { name.to_string() } else { format!("{name}.exe") };
    if let Some(registered) = app_path(&file) {
        let is_trusted = is_under_trusted(&registered, trusted);
        return Ok(LocatedApp { path: registered, trusted: is_trusted });
    }
    if let Some(elsewhere) = resolve_app_path(name, other, &exists, |_| None) {
        return Ok(LocatedApp { path: elsewhere, trusted: false });
    }
    Err(format!("application `{name}` was not found in a trusted system directory"))
}

/// The user's answer to "may this app outside the trusted directories start?".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UntrustedAppDecision {
    Approve,
    Deny,
}

/// Asks the user before starting a bare-name app whose file lies outside the trusted roots.
/// The question must show `full_path`, since approval is for that exact file.
pub trait UntrustedAppApprover: Send + Sync {
    fn approve(&self, app_name: &str, full_path: &Path) -> UntrustedAppDecision;
}

/// Default approver. With no interactive channel, every untrusted launch is refused (fail closed).
#[derive(Debug, Default, Clone, Copy)]
pub struct DenyUntrustedApps;

impl UntrustedAppApprover for DenyUntrustedApps {
    fn approve(&self, _app_name: &str, _full_path: &Path) -> UntrustedAppDecision {
        UntrustedAppDecision::Deny
    }
}

/// Size and modification time of a file, taken when the user is asked and rechecked before start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileFingerprint {
    pub len: u64,
    pub modified: Option<SystemTime>,
}

/// Reads the fingerprint of a regular file, or `None` if it is missing or not a file.
pub fn file_fingerprint(path: &Path) -> Option<FileFingerprint> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    Some(FileFingerprint { len: meta.len(), modified: meta.modified().ok() })
}

/// Session-only record of exact approved paths with the fingerprint seen at approval.
/// Nothing here is persisted; a new session starts empty.
#[derive(Debug, Default)]
pub struct UntrustedApprovals {
    approved: Mutex<HashMap<String, FileFingerprint>>,
}

impl UntrustedApprovals {
    fn lookup(&self, key: &str) -> Option<FileFingerprint> {
        self.approved.lock().unwrap_or_else(|poison| poison.into_inner()).get(key).copied()
    }

    fn remember(&self, key: String, fingerprint: FileFingerprint) {
        self.approved
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(key, fingerprint);
    }

    fn forget(&self, key: &str) {
        self.approved.lock().unwrap_or_else(|poison| poison.into_inner()).remove(key);
    }
}

/// Case-insensitive, separator-normalized key for an exact path.
fn approval_key(path: &Path) -> String {
    display_path(path).replace('/', "\\").to_ascii_lowercase()
}

/// Path text for messages and keys, without the `\\?\` verbatim prefix.
fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy().into_owned();
    text.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(text)
}

/// Decides whether `located` may start. A trusted file passes unchanged and never prompts.
///
/// An untrusted file starts only with approval for this exact path. An approval is reused only
/// while the fingerprint still matches; a changed file is asked about again. The fingerprint is
/// checked when the answer arrives, so a file replaced during the prompt is refused. Without an
/// approval the approver is asked; `DenyUntrustedApps` refuses.
pub fn authorize_launch(
    name: &str,
    located: LocatedApp,
    fingerprint: &dyn Fn(&Path) -> Option<FileFingerprint>,
    approvals: &UntrustedApprovals,
    approver: &dyn UntrustedAppApprover,
) -> Result<PathBuf, String> {
    if located.trusted {
        return Ok(located.path);
    }
    let path = located.path;
    let shown = display_path(&path);
    let asked = fingerprint(&path).ok_or_else(|| {
        format!("application `{name}` at {shown} was not found; it was not started")
    })?;
    let key = approval_key(&path);
    if approvals.lookup(&key) == Some(asked) {
        return Ok(path);
    }
    approvals.forget(&key);
    match approver.approve(name, &path) {
        UntrustedAppDecision::Deny => Err(format!(
            "launch of application `{name}` at {shown} was denied by the user; it was not started"
        )),
        UntrustedAppDecision::Approve => {
            if fingerprint(&path) != Some(asked) {
                return Err(format!(
                    "application `{name}` at {shown} changed while waiting for approval; it was not started. Request it again"
                ));
            }
            approvals.remember(key, asked);
            Ok(path)
        }
    }
}

/// Reads an App Paths default value, which may be quoted and may carry trailing arguments.
pub fn parse_app_path_value(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    let value = match trimmed.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(""),
        None => trimmed,
    };
    let value = value.trim();
    (!value.is_empty()).then(|| PathBuf::from(value))
}

#[cfg(windows)]
pub use windows_impl::{DesktopChild, HiddenDesktop, HiddenDesktopCuaTransport};

#[cfg(not(windows))]
pub use stub_impl::{DesktopChild, HiddenDesktop, HiddenDesktopCuaTransport};

// ---------------------------------------------------------------------------------------------
// Win32 FFI. Raw `extern "system"` declarations; no windows-sys dependency.
// ---------------------------------------------------------------------------------------------

#[cfg(windows)]
#[allow(non_snake_case)]
mod win32 {
    use std::ffi::c_void;
    use std::io;
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};

    pub type Handle = *mut c_void;
    pub type Hwnd = *mut c_void;
    pub type Bool = i32;
    /// Predefined HKEYs are sign-extended 32-bit constants, hence the `as i32 as isize`.
    pub type Hkey = isize;
    pub type EnumProc = unsafe extern "system" fn(Hwnd, isize) -> Bool;

    pub const INVALID_HANDLE_VALUE: Handle = usize::MAX as Handle;
    pub const GENERIC_ALL: u32 = 0x1000_0000;
    pub const GENERIC_WRITE: u32 = 0x4000_0000;
    pub const FILE_SHARE_READ_WRITE: u32 = 0x3;
    pub const OPEN_EXISTING: u32 = 3;
    pub const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
    pub const HANDLE_FLAG_INHERIT: u32 = 1;
    pub const STARTF_USESTDHANDLES: u32 = 0x100;
    pub const CREATE_SUSPENDED: u32 = 0x4;
    pub const CREATE_UNICODE_ENVIRONMENT: u32 = 0x400;
    pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    pub const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    pub const PROCESS_TERMINATE: u32 = 0x1;
    /// Needed for IsProcessInJob (PROCESS_QUERY_LIMITED_INFORMATION).
    pub const PROCESS_QUERY_INFO_FOR_JOB: u32 = 0x1000;
    #[cfg(test)]
    pub const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    pub const SYNCHRONIZE: u32 = 0x0010_0000;
    pub const WAIT_OBJECT_0: u32 = 0;
    pub const WAIT_TIMEOUT: u32 = 0x102;
    pub const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
    pub const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
    pub const HKEY_LOCAL_MACHINE: Hkey = 0x8000_0002_u32 as i32 as isize;
    pub const HKEY_CURRENT_USER: Hkey = 0x8000_0001_u32 as i32 as isize;
    pub const KEY_READ: u32 = 0x0002_0019;
    pub const REG_SZ: u32 = 1;
    pub const REG_EXPAND_SZ: u32 = 2;
    pub const ERROR_SUCCESS: i32 = 0;
    pub const ERROR_ACCESS_DENIED: i32 = 5;

    #[cfg(test)]
    #[repr(C)]
    pub struct Point {
        pub x: i32,
        pub y: i32,
    }

    #[repr(C)]
    pub struct SecurityAttributes {
        pub n_length: u32,
        pub lp_security_descriptor: *mut c_void,
        pub b_inherit_handle: Bool,
    }

    #[repr(C)]
    pub struct StartupInfoW {
        pub cb: u32,
        pub lp_reserved: *mut u16,
        pub lp_desktop: *mut u16,
        pub lp_title: *mut u16,
        pub dw_x: u32,
        pub dw_y: u32,
        pub dw_x_size: u32,
        pub dw_y_size: u32,
        pub dw_x_count_chars: u32,
        pub dw_y_count_chars: u32,
        pub dw_fill_attribute: u32,
        pub dw_flags: u32,
        pub w_show_window: u16,
        pub cb_reserved2: u16,
        pub lp_reserved2: *mut u8,
        pub h_std_input: Handle,
        pub h_std_output: Handle,
        pub h_std_error: Handle,
    }

    #[repr(C)]
    pub struct ProcessInformation {
        pub h_process: Handle,
        pub h_thread: Handle,
        pub dw_process_id: u32,
        pub dw_thread_id: u32,
    }

    #[repr(C)]
    pub struct JobBasicLimitInformation {
        pub per_process_user_time_limit: i64,
        pub per_job_user_time_limit: i64,
        pub limit_flags: u32,
        pub minimum_working_set_size: usize,
        pub maximum_working_set_size: usize,
        pub active_process_limit: u32,
        pub affinity: usize,
        pub priority_class: u32,
        pub scheduling_class: u32,
    }

    #[repr(C)]
    pub struct IoCounters {
        pub counters: [u64; 6],
    }

    #[repr(C)]
    pub struct JobExtendedLimitInformation {
        pub basic: JobBasicLimitInformation,
        pub io: IoCounters,
        pub process_memory_limit: usize,
        pub job_memory_limit: usize,
        pub peak_process_memory_used: usize,
        pub peak_job_memory_used: usize,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        pub fn CreateDesktopW(
            name: *const u16,
            device: *const u16,
            devmode: *const c_void,
            flags: u32,
            desired_access: u32,
            attributes: *const SecurityAttributes,
        ) -> Handle;
        pub fn CloseDesktop(desktop: Handle) -> Bool;
        pub fn EnumDesktopWindows(desktop: Handle, callback: EnumProc, lparam: isize) -> Bool;
        pub fn GetWindowThreadProcessId(hwnd: Hwnd, process_id: *mut u32) -> u32;
        pub fn EnumWindows(callback: EnumProc, lparam: isize) -> Bool;
        pub fn IsWindowVisible(hwnd: Hwnd) -> Bool;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn IsProcessInJob(process: Handle, job: Handle, result: *mut Bool) -> Bool;
        pub fn GetCurrentProcess() -> Handle;
    }

    #[cfg(test)]
    #[link(name = "user32")]
    unsafe extern "system" {
        pub fn GetCursorPos(point: *mut Point) -> Bool;
        pub fn GetForegroundWindow() -> Hwnd;
    }

    #[cfg(test)]
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn QueryFullProcessImageNameW(
            process: Handle,
            flags: u32,
            name: *mut u16,
            size: *mut u32,
        ) -> Bool;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn CreateProcessW(
            application: *const u16,
            command_line: *mut u16,
            process_attributes: *const SecurityAttributes,
            thread_attributes: *const SecurityAttributes,
            inherit_handles: Bool,
            flags: u32,
            environment: *const c_void,
            current_directory: *const u16,
            startup: *const StartupInfoW,
            information: *mut ProcessInformation,
        ) -> Bool;
        pub fn ResumeThread(thread: Handle) -> u32;
        pub fn TerminateProcess(process: Handle, exit_code: u32) -> Bool;
        pub fn OpenProcess(access: u32, inherit: Bool, process_id: u32) -> Handle;
        pub fn GetExitCodeProcess(process: Handle, code: *mut u32) -> Bool;
        pub fn WaitForSingleObject(handle: Handle, millis: u32) -> u32;
        pub fn CloseHandle(handle: Handle) -> Bool;
        pub fn GetCurrentProcessId() -> u32;
        pub fn CreateJobObjectW(attributes: *const SecurityAttributes, name: *const u16) -> Handle;
        pub fn SetInformationJobObject(
            job: Handle,
            class: u32,
            info: *const c_void,
            length: u32,
        ) -> Bool;
        pub fn AssignProcessToJobObject(job: Handle, process: Handle) -> Bool;
        pub fn TerminateJobObject(job: Handle, exit_code: u32) -> Bool;
        pub fn CreatePipe(
            read: *mut Handle,
            write: *mut Handle,
            attributes: *const SecurityAttributes,
            size: u32,
        ) -> Bool;
        pub fn SetHandleInformation(object: Handle, mask: u32, flags: u32) -> Bool;
        pub fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            attributes: *const SecurityAttributes,
            disposition: u32,
            flags: u32,
            template: Handle,
        ) -> Handle;
        pub fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
        pub fn SetLastError(code: u32);
        pub fn Sleep(millis: u32);
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        pub fn RegOpenKeyExW(
            key: Hkey,
            sub_key: *const u16,
            options: u32,
            sam: u32,
            result: *mut Hkey,
        ) -> i32;
        pub fn RegQueryValueExW(
            key: Hkey,
            value_name: *const u16,
            reserved: *mut u32,
            value_type: *mut u32,
            data: *mut u8,
            data_len: *mut u32,
        ) -> i32;
        pub fn RegCloseKey(key: Hkey) -> i32;
    }

    /// Owns a kernel handle and closes it on drop (never a desktop handle; those use CloseDesktop).
    pub struct OwnedHandle(pub Handle);

    // SAFETY: kernel object handles may be used and closed from any thread.
    unsafe impl Send for OwnedHandle {}
    unsafe impl Sync for OwnedHandle {}

    impl OwnedHandle {
        pub fn raw(&self) -> Handle {
            self.0
        }

        pub fn into_raw(self) -> Handle {
            let handle = self.0;
            std::mem::forget(self);
            handle
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: we own this handle and it is closed exactly once.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    pub fn to_wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn last_error(what: &str) -> String {
        format!("{what} failed: {}", io::Error::last_os_error())
    }

    fn inheritable() -> SecurityAttributes {
        SecurityAttributes {
            n_length: std::mem::size_of::<SecurityAttributes>() as u32,
            lp_security_descriptor: null_mut(),
            b_inherit_handle: 1,
        }
    }

    /// Anonymous pipe. Returns `(parent_end, child_end)`; only the child end is inheritable.
    pub fn pipe(child_reads: bool) -> Result<(OwnedHandle, OwnedHandle), String> {
        let attributes = inheritable();
        let (mut read, mut write): (Handle, Handle) = (null_mut(), null_mut());
        // SAFETY: out-pointers reference locals; attributes outlives the call.
        if unsafe { CreatePipe(&mut read, &mut write, &attributes, 0) } == 0 {
            return Err(last_error("CreatePipe"));
        }
        let (child_end, parent_end) = if child_reads {
            (read, write)
        } else {
            (write, read)
        };
        // SAFETY: parent_end was just created by us.
        unsafe { SetHandleInformation(parent_end, HANDLE_FLAG_INHERIT, 0) };
        Ok((OwnedHandle(parent_end), OwnedHandle(child_end)))
    }

    /// An inheritable write handle to the NUL device, used as the child's stderr.
    pub fn open_nul() -> Result<OwnedHandle, String> {
        let attributes = inheritable();
        let name = to_wide("NUL");
        // SAFETY: name is NUL-terminated and outlives the call.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_READ_WRITE,
                &attributes,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(last_error("CreateFileW(NUL)"));
        }
        Ok(OwnedHandle(handle))
    }

    /// Job object with KILL_ON_JOB_CLOSE, so closing the handle kills every member.
    pub fn create_kill_on_close_job() -> Result<OwnedHandle, String> {
        // SAFETY: null attributes and name are permitted.
        let job = OwnedHandle(unsafe { CreateJobObjectW(null(), null()) });
        if job.raw().is_null() {
            return Err(last_error("CreateJobObjectW"));
        }
        // SAFETY: JobExtendedLimitInformation is zero-initialisable plain data.
        let mut info: JobExtendedLimitInformation = unsafe { std::mem::zeroed() };
        info.basic.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = unsafe {
            SetInformationJobObject(
                job.raw(),
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                (&info as *const JobExtendedLimitInformation).cast(),
                std::mem::size_of::<JobExtendedLimitInformation>() as u32,
            )
        };
        if ok == 0 {
            return Err(last_error("SetInformationJobObject"));
        }
        Ok(job)
    }

    /// CloseDesktop fails while threads still run on the desktop, so retry for a few seconds.
    pub fn close_desktop_with_retry(desktop: Handle) -> bool {
        for _ in 0..50 {
            // SAFETY: desktop is a handle returned by CreateDesktopW that we have not closed.
            if unsafe { CloseDesktop(desktop) } != 0 {
                return true;
            }
            unsafe { Sleep(100) };
        }
        false
    }

    unsafe extern "system" fn collect_window_pid(hwnd: Hwnd, lparam: isize) -> Bool {
        let mut pid: u32 = 0;
        // SAFETY: lparam is the address of a live Vec<u32> owned by enum_window_pids.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            let pids = &mut *(lparam as *mut Vec<u32>);
            if pid != 0 && !pids.contains(&pid) {
                pids.push(pid);
            }
        }
        1
    }

    /// Distinct process ids owning top-level windows on `desktop`.
    pub fn enum_window_pids(desktop: Handle) -> Result<Vec<u32>, String> {
        let mut pids: Vec<u32> = Vec::new();
        // SAFETY: the callback only dereferences lparam, which outlives the synchronous call.
        let ok = unsafe {
            SetLastError(0);
            EnumDesktopWindows(
                desktop,
                collect_window_pid,
                &mut pids as *mut Vec<u32> as isize,
            )
        };
        if ok == 0 && io::Error::last_os_error().raw_os_error().unwrap_or(0) != 0 {
            return Err(last_error("EnumDesktopWindows"));
        }
        Ok(pids)
    }

    unsafe extern "system" fn collect_visible_window_pid(hwnd: Hwnd, lparam: isize) -> Bool {
        let mut pid: u32 = 0;
        // SAFETY: lparam is the address of a live Vec<u32> owned by enum_real_desktop_window_pids.
        unsafe {
            if IsWindowVisible(hwnd) != 0 {
                GetWindowThreadProcessId(hwnd, &mut pid);
                let pids = &mut *(lparam as *mut Vec<u32>);
                if pid != 0 && !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
        }
        1
    }

    /// Distinct pids owning visible top-level windows on the calling thread's desktop, which is
    /// the user's real desktop (the private desktop is only ever assigned to children).
    pub fn enum_real_desktop_window_pids() -> Result<Vec<u32>, String> {
        let mut pids: Vec<u32> = Vec::new();
        // SAFETY: the callback only dereferences lparam, which outlives the synchronous call.
        let ok = unsafe {
            SetLastError(0);
            EnumWindows(collect_visible_window_pid, &mut pids as *mut Vec<u32> as isize)
        };
        if ok == 0 && io::Error::last_os_error().raw_os_error().unwrap_or(0) != 0 {
            return Err(last_error("EnumWindows"));
        }
        Ok(pids)
    }

    /// Whether `pid` exists and has not exited. `None` when it cannot be opened: an exited process
    /// that has been fully reaped also fails to open, so the caller treats that as exited.
    pub fn process_running(pid: u32) -> Option<bool> {
        // SAFETY: plain FFI call; a null result is checked below.
        let handle = OwnedHandle(unsafe {
            OpenProcess(SYNCHRONIZE | PROCESS_QUERY_INFO_FOR_JOB, 0, pid)
        });
        if handle.raw().is_null() {
            return Some(false);
        }
        // SAFETY: handle is open with SYNCHRONIZE.
        Some(unsafe { WaitForSingleObject(handle.raw(), 0) } == WAIT_TIMEOUT)
    }

    pub fn terminate_pid(pid: u32) -> bool {
        // SAFETY: plain FFI call; a null result is checked below.
        let handle = OwnedHandle(unsafe {
            OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE, 0, pid)
        });
        if handle.raw().is_null() {
            return false;
        }
        unsafe { TerminateProcess(handle.raw(), 1) != 0 }
    }

    pub fn system_directory() -> Option<PathBuf> {
        let mut buffer = vec![0u16; 1024];
        // SAFETY: buffer length is passed alongside the pointer.
        let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
        if len == 0 || len as usize >= buffer.len() {
            return None;
        }
        Some(PathBuf::from(String::from_utf16_lossy(
            &buffer[..len as usize],
        )))
    }

    /// Default value of `HKEY\subkey` if it is a string.
    pub fn registry_default_string(hive: Hkey, subkey: &str) -> Option<String> {
        let subkey = to_wide(subkey);
        let mut key: Hkey = 0;
        // SAFETY: subkey is NUL-terminated; key is a valid out-pointer.
        if unsafe { RegOpenKeyExW(hive, subkey.as_ptr(), 0, KEY_READ, &mut key) } != ERROR_SUCCESS {
            return None;
        }
        let result = read_default_string(key);
        // SAFETY: key was opened above and is closed exactly once.
        unsafe { RegCloseKey(key) };
        result
    }

    fn read_default_string(key: Hkey) -> Option<String> {
        let mut value_type: u32 = 0;
        let mut byte_len: u32 = 0;
        // SAFETY: null data pointer asks only for the size.
        let probe = unsafe {
            RegQueryValueExW(
                key,
                null(),
                null_mut(),
                &mut value_type,
                null_mut(),
                &mut byte_len,
            )
        };
        if probe != ERROR_SUCCESS
            || byte_len == 0
            || !(value_type == REG_SZ || value_type == REG_EXPAND_SZ)
        {
            return None;
        }
        let mut buffer = vec![0u16; (byte_len as usize).div_ceil(2)];
        let mut len = (buffer.len() * 2) as u32;
        // SAFETY: buffer and len describe the same writable region.
        let status = unsafe {
            RegQueryValueExW(
                key,
                null(),
                null_mut(),
                &mut value_type,
                buffer.as_mut_ptr().cast(),
                &mut len,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        Some(String::from_utf16_lossy(&buffer[..end]))
    }

    /// True while the process has not exited.
    #[cfg(test)]
    pub fn process_alive(pid: u32) -> bool {
        // SAFETY: plain FFI call; a null result is checked.
        let handle = OwnedHandle(unsafe {
            OpenProcess(SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid)
        });
        if handle.raw().is_null() {
            return false;
        }
        unsafe { WaitForSingleObject(handle.raw(), 0) == WAIT_TIMEOUT }
    }

    #[cfg(test)]
    pub fn cursor_pos() -> (i32, i32) {
        let mut point = Point { x: 0, y: 0 };
        // SAFETY: point is a valid out-pointer.
        unsafe { GetCursorPos(&mut point) };
        (point.x, point.y)
    }

    #[cfg(test)]
    pub fn foreground_window() -> usize {
        // SAFETY: no arguments.
        unsafe { GetForegroundWindow() as usize }
    }

    /// Owner of the current foreground window: `(pid, image file name)`. The name is
    /// `<unavailable>` when the process cannot be opened for query. Read-only.
    #[cfg(test)]
    pub fn foreground_owner() -> Option<(u32, String)> {
        // SAFETY: no arguments.
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        // SAFETY: pid is a valid out-pointer.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == 0 {
            return None;
        }
        // SAFETY: plain FFI call; a null result is checked by the `is_null` below.
        let handle = OwnedHandle(unsafe {
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid)
        });
        if handle.raw().is_null() {
            return Some((pid, "<unavailable>".to_string()));
        }
        let mut buffer = vec![0u16; 1024];
        let mut len = buffer.len() as u32;
        // SAFETY: buffer and len describe a valid writable buffer of `len` u16 units.
        let ok = unsafe { QueryFullProcessImageNameW(handle.raw(), 0, buffer.as_mut_ptr(), &mut len) };
        if ok == 0 {
            return Some((pid, "<unavailable>".to_string()));
        }
        let path = String::from_utf16_lossy(&buffer[..len as usize]);
        let name = path.rsplit('\\').next().unwrap_or(&path).to_string();
        Some((pid, name))
    }
}

// ---------------------------------------------------------------------------------------------
// Windows implementation.
// ---------------------------------------------------------------------------------------------

/// Read-only probes of the user's desktop, used by the live end-to-end test to prove the
/// user's cursor, foreground window, and other processes are untouched.
#[cfg(all(windows, test))]
pub(crate) mod probe {
    pub fn cursor_pos() -> (i32, i32) {
        super::win32::cursor_pos()
    }

    pub fn foreground_window() -> usize {
        super::win32::foreground_window()
    }

    pub fn process_alive(pid: u32) -> bool {
        super::win32::process_alive(pid)
    }

    /// `(pid, image file name)` of the process owning the foreground window, when there is one.
    pub fn foreground_owner() -> Option<(u32, String)> {
        super::win32::foreground_owner()
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::fs::File;
    use std::io::{self, BufRead, BufReader, Write};
    use std::os::windows::io::FromRawHandle;
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
    use std::thread;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use serde_json::{Value, json};

    use super::win32::*;
    use super::{
        build_command_line, check_not_self_or_system_pid, desktop_name, encode_env_block,
        merge_env, parse_app_path_value, search_dirs_from_path,
        trusted_search_dirs,
    };
    use crate::{CuaToolResult, CuaToolTransport};

    const MCP_PROTOCOL_VERSION: &str = "2025-06-18";
    const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
    const CANCELLED_MESSAGE: &str = "cua-driver call cancelled";

    /// Serialises CreateProcessW calls in this process so that the inheritable child pipe ends
    /// created for one spawn are not inherited by a concurrent spawn that is also using them.
    static SPAWN_LOCK: Mutex<()> = Mutex::new(());
    static NAME_SEQ: AtomicU32 = AtomicU32::new(0);

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A private desktop plus the Job Object that owns every process started on it.
    pub struct HiddenDesktop {
        name: String,
        desktop: Handle,
        job: OwnedHandle,
        /// Processes that could not join the job (see `spawn_inner`); killed by `terminate_all`.
        untracked: Mutex<Vec<Arc<OwnedHandle>>>,
        /// Asked before a bare name outside the trusted roots starts. Denies by default.
        approver: Mutex<Arc<dyn super::UntrustedAppApprover>>,
        /// Session-only approvals of exact paths; never persisted.
        approvals: super::UntrustedApprovals,
    }

    // SAFETY: the desktop handle is used only for EnumDesktopWindows and CloseDesktop, both of
    // which are valid from any thread; the job handle is a kernel object.
    unsafe impl Send for HiddenDesktop {}
    unsafe impl Sync for HiddenDesktop {}

    impl HiddenDesktop {
        /// Creates `PoemAgent-<pid>-<unix-secs>` in the current window station.
        pub fn create() -> Result<Self, String> {
            let unix_secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs())
                .unwrap_or(0);
            let seq = NAME_SEQ.fetch_add(1, Ordering::Relaxed);
            let name = desktop_name(std::process::id(), unix_secs, seq);
            let wide = to_wide(&name);
            // SAFETY: wide is NUL-terminated; the remaining arguments are null or flags.
            let desktop = unsafe {
                CreateDesktopW(wide.as_ptr(), null(), null(), 0, GENERIC_ALL, null())
            };
            if desktop.is_null() {
                return Err(last_error("CreateDesktopW"));
            }
            match create_kill_on_close_job() {
                Ok(job) => Ok(Self {
                    name,
                    desktop,
                    job,
                    untracked: Mutex::new(Vec::new()),
                    approver: Mutex::new(Arc::new(super::DenyUntrustedApps)),
                    approvals: super::UntrustedApprovals::default(),
                }),
                Err(error) => {
                    close_desktop_with_retry(desktop);
                    Err(error)
                }
            }
        }

        pub fn name(&self) -> &str {
            &self.name
        }

        /// Window-station-qualified path for `STARTUPINFO.lpDesktop`.
        pub fn path(&self) -> String {
            format!("WinSta0\\{}", self.name)
        }

        /// Starts `exe` on this desktop with stdin/stdout piped to the caller. The process gets
        /// CREATE_NO_WINDOW, which suits the cua-driver stdio server.
        pub fn spawn(
            &self,
            exe: &Path,
            args: &[String],
            env: &[(String, String)],
        ) -> Result<DesktopChild, String> {
            self.spawn_inner(exe, args, env, true, CREATE_NO_WINDOW, false)
        }

        /// Resolves a launch name. A file outside the trusted roots starts only if the approver
        /// allows this exact path (see [`super::authorize_launch`]); the default approver denies.
        fn resolve_launch_path(&self, name: &str) -> Result<PathBuf, String> {
            let located = super::locate_app(
                name,
                &trusted_dirs(),
                &untrusted_path_dirs(),
                |candidate| candidate.is_file(),
                registry_app_path,
            )?;
            let approver = Arc::clone(&*lock(&self.approver));
            super::authorize_launch(
                name,
                located,
                &|path| super::file_fingerprint(path),
                &self.approvals,
                approver.as_ref(),
            )
        }

        /// Replaces the approver consulted for untrusted launches (the default denies).
        pub fn set_untrusted_app_approver(&self, approver: Arc<dyn super::UntrustedAppApprover>) {
            *lock(&self.approver) = approver;
        }

        /// Resolves `name_or_path` and starts it on this desktop without stdio redirection.
        /// Windowed apps get default creation flags so their windows appear on this desktop.
        /// Returns the launched pid. For launcher stubs such as Win11 notepad, the window's
        /// pid differs; use [`HiddenDesktop::window_pids`] to find it.
        pub fn launch_app(&self, name_or_path: &str, args: &[String]) -> Result<u32, String> {
            let exe = self.resolve_launch_path(name_or_path)?;
            let child = self.spawn_inner(&exe, args, &[], false, 0, false)?;
            Ok(child.pid)
        }

        /// Starts a Chromium browser with a DevTools pipe pair. Returns its pid and the parent
        /// ends `(writer, reader)`. The browser keeps the child ends; no TCP port is opened.
        pub fn launch_browser_with_cdp(
            &self,
            name_or_path: &str,
            args: &[String],
        ) -> Result<(u32, File, File), String> {
            let exe = self.resolve_launch_path(name_or_path)?;
            let mut child = self.spawn_inner(&exe, args, &[], false, 0, true)?;
            let (writer, reader) = child
                .take_cdp_io()
                .ok_or_else(|| "the browser started without a DevTools pipe".to_string())?;
            Ok((child.pid, writer, reader))
        }

        /// Kills every process owning a window on this desktop (except this process), then
        /// terminates the job so windowless helpers die too. Returns the window pids killed.
        pub fn terminate_all(&self) -> Result<Vec<u32>, String> {
            // SAFETY: plain FFI call with no arguments.
            let own_pid = unsafe { GetCurrentProcessId() };
            let mut killed = Vec::new();
            let mut errors = Vec::new();
            match self.window_pids() {
                Ok(pids) => {
                    for pid in pids {
                        if pid == own_pid || pid == 0 {
                            continue;
                        }
                        if terminate_pid(pid) {
                            killed.push(pid);
                        }
                    }
                }
                Err(error) => errors.push(error),
            }
            // The job kill runs even if window enumeration failed: it catches everything we started.
            // SAFETY: self.job is a valid job handle owned by this struct.
            if unsafe { TerminateJobObject(self.job.raw(), 1) } == 0 {
                errors.push(last_error("TerminateJobObject"));
            }
            for process in lock(&self.untracked).drain(..) {
                // SAFETY: the handle is still open; a process that already exited just fails.
                unsafe { TerminateProcess(process.raw(), 1) };
            }
            if errors.is_empty() {
                Ok(killed)
            } else {
                Err(errors.join("; "))
            }
        }

        /// Terminates one process only if it belongs to this desktop's job object.
        ///
        /// The pid is opened once and the job membership is checked on that same handle, so the
        /// check and the kill cannot be split by pid reuse. Any pid outside the job is refused.
        pub fn terminate_owned_pid(&self, pid: u32) -> Result<(), String> {
            check_not_self_or_system_pid(pid, std::process::id())?;
            let handle = OwnedHandle(unsafe {
                OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_INFO_FOR_JOB | SYNCHRONIZE, 0, pid)
            });
            if handle.raw().is_null() {
                return Err(last_error("OpenProcess"));
            }
            let mut in_job: Bool = 0;
            // SAFETY: handle is open with query rights; self.job is a valid job handle; in_job is
            // a valid out-pointer.
            if unsafe { IsProcessInJob(handle.raw(), self.job.raw(), &mut in_job) } == 0 {
                return Err(last_error("IsProcessInJob"));
            }
            if in_job == 0 {
                return Err(format!("pid {pid} is not managed by this hidden desktop job"));
            }
            // SAFETY: handle is open with PROCESS_TERMINATE.
            if unsafe { TerminateProcess(handle.raw(), 1) } == 0 {
                return Err(last_error("TerminateProcess"));
            }
            Ok(())
        }

        /// Distinct pids that own top-level windows on this desktop (diagnostics).
        pub fn window_pids(&self) -> Result<Vec<u32>, String> {
            enum_window_pids(self.desktop)
        }

        fn spawn_inner(
            &self,
            exe: &Path,
            args: &[String],
            env: &[(String, String)],
            piped: bool,
            flags: u32,
            cdp: bool,
        ) -> Result<DesktopChild, String> {
            let exe_text = exe
                .to_str()
                .ok_or_else(|| format!("non-UTF-8 executable path `{}`", exe.display()))?;
            let desktop_path = to_wide(&self.path());
            let _spawn_guard = SPAWN_LOCK.lock().unwrap_or_else(PoisonError::into_inner);

            // A browser with a CDP channel gets an anonymous pipe pair created here, under the
            // spawn lock, so no other child can inherit the child ends. The DevTools flags go
            // first; a URL in `args` stays last.
            let mut cdp_parent: Option<(OwnedHandle, OwnedHandle)> = None;
            let mut cdp_child: Vec<OwnedHandle> = Vec::new();
            let mut full_args: Vec<String> = Vec::new();
            if cdp {
                let (to_browser_parent, to_browser_child) = pipe(true)?;
                let (from_browser_parent, from_browser_child) = pipe(false)?;
                full_args.push("--remote-debugging-pipe".to_string());
                full_args.push(format!(
                    "--remote-debugging-io-pipes={},{}",
                    to_browser_child.raw() as usize,
                    from_browser_child.raw() as usize
                ));
                cdp_parent = Some((to_browser_parent, from_browser_parent));
                cdp_child.extend([to_browser_child, from_browser_child]);
            }
            full_args.extend(args.iter().cloned());
            let mut command_line = to_wide(&build_command_line(exe_text, &full_args));

            // SAFETY: STARTUPINFOW is plain data; zero is a valid starting state.
            let mut startup: StartupInfoW = unsafe { std::mem::zeroed() };
            startup.cb = std::mem::size_of::<StartupInfoW>() as u32;
            startup.lp_desktop = desktop_path.as_ptr() as *mut u16;

            let mut creation_flags = flags | CREATE_SUSPENDED;
            let env_block = if env.is_empty() {
                None
            } else {
                let base: Vec<(String, String)> = std::env::vars_os()
                    .map(|(key, value)| {
                        (
                            key.to_string_lossy().into_owned(),
                            value.to_string_lossy().into_owned(),
                        )
                    })
                    .collect();
                creation_flags |= CREATE_UNICODE_ENVIRONMENT;
                Some(encode_env_block(&merge_env(&base, env)))
            };

            // Child ends stay alive until CreateProcessW returns, then close in this process.
            let mut child_ends: Vec<OwnedHandle> = Vec::new();
            let mut parent_ends: Option<(OwnedHandle, OwnedHandle)> = None;
            let mut inherit = cdp;
            if piped {
                let (stdin_parent, stdin_child) = pipe(true)?;
                let (stdout_parent, stdout_child) = pipe(false)?;
                let nul = open_nul()?;
                startup.dw_flags = STARTF_USESTDHANDLES;
                startup.h_std_input = stdin_child.raw();
                startup.h_std_output = stdout_child.raw();
                startup.h_std_error = nul.raw();
                inherit = true;
                child_ends.extend([stdin_child, stdout_child, nul]);
                parent_ends = Some((stdin_parent, stdout_parent));
            }

            // SAFETY: a zeroed PROCESS_INFORMATION is a valid out-buffer.
            let mut info: ProcessInformation = unsafe { std::mem::zeroed() };
            let env_ptr = env_block
                .as_ref()
                .map_or(null(), |block| block.as_ptr().cast::<std::ffi::c_void>());
            // When this process already sits in a job (sandboxed host, CI runner), children inherit
            // that job and AssignProcessToJobObject is refused. Ask for breakaway so our own job
            // can own the child; if the outer job forbids breakaway, retry without the flag.
            let mut breakaway = if in_job() {
                creation_flags |= CREATE_BREAKAWAY_FROM_JOB;
                true
            } else {
                false
            };
            let mut created;
            loop {
                // SAFETY: every pointer argument is either null or valid for the duration of the call.
                created = unsafe {
                    CreateProcessW(
                        null(),
                        command_line.as_mut_ptr(),
                        null(),
                        null(),
                        inherit as Bool,
                        creation_flags,
                        env_ptr,
                        null(),
                        &startup,
                        &mut info,
                    )
                };
                if created != 0 || !breakaway {
                    break;
                }
                breakaway = false;
                creation_flags &= !CREATE_BREAKAWAY_FROM_JOB;
            }
            if created == 0 {
                return Err(last_error(&format!("CreateProcessW for `{exe_text}`")));
            }
            let process = Arc::new(OwnedHandle(info.h_process));
            let thread = OwnedHandle(info.h_thread);

            // Join the job before the process runs, so no descendant can escape it.
            // SAFETY: both handles are valid.
            // SAFETY: both handles are valid.
            if unsafe { AssignProcessToJobObject(self.job.raw(), process.raw()) } == 0 {
                let error = last_error("AssignProcessToJobObject");
                // ERROR_ACCESS_DENIED: the process already sits in a system job that refuses
                // nesting (packaged apps such as Win11 notepad). Keep it running and track its
                // handle instead; terminate_all and Drop kill it explicitly.
                if io::Error::last_os_error().raw_os_error() == Some(ERROR_ACCESS_DENIED) {
                    tracing::warn!(exe = %exe_text, "process already in a system job; tracked by handle");
                    lock(&self.untracked).push(Arc::clone(&process));
                } else {
                    unsafe { TerminateProcess(process.raw(), 1) };
                    return Err(error);
                }
            }
            // SAFETY: thread is the primary thread of the suspended process.
            if unsafe { ResumeThread(thread.raw()) } == u32::MAX {
                let error = last_error("ResumeThread");
                unsafe { TerminateProcess(process.raw(), 1) };
                return Err(error);
            }
            drop(thread);

            let (stdin, stdout) = match parent_ends {
                Some((stdin_parent, stdout_parent)) => {
                    // SAFETY: each parent end is a pipe handle we own and nothing else holds.
                    let stdin = unsafe { File::from_raw_handle(stdin_parent.into_raw()) };
                    let stdout = unsafe { File::from_raw_handle(stdout_parent.into_raw()) };
                    (Some(stdin), Some(stdout))
                }
                None => (None, None),
            };
            drop(child_ends);
            drop(cdp_child);
            let cdp_io = cdp_parent.map(|(writer, reader)| {
                // SAFETY: each parent end is a pipe handle we own and nothing else holds.
                unsafe {
                    (
                        File::from_raw_handle(writer.into_raw()),
                        File::from_raw_handle(reader.into_raw()),
                    )
                }
            });
            Ok(DesktopChild {
                pid: info.dw_process_id,
                process,
                stdin,
                stdout,
                cdp_io,
            })
        }
    }

    impl Drop for HiddenDesktop {
        fn drop(&mut self) {
            if let Err(error) = self.terminate_all() {
                tracing::warn!(desktop = %self.name, %error, "hidden desktop teardown incomplete");
            }
            if !close_desktop_with_retry(self.desktop) {
                tracing::warn!(desktop = %self.name, "CloseDesktop still failing after retries");
            }
            // The job handle closes after this body; KILL_ON_JOB_CLOSE is the final backstop.
        }
    }

    impl crate::computer_use_cua::AppLauncher for HiddenDesktop {
        fn launch(&self, app: &str, args: &[String]) -> Result<u32, String> {
            self.launch_app(app, args)
        }

        fn launch_browser_with_cdp(
            &self,
            app: &str,
            args: &[String],
        ) -> Result<(u32, std::fs::File, std::fs::File), String> {
            HiddenDesktop::launch_browser_with_cdp(self, app, args)
        }

        fn teardown(&self) -> Result<Vec<u32>, String> {
            self.terminate_all()
        }

        fn window_pids(&self) -> Result<Vec<u32>, String> {
            HiddenDesktop::window_pids(self)
        }

        fn resolve(&self, app: &str) -> Option<String> {
            // Lookup only: an untrusted match is not offered here, since starting it needs
            // the user's approval in `launch_app`.
            let located = super::locate_app(
                app,
                &trusted_dirs(),
                &untrusted_path_dirs(),
                |candidate| candidate.is_file(),
                registry_app_path,
            )
            .ok()?;
            located.trusted.then(|| located.path.to_string_lossy().into_owned())
        }

        fn terminate(&self, pid: u32) -> Result<(), String> {
            self.terminate_owned_pid(pid)
        }

        fn is_running(&self, pid: u32) -> Option<bool> {
            super::win32::process_running(pid)
        }

        fn resolves_to_packaged_app(&self, app: &str) -> Option<bool> {
            // Lookup only, like `resolve`: `authorize_launch` can prompt the user, which a
            // pre-launch probe must never do.
            let located = super::locate_app(
                app,
                &trusted_dirs(),
                &untrusted_path_dirs(),
                |candidate| candidate.is_file(),
                registry_app_path,
            )
            .ok()?;
            let size = std::fs::metadata(&located.path).ok().map(|meta| meta.len());
            Some(crate::computer_use_cua::looks_like_packaged_stub(
                &located.path.to_string_lossy(),
                size,
            ))
        }

        fn real_desktop_window_pids(&self) -> Result<Vec<u32>, String> {
            super::win32::enum_real_desktop_window_pids()
        }
    }

    /// True if the current process already belongs to a job object.
    fn in_job() -> bool {
        let mut result: Bool = 0;
        // SAFETY: a null job asks whether the process is in any job; result is a valid out-pointer.
        let ok = unsafe { IsProcessInJob(GetCurrentProcess(), null_mut(), &mut result) };
        ok != 0 && result != 0
    }

    /// Trusted roots for bare app names: `%SystemRoot%` (and its System32 / SysWOW64) and the
    /// Program Files dirs. Falls back to the system directory when `SystemRoot` is unset.
    fn trusted_dirs() -> Vec<PathBuf> {
        let system_root = std::env::var("SystemRoot").ok().or_else(|| {
            system_directory().and_then(|dir| dir.parent().map(|p| p.display().to_string()))
        });
        trusted_search_dirs(
            system_root.as_deref(),
            std::env::var("ProgramFiles").ok().as_deref(),
            std::env::var("ProgramFiles(x86)").ok().as_deref(),
        )
    }

    /// `PATH` entries that are not trusted. Used only to explain a refusal, never to launch.
    fn untrusted_path_dirs() -> Vec<PathBuf> {
        let trusted = trusted_dirs();
        search_dirs_from_path(&std::env::var("PATH").unwrap_or_default(), None)
            .into_iter()
            .filter(|dir| !trusted.contains(dir))
            .collect()
    }

    fn registry_app_path(file: &str) -> Option<PathBuf> {
        let subkey = format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{file}");
        [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER]
            .into_iter()
            .find_map(|hive| registry_default_string(hive, &subkey))
            .and_then(|raw| parse_app_path_value(&raw))
    }

    /// A process started on a [`HiddenDesktop`].
    pub struct DesktopChild {
        pid: u32,
        process: Arc<OwnedHandle>,
        stdin: Option<File>,
        stdout: Option<File>,
        /// Parent ends `(writer, reader)` of a browser's DevTools pipe pair.
        cdp_io: Option<(File, File)>,
    }

    impl DesktopChild {
        pub fn pid(&self) -> u32 {
            self.pid
        }

        /// Parent ends of the DevTools pipe pair, once. `None` when none was requested.
        pub fn take_cdp_io(&mut self) -> Option<(File, File)> {
            self.cdp_io.take()
        }

        /// Pipe to the child's stdin. Dropping it sends EOF.
        pub fn take_stdin(&mut self) -> Option<File> {
            self.stdin.take()
        }

        /// Pipe from the child's stdout.
        pub fn take_stdout(&mut self) -> Option<File> {
            self.stdout.take()
        }

        /// Terminates the process. Does nothing (and succeeds) if it already exited.
        pub fn kill(&self) -> Result<(), String> {
            // SAFETY: process is a valid handle with PROCESS_ALL_ACCESS from CreateProcessW.
            if unsafe { TerminateProcess(self.process.raw(), 1) } != 0 {
                return Ok(());
            }
            let error = last_error("TerminateProcess");
            if self.is_running() {
                Err(error)
            } else {
                Ok(())
            }
        }

        /// `Ok(None)` while running, `Ok(Some(exit_code))` once exited.
        pub fn try_wait(&self) -> Result<Option<u32>, String> {
            // SAFETY: process is a valid handle; timeout 0 never blocks.
            match unsafe { WaitForSingleObject(self.process.raw(), 0) } {
                WAIT_TIMEOUT => Ok(None),
                WAIT_OBJECT_0 => {
                    let mut code: u32 = 0;
                    // SAFETY: code is a valid out-pointer.
                    if unsafe { GetExitCodeProcess(self.process.raw(), &mut code) } == 0 {
                        return Err(last_error("GetExitCodeProcess"));
                    }
                    Ok(Some(code))
                }
                _ => Err(last_error("WaitForSingleObject")),
            }
        }

        pub fn is_running(&self) -> bool {
            matches!(self.try_wait(), Ok(None))
        }
    }

    /// Lines received from the driver's stdout (`None` marks end of stream).
    struct McpSession {
        stdin: File,
        lines: Receiver<Option<Value>>,
    }

    enum SessionError {
        /// The request was never written to the child (safe to restart and resend).
        NotSent(String),
        /// The request was written but the child went away before answering.
        Lost(String),
        Timeout,
    }

    impl SessionError {
        fn into_message(self) -> String {
            match self {
                Self::NotSent(message) | Self::Lost(message) => message,
                Self::Timeout => "timed out waiting for cua-driver".to_string(),
            }
        }
    }

    impl McpSession {
        fn send(&mut self, message: &Value) -> Result<(), SessionError> {
            let mut line = message.to_string();
            line.push('\n');
            self.stdin
                .write_all(line.as_bytes())
                .and_then(|()| self.stdin.flush())
                .map_err(|error| {
                    SessionError::NotSent(format!("failed to write to cua-driver: {error}"))
                })
        }

        fn await_response(&self, id: u64, deadline: Instant) -> Result<Value, SessionError> {
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(SessionError::Timeout);
                }
                match self.lines.recv_timeout(remaining) {
                    Ok(Some(message)) => {
                        if message.get("id") == Some(&json!(id)) {
                            return Ok(message);
                        }
                    }
                    Ok(None) | Err(RecvTimeoutError::Disconnected) => {
                        return Err(SessionError::Lost(
                            "cua-driver closed its output before responding".to_string(),
                        ));
                    }
                    Err(RecvTimeoutError::Timeout) => return Err(SessionError::Timeout),
                }
            }
        }

        fn request(
            &mut self,
            id: u64,
            method: &str,
            params: Value,
            timeout: Duration,
        ) -> Result<Value, SessionError> {
            let deadline = Instant::now() + timeout;
            self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
            self.await_response(id, deadline)
        }

        fn notify(&mut self, method: &str) -> Result<(), SessionError> {
            self.send(&json!({ "jsonrpc": "2.0", "method": method }))
        }
    }

    fn reader_loop(stdout: File, sender: mpsc::Sender<Option<Value>>) {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if let Ok(message) = serde_json::from_str::<Value>(line.trim())
                && sender.send(Some(message)).is_err()
            {
                return;
            }
        }
        let _ = sender.send(None);
    }

    fn handshake(session: &mut McpSession, id: u64) -> Result<(), String> {
        let response = session
            .request(
                id,
                "initialize",
                json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {"name": "poem-mcp", "version": env!("CARGO_PKG_VERSION")}
                }),
                HANDSHAKE_TIMEOUT,
            )
            .map_err(SessionError::into_message)?;
        if let Some(error) = response.get("error") {
            return Err(format!("initialize rejected: {}", rpc_error_text(error)));
        }
        session
            .notify("notifications/initialized")
            .map_err(SessionError::into_message)
    }

    /// cua-driver `mcp` running on a [`HiddenDesktop`], driven over stdio JSON-RPC.
    ///
    /// The driver is spawned and handshaken lazily, restarted once on a dead pipe, and killed on
    /// timeout, cancel and drop. Apps launched via [`HiddenDesktopCuaTransport::desktop`] live
    /// until the desktop is dropped, which happens when the last `Arc` goes away.
    pub struct HiddenDesktopCuaTransport {
        cua_exe: PathBuf,
        desktop: Arc<HiddenDesktop>,
        /// Driver process; separate from `session` so `cancel` can kill it mid-call.
        driver: Mutex<Option<Arc<DesktopChild>>>,
        session: Mutex<Option<McpSession>>,
        epoch: AtomicU64,
        next_id: AtomicU64,
    }

    impl HiddenDesktopCuaTransport {
        /// Creates the hidden desktop. The driver starts lazily on the first call.
        pub fn new(cua_exe: PathBuf) -> Result<Self, String> {
            if !cua_exe.is_file() {
                return Err(format!(
                    "cua-driver executable not found: `{}`",
                    cua_exe.display()
                ));
            }
            let desktop = Arc::new(HiddenDesktop::create()?);
            Ok(Self {
                cua_exe,
                desktop,
                driver: Mutex::new(None),
                session: Mutex::new(None),
                epoch: AtomicU64::new(0),
                next_id: AtomicU64::new(0),
            })
        }

        /// The owning desktop, for `launch_app` and diagnostics.
        pub fn desktop(&self) -> &Arc<HiddenDesktop> {
            &self.desktop
        }

        /// Pid of the running driver, if one is up.
        pub fn driver_pid(&self) -> Option<u32> {
            lock(&self.driver).as_ref().map(|child| child.pid())
        }

        fn next_request_id(&self) -> u64 {
            self.next_id.fetch_add(1, Ordering::Relaxed) + 1
        }

        fn driver_running(&self) -> bool {
            lock(&self.driver)
                .as_ref()
                .is_some_and(|child| child.is_running())
        }

        fn kill_driver(&self) {
            if let Some(child) = lock(&self.driver).take() {
                let _ = child.kill();
            }
        }

        fn reset(&self, slot: &mut Option<McpSession>) {
            *slot = None;
            self.kill_driver();
        }

        fn ensure_session(&self, slot: &mut Option<McpSession>) -> Result<(), String> {
            if slot.is_some() && self.driver_running() {
                return Ok(());
            }
            self.reset(slot);
            let mut child = self
                .desktop
                .spawn(&self.cua_exe, &["mcp".to_string()], &[])?;
            let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
                let _ = child.kill();
                return Err("cua-driver stdio pipes are unavailable".to_string());
            };
            let (sender, lines) = mpsc::channel();
            if let Err(error) = thread::Builder::new()
                .name("hidden-desktop-cua-reader".to_string())
                .spawn(move || reader_loop(stdout, sender))
            {
                let _ = child.kill();
                return Err(format!("failed to start cua-driver reader: {error}"));
            }
            *lock(&self.driver) = Some(Arc::new(child));
            let mut fresh = McpSession { stdin, lines };
            let id = self.next_request_id();
            if let Err(message) = handshake(&mut fresh, id) {
                self.kill_driver();
                return Err(format!("cua-driver handshake failed: {message}"));
            }
            *slot = Some(fresh);
            Ok(())
        }

        /// Sends one JSON-RPC request, restarting the driver once if it was unreachable.
        fn exchange(
            &self,
            method: &str,
            params: Value,
            timeout: Duration,
            label: &str,
        ) -> Result<Value, String> {
            let epoch = self.epoch.load(Ordering::SeqCst);
            let mut guard = lock(&self.session);
            let cancelled = || self.epoch.load(Ordering::SeqCst) != epoch;
            for attempt in 0..2 {
                self.ensure_session(&mut guard)?;
                let id = self.next_request_id();
                let Some(session) = guard.as_mut() else {
                    return Err("cua-driver session is unavailable".to_string());
                };
                match session.request(id, method, params.clone(), timeout) {
                    Ok(response) => return Ok(response),
                    Err(SessionError::NotSent(message)) => {
                        self.reset(&mut guard);
                        if cancelled() {
                            return Err(CANCELLED_MESSAGE.to_string());
                        }
                        if attempt == 0 {
                            continue;
                        }
                        return Err(message);
                    }
                    Err(SessionError::Lost(message)) => {
                        self.reset(&mut guard);
                        return Err(if cancelled() {
                            CANCELLED_MESSAGE.to_string()
                        } else {
                            message
                        });
                    }
                    Err(SessionError::Timeout) => {
                        self.reset(&mut guard);
                        return Err(format!(
                            "cua-driver {label} timed out after {} ms",
                            timeout.as_millis()
                        ));
                    }
                }
            }
            Err("cua-driver session could not be restarted".to_string())
        }
    }

    impl Drop for HiddenDesktopCuaTransport {
        fn drop(&mut self) {
            // Kill the driver first; `desktop` drops afterwards and tears down the apps.
            self.kill_driver();
        }
    }

    impl CuaToolTransport for HiddenDesktopCuaTransport {
        fn call_tool(
            &self,
            name: &str,
            args: Value,
            timeout: Duration,
        ) -> Result<CuaToolResult, String> {
            let response = self.exchange(
                "tools/call",
                json!({ "name": name, "arguments": args }),
                timeout,
                name,
            )?;
            parse_tool_response(name, &response)
        }

        fn list_tool_names(&self, timeout: Duration) -> Result<Vec<String>, String> {
            let response = self.exchange("tools/list", json!({}), timeout, "tools/list")?;
            if let Some(error) = response.get("error") {
                return Err(format!("tools/list failed: {}", rpc_error_text(error)));
            }
            Ok(response
                .pointer("/result/tools")
                .and_then(Value::as_array)
                .map(|tools| {
                    tools
                        .iter()
                        .filter_map(|tool| tool.get("name").and_then(Value::as_str))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default())
        }

        fn cancel(&self) {
            self.epoch.fetch_add(1, Ordering::SeqCst);
            self.kill_driver();
        }
    }

    fn rpc_error_text(error: &Value) -> String {
        error
            .get("message")
            .and_then(Value::as_str)
            .map_or_else(|| error.to_string(), str::to_string)
    }

    fn text_of(content: &[Value]) -> Option<String> {
        let texts: Vec<&str> = content
            .iter()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect();
        (!texts.is_empty()).then(|| texts.join("\n"))
    }

    fn parse_tool_response(name: &str, response: &Value) -> Result<CuaToolResult, String> {
        if let Some(error) = response.get("error") {
            return Err(format!("cua-driver {name} failed: {}", rpc_error_text(error)));
        }
        let result = response
            .get("result")
            .ok_or_else(|| format!("cua-driver {name} returned no result"))?;
        let content: Vec<Value> = result
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if result.get("isError").and_then(Value::as_bool) == Some(true) {
            return Err(text_of(&content)
                .unwrap_or_else(|| format!("cua-driver {name} reported an error")));
        }
        let structured = result
            .get("structuredContent")
            .filter(|value| !value.is_null())
            .cloned()
            .or_else(|| {
                text_of(&content)
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                    .filter(Value::is_object)
            })
            .unwrap_or(Value::Null);
        Ok(CuaToolResult {
            structured,
            content,
        })
    }

    #[cfg(test)]
    mod live {
        use super::*;

        /// Hidden-desktop end-to-end check. Starts cua-driver and Task Manager on a private desktop,
        /// verifies the user's cursor, foreground window and existing Notepad are untouched,
        /// then confirms every spawned process is gone after drop.
        #[test]
        #[ignore = "live: starts cua-driver and Task Manager on a hidden desktop"]
        fn hidden_desktop_live_smoke() {
            let driver_exe = std::env::var(crate::CUA_DRIVER_EXE_ENV)
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("D:/poem/cua-target/release/cua-driver.exe"));
            let protect_pid = std::env::var("POEM_TEST_PROTECT_PID")
                .ok()
                .and_then(|value| value.trim().parse::<u32>().ok());
            let cursor_before = super::super::win32::cursor_pos();
            let foreground_before = super::super::win32::foreground_window();

            let transport =
                HiddenDesktopCuaTransport::new(driver_exe).expect("create hidden desktop");
            let timeout = Duration::from_secs(30);
            let tools = transport.list_tool_names(timeout).expect("tools/list");
            assert_eq!(tools.len(), 63, "tool count: {tools:?}");

            let initial = transport
                .call_tool("list_windows", json!({}), timeout)
                .expect("list_windows");
            assert_eq!(
                initial.structured["windows"],
                json!([]),
                "hidden desktop must start empty: {}",
                initial.structured
            );

            let desktop = Arc::clone(transport.desktop());
            let driver_pid = transport.driver_pid().expect("driver pid");
            let app = std::env::var("POEM_TEST_HIDDEN_DESKTOP_APP")
                .unwrap_or_else(|_| "taskmgr.exe".to_string());
            let launcher_pid = desktop
                .launch_app(&app, &[])
                .unwrap_or_else(|error| panic!("launch_app {app}: {error}"));
            eprintln!("driver pid {driver_pid}, app {app} launcher pid {launcher_pid}");

            let deadline = Instant::now() + Duration::from_secs(10);
            let window = loop {
                let listed = transport
                    .call_tool("list_windows", json!({}), timeout)
                    .expect("list_windows poll");
                let found = listed.structured["windows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|window| window["title"].as_str().is_some_and(|title| !title.is_empty()))
                    .cloned();
                if let Some(window) = found {
                    break window;
                }
                assert!(
                    Instant::now() < deadline,
                    "no {app} window on hidden desktop within 10 s; last: {}",
                    listed.structured
                );
                thread::sleep(Duration::from_millis(500));
            };
            let window_pid = window["pid"].as_u64().expect("window pid") as u32;
            eprintln!("{app} window pid {window_pid}: {window}");
            if let Some(protect) = protect_pid {
                assert_ne!(window_pid, protect, "driver listed the user's Notepad");
            }

            let capture = transport
                .call_tool(
                    "get_window_state",
                    json!({
                        "pid": window_pid,
                        "window_id": window["window_id"],
                        "include_screenshot": true
                    }),
                    timeout,
                )
                .expect("get_window_state screenshot");
            assert!(
                capture.structured["screenshot_error"].is_null(),
                "hidden-desktop screenshot failed: {}",
                capture.structured
            );
            assert!(
                capture.structured["screenshot_width"].as_u64().unwrap_or(0) > 0
                    && capture.structured["screenshot_height"].as_u64().unwrap_or(0) > 0,
                "hidden-desktop screenshot has no dimensions: {}",
                capture.structured
            );
            assert!(
                capture.content.iter().any(|part| part["type"] == "image"),
                "hidden-desktop screenshot returned no image content: {:?}",
                capture.content
            );

            let on_desktop = desktop.window_pids().expect("window_pids");
            assert!(
                on_desktop.contains(&window_pid),
                "window pid {window_pid} missing from desktop pids {on_desktop:?}"
            );
            let mut spawned = vec![launcher_pid, driver_pid, window_pid];
            spawned.extend(on_desktop);
            spawned.sort_unstable();
            spawned.dedup();

            assert_eq!(
                super::super::win32::cursor_pos(),
                cursor_before,
                "user cursor moved"
            );
            assert_eq!(
                super::super::win32::foreground_window(),
                foreground_before,
                "user foreground window changed"
            );

            drop(transport);
            drop(desktop);

            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let alive: Vec<u32> = spawned
                    .iter()
                    .copied()
                    .filter(|pid| super::super::win32::process_alive(*pid))
                    .collect();
                if alive.is_empty() {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "processes still alive after hidden desktop drop: {alive:?}"
                );
                thread::sleep(Duration::from_millis(100));
            }
            if let Some(protect) = protect_pid {
                assert!(
                    super::super::win32::process_alive(protect),
                    "the protected process (pid {protect}) was killed"
                );
            }
            assert_eq!(
                super::super::win32::cursor_pos(),
                cursor_before,
                "user cursor moved during teardown"
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Non-Windows stubs. Every entry point reports that the platform is unsupported.
// ---------------------------------------------------------------------------------------------

#[cfg(not(windows))]
mod stub_impl {
    use std::fs::File;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::Value;

    use super::UNSUPPORTED_MESSAGE;
    use crate::{CuaToolResult, CuaToolTransport};

    fn unsupported<T>() -> Result<T, String> {
        Err(UNSUPPORTED_MESSAGE.to_string())
    }

    pub struct HiddenDesktop {
        _private: (),
    }

    impl HiddenDesktop {
        pub fn create() -> Result<Self, String> {
            unsupported()
        }

        pub fn name(&self) -> &str {
            ""
        }

        pub fn path(&self) -> String {
            String::new()
        }

        pub fn spawn(
            &self,
            _exe: &Path,
            _args: &[String],
            _env: &[(String, String)],
        ) -> Result<DesktopChild, String> {
            unsupported()
        }

        pub fn launch_app(&self, _name_or_path: &str, _args: &[String]) -> Result<u32, String> {
            unsupported()
        }

        pub fn terminate_all(&self) -> Result<Vec<u32>, String> {
            unsupported()
        }

        pub fn window_pids(&self) -> Result<Vec<u32>, String> {
            unsupported()
        }
    }

    impl crate::computer_use_cua::AppLauncher for HiddenDesktop {
        fn launch(&self, _app: &str, _args: &[String]) -> Result<u32, String> {
            unsupported()
        }

        fn teardown(&self) -> Result<Vec<u32>, String> {
            Ok(Vec::new())
        }
    }

    pub struct DesktopChild {
        pid: u32,
    }

    impl DesktopChild {
        pub fn pid(&self) -> u32 {
            self.pid
        }

        pub fn take_stdin(&mut self) -> Option<File> {
            None
        }

        pub fn take_stdout(&mut self) -> Option<File> {
            None
        }

        pub fn kill(&self) -> Result<(), String> {
            unsupported()
        }

        pub fn try_wait(&self) -> Result<Option<u32>, String> {
            unsupported()
        }

        pub fn is_running(&self) -> bool {
            false
        }
    }

    pub struct HiddenDesktopCuaTransport {
        desktop: Arc<HiddenDesktop>,
    }

    impl HiddenDesktopCuaTransport {
        pub fn new(_cua_exe: PathBuf) -> Result<Self, String> {
            unsupported()
        }

        pub fn desktop(&self) -> &Arc<HiddenDesktop> {
            &self.desktop
        }

        pub fn driver_pid(&self) -> Option<u32> {
            None
        }
    }

    impl CuaToolTransport for HiddenDesktopCuaTransport {
        fn call_tool(
            &self,
            _name: &str,
            _args: Value,
            _timeout: Duration,
        ) -> Result<CuaToolResult, String> {
            unsupported()
        }

        fn list_tool_names(&self, _timeout: Duration) -> Result<Vec<String>, String> {
            unsupported()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn terminate_guard_refuses_idle_and_self_pids() {
        assert!(check_not_self_or_system_pid(0, 77).is_err());
        assert!(check_not_self_or_system_pid(77, 77).is_err());
        assert!(check_not_self_or_system_pid(78, 77).is_ok());
    }

    #[test]
    #[ignore = "live: needs Windows and a hidden desktop job; spawns a child and terminates it"]
    #[cfg(windows)]
    fn terminate_owned_pid_refuses_process_outside_job() {
        // An unrelated child (not launched into the job) must be refused and must survive.
        let mut child = std::process::Command::new("cmd").args(["/C", "timeout", "/T", "30"]).spawn().unwrap();
        let desktop = HiddenDesktop::create().unwrap();
        let err = desktop.terminate_owned_pid(child.id()).unwrap_err();
        assert!(err.contains("not managed"), "{err}");
        assert!(child.try_wait().unwrap().is_none());
        let _ = child.kill();
    }

    #[test]
    fn desktop_name_has_pid_and_seconds() {
        assert_eq!(desktop_name(42, 1_700_000_000, 0), "PoemAgent-42-1700000000");
        assert_eq!(desktop_name(42, 1_700_000_000, 3), "PoemAgent-42-1700000000-3");
    }

    #[test]
    fn command_line_plain_args_are_unquoted() {
        assert_eq!(
            build_command_line(r"C:\Windows\notepad.exe", &["mcp".to_string()]),
            r"C:\Windows\notepad.exe mcp"
        );
        assert_eq!(build_command_line(r"C:\x\a.exe", &[r"C:\foo\bar".to_string()]), r"C:\x\a.exe C:\foo\bar");
    }

    #[test]
    fn command_line_quotes_spaces() {
        assert_eq!(
            build_command_line(r"C:\Program Files\app.exe", &["a b".to_string()]),
            r#""C:\Program Files\app.exe" "a b""#
        );
    }

    #[test]
    fn command_line_escapes_embedded_quotes() {
        assert_eq!(
            build_command_line("x.exe", &[r#"say "hi""#.to_string()]),
            r#"x.exe "say \"hi\"""#
        );
    }

    #[test]
    fn command_line_doubles_backslashes_before_quotes() {
        // arg is:  a\"b   ->  "a\\\"b"
        assert_eq!(
            build_command_line("x.exe", &[r#"a\"b"#.to_string()]),
            r#"x.exe "a\\\"b""#
        );
    }

    #[test]
    fn command_line_doubles_trailing_backslashes_inside_quotes() {
        // arg is:  x y\   ->  "x y\\"
        assert_eq!(
            build_command_line("x.exe", &[r"x y\".to_string()]),
            r#"x.exe "x y\\""#
        );
    }

    #[test]
    fn command_line_quotes_empty_arg() {
        assert_eq!(build_command_line("x.exe", &[String::new()]), r#"x.exe """#);
    }

    #[test]
    fn env_merge_overrides_case_insensitively_and_sorts() {
        let merged = merge_env(
            &pairs(&[("PATH", "a"), ("Keep", "1")]),
            &pairs(&[("path", "b"), ("NEW", "2"), ("bad=key", "x"), ("", "y")]),
        );
        assert_eq!(merged, pairs(&[("Keep", "1"), ("NEW", "2"), ("PATH", "b")]));
    }

    #[test]
    fn env_block_is_double_nul_terminated() {
        let block = encode_env_block(&pairs(&[("A", "1"), ("B", "2")]));
        let expected: Vec<u16> = "A=1\0B=2\0\0".encode_utf16().collect();
        assert_eq!(block, expected);
        assert_eq!(encode_env_block(&[]), vec![0, 0]);
    }

    #[test]
    fn path_dirs_put_system_dir_first_and_trim_quotes() {
        let dirs = search_dirs_from_path(
            r#""C:\a" ;; D:\b ;"#,
            Some(PathBuf::from(r"C:\Windows\System32")),
        );
        assert_eq!(
            dirs,
            vec![
                PathBuf::from(r"C:\Windows\System32"),
                PathBuf::from(r"C:\a"),
                PathBuf::from(r"D:\b"),
            ]
        );
    }

    #[test]
    fn app_resolution_searches_dirs_in_order_and_adds_exe() {
        let dirs = vec![PathBuf::from(r"C:\x"), PathBuf::from(r"D:\tools")];
        let wanted = PathBuf::from(r"D:\tools\notepad.exe");
        let found = resolve_app_path(
            "notepad",
            &dirs,
            |p| p == wanted.as_path(),
            |_| panic!("registry must not be consulted when PATH resolves"),
        );
        assert_eq!(found, Some(wanted.clone()));
        let found = resolve_app_path(
            "notepad.exe",
            &dirs,
            |p| p == wanted.as_path(),
            |_| None,
        );
        assert_eq!(found, Some(wanted));
    }

    #[test]
    fn app_resolution_falls_back_to_app_paths() {
        let found = resolve_app_path(
            "foo.exe",
            &[PathBuf::from(r"C:\x")],
            |_| false,
            |file| {
                assert_eq!(file, "foo.exe");
                Some(PathBuf::from(r"E:\Apps\foo.exe"))
            },
        );
        assert_eq!(found, Some(PathBuf::from(r"E:\Apps\foo.exe")));
    }

    #[test]
    fn app_resolution_never_searches_current_directory() {
        let found = resolve_app_path(
            "notepad.exe",
            &[],
            |p| p == Path::new("notepad.exe"),
            |_| None,
        );
        assert_eq!(found, None);
    }

    #[test]
    fn app_resolution_explicit_path_skips_search_and_registry() {
        let explicit = PathBuf::from(r"D:\tools\notepad.exe");
        let found = resolve_app_path(
            r"D:\tools\notepad",
            &[PathBuf::from(r"C:\x")],
            |p| p == explicit.as_path(),
            |_| panic!("explicit paths must not consult App Paths"),
        );
        assert_eq!(found, Some(explicit));
        let missing = resolve_app_path(r"D:\nope\app.exe", &[], |_| false, |_| panic!());
        assert_eq!(missing, None);
    }

    #[test]
    fn app_path_value_parses_quoted_and_plain() {
        assert_eq!(
            parse_app_path_value(r#""C:\Program Files\x.exe" -arg"#),
            Some(PathBuf::from(r"C:\Program Files\x.exe"))
        );
        assert_eq!(
            parse_app_path_value(r"C:\x\y.exe"),
            Some(PathBuf::from(r"C:\x\y.exe"))
        );
        assert_eq!(parse_app_path_value("   "), None);
    }

    fn trusted_fixture() -> Vec<PathBuf> {
        trusted_search_dirs(
            Some(r"C:\Windows"),
            Some(r"C:\Program Files"),
            Some(r"C:\Program Files (x86)"),
        )
    }

    #[test]
    fn trusted_dirs_are_system_root_and_program_files_only() {
        let dirs = trusted_fixture();
        assert_eq!(
            dirs,
            vec![
                PathBuf::from(r"C:\Windows"),
                PathBuf::from(r"C:\Windows\System32"),
                PathBuf::from(r"C:\Windows\SysWOW64"),
                PathBuf::from(r"C:\Program Files"),
                PathBuf::from(r"C:\Program Files (x86)"),
            ]
        );
        assert!(trusted_search_dirs(None, None, None).is_empty());
    }

    #[test]
    fn bare_name_picks_trusted_system_exe_over_user_writable_path_entry() {
        // The user-writable dir comes first on PATH and holds a planted notepad.exe.
        let planted = PathBuf::from(r"C:\Users\me\bin\notepad.exe");
        let real = PathBuf::from(r"C:\Windows\System32\notepad.exe");
        let present = [planted.clone(), real.clone()];
        let trusted = trusted_fixture();
        let other = vec![PathBuf::from(r"C:\Users\me\bin")];
        let found = resolve_trusted_app_path(
            "notepad",
            &trusted,
            &other,
            |p| present.iter().any(|q| q == p),
            |_| None,
        );
        assert_eq!(found, Ok(real));
    }

    #[test]
    fn bare_name_only_in_untrusted_path_dir_is_refused() {
        let planted = PathBuf::from(r"C:\Users\me\bin\notepad.exe");
        let trusted = trusted_fixture();
        let other = vec![PathBuf::from(r"C:\Users\me\bin")];
        let err = resolve_trusted_app_path(
            "notepad",
            &trusted,
            &other,
            |p| p == planted.as_path(),
            |_| None,
        )
        .expect_err("a PATH-only hit must not launch");
        assert!(err.contains("not in a trusted system directory"), "{err}");
        assert!(err.contains("full path"), "{err}");
    }

    #[test]
    fn bare_name_missing_everywhere_is_refused() {
        let err = resolve_trusted_app_path("nope", &trusted_fixture(), &[], |_| false, |_| None)
            .expect_err("missing app");
        assert!(err.contains("not found in a trusted"), "{err}");
    }

    #[test]
    fn app_paths_entry_outside_trusted_roots_is_refused() {
        let user_exe = PathBuf::from(r"C:\Users\me\AppData\Local\tool\tool.exe");
        let err = resolve_trusted_app_path(
            "tool",
            &trusted_fixture(),
            &[],
            |p| p == user_exe.as_path(),
            |file| {
                assert_eq!(file, "tool.exe");
                Some(user_exe.clone())
            },
        )
        .expect_err("user-writable App Paths target must be refused");
        assert!(err.contains("not in a trusted system directory"), "{err}");
    }

    #[test]
    fn app_paths_entry_under_program_files_is_accepted() {
        let pf_exe = PathBuf::from(r"C:\Program Files\Tool\tool.exe");
        let found = resolve_trusted_app_path(
            "tool.exe",
            &trusted_fixture(),
            &[],
            |p| p == pf_exe.as_path(),
            |_| Some(pf_exe.clone()),
        );
        assert_eq!(found, Ok(pf_exe));
    }

    #[test]
    fn trusted_root_match_is_case_insensitive_and_not_a_prefix_match() {
        // `C:\Windows` must not accept `C:\WindowsEvil\x.exe`.
        let evil = PathBuf::from(r"C:\WindowsEvil\x.exe");
        let err = resolve_trusted_app_path(
            "x",
            &trusted_fixture(),
            &[],
            |_| false,
            |_| Some(evil.clone()),
        )
        .expect_err("prefix-only match is untrusted");
        assert!(err.contains("not in a trusted system directory"), "{err}");
        let upper = PathBuf::from(r"c:\WINDOWS\system32\x.exe");
        let found = resolve_trusted_app_path(
            "x",
            &trusted_fixture(),
            &[],
            |_| false,
            |_| Some(upper.clone()),
        );
        assert_eq!(found, Ok(upper));
    }

    #[test]
    fn explicit_path_skips_trust_check() {
        let explicit = PathBuf::from(r"C:\Users\me\bin\tool.exe");
        let found = resolve_trusted_app_path(
            r"C:\Users\me\bin\tool.exe",
            &trusted_fixture(),
            &[],
            |p| p == explicit.as_path(),
            |_| panic!("explicit paths must not consult App Paths"),
        );
        assert_eq!(found, Ok(explicit));
    }

    /// In-memory file system: path (lowercased) -> fingerprint. Stands in for `fs::metadata`.
    #[derive(Default)]
    struct FakeFiles {
        files: Mutex<HashMap<String, FileFingerprint>>,
    }

    impl FakeFiles {
        fn put(&self, path: &str, len: u64, secs: u64) {
            let modified = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs);
            self.files.lock().unwrap().insert(
                path.to_ascii_lowercase(),
                FileFingerprint { len, modified: Some(modified) },
            );
        }

        fn fingerprint(&self, path: &Path) -> Option<FileFingerprint> {
            self.files.lock().unwrap().get(&path.to_string_lossy().to_ascii_lowercase()).copied()
        }
    }

    /// Scripted approver. Records every question. `on_ask` runs before the answer, to model a
    /// file that changes while the user is deciding.
    struct MockApprover {
        decision: UntrustedAppDecision,
        asked: Mutex<Vec<PathBuf>>,
        on_ask: Option<Box<dyn Fn() + Send + Sync>>,
    }

    impl MockApprover {
        fn new(decision: UntrustedAppDecision) -> Self {
            Self { decision, asked: Mutex::new(Vec::new()), on_ask: None }
        }

        fn asked_count(&self) -> usize {
            self.asked.lock().unwrap().len()
        }
    }

    impl UntrustedAppApprover for MockApprover {
        fn approve(&self, _app_name: &str, full_path: &Path) -> UntrustedAppDecision {
            self.asked.lock().unwrap().push(full_path.to_path_buf());
            if let Some(hook) = &self.on_ask {
                hook();
            }
            self.decision
        }
    }

    fn untrusted_exe() -> PathBuf {
        PathBuf::from(r"C:\Users\me\bin\tool.exe")
    }

    /// Runs the untrusted-launch decision for `located` against the fake files.
    fn authorize_with(
        files: &FakeFiles,
        approvals: &UntrustedApprovals,
        approver: &dyn UntrustedAppApprover,
        located: LocatedApp,
    ) -> Result<PathBuf, String> {
        authorize_launch("tool", located, &|p| files.fingerprint(p), approvals, approver)
    }

    fn untrusted_located(path: &Path) -> LocatedApp {
        LocatedApp { path: path.to_path_buf(), trusted: false }
    }

    #[test]
    fn untrusted_bare_name_asks_with_full_path_and_starts_on_approve() {
        let exe = untrusted_exe();
        let files = FakeFiles::default();
        files.put(&exe.to_string_lossy(), 10, 100);
        let approvals = UntrustedApprovals::default();
        let approver = MockApprover::new(UntrustedAppDecision::Approve);

        let started = authorize_with(&files, &approvals, &approver, untrusted_located(&exe));

        assert_eq!(started, Ok(exe.clone()));
        assert_eq!(approver.asked.lock().unwrap().as_slice(), std::slice::from_ref(&exe));
    }

    #[test]
    fn approval_is_reused_for_the_same_path_within_the_session_without_asking_again() {
        let exe = untrusted_exe();
        let files = FakeFiles::default();
        files.put(&exe.to_string_lossy(), 10, 100);
        let approvals = UntrustedApprovals::default();
        let approver = MockApprover::new(UntrustedAppDecision::Approve);

        authorize_with(&files, &approvals, &approver, untrusted_located(&exe)).expect("first");
        authorize_with(&files, &approvals, &approver, untrusted_located(&exe)).expect("second");

        assert_eq!(approver.asked_count(), 1, "second launch of the same file must not ask again");
    }

    #[test]
    fn approval_matches_exact_path_case_insensitively_and_not_other_paths() {
        let exe = untrusted_exe();
        let other = PathBuf::from(r"C:\Users\me\bin\other.exe");
        let files = FakeFiles::default();
        files.put(&exe.to_string_lossy(), 10, 100);
        files.put(&other.to_string_lossy(), 10, 100);
        let approvals = UntrustedApprovals::default();
        let approver = MockApprover::new(UntrustedAppDecision::Approve);

        authorize_with(&files, &approvals, &approver, untrusted_located(&exe)).expect("approve exe");
        let upper = PathBuf::from(r"C:\USERS\ME\BIN\TOOL.EXE");
        authorize_with(&files, &approvals, &approver, untrusted_located(&upper)).expect("same path");
        assert_eq!(approver.asked_count(), 1, "case-only difference is the same path");

        authorize_with(&files, &approvals, &approver, untrusted_located(&other)).expect("other");
        assert_eq!(approver.asked_count(), 2, "a different file must be asked about");
    }

    #[test]
    fn deny_refuses_and_does_not_start() {
        let exe = untrusted_exe();
        let files = FakeFiles::default();
        files.put(&exe.to_string_lossy(), 10, 100);
        let approvals = UntrustedApprovals::default();
        let approver = MockApprover::new(UntrustedAppDecision::Deny);

        let err = authorize_with(&files, &approvals, &approver, untrusted_located(&exe))
            .expect_err("user denied");
        assert!(err.contains("denied by the user"), "{err}");
        assert!(err.contains("not started"), "{err}");
        // A denial is not remembered: the next attempt asks again.
        authorize_with(&files, &approvals, &approver, untrusted_located(&exe)).expect_err("again");
        assert_eq!(approver.asked_count(), 2);
    }

    #[test]
    fn default_approver_without_interaction_refuses() {
        let exe = untrusted_exe();
        let files = FakeFiles::default();
        files.put(&exe.to_string_lossy(), 10, 100);
        let approvals = UntrustedApprovals::default();

        let err = authorize_with(&files, &approvals, &DenyUntrustedApps, untrusted_located(&exe))
            .expect_err("no interactive channel must fail closed");
        assert!(err.contains("denied by the user"), "{err}");
    }

    #[test]
    fn file_replaced_during_the_prompt_is_not_started() {
        let exe = untrusted_exe();
        let files = Arc::new(FakeFiles::default());
        files.put(&exe.to_string_lossy(), 10, 100);
        let approvals = UntrustedApprovals::default();
        let swapped = Arc::clone(&files);
        let swap_path = exe.to_string_lossy().into_owned();
        let approver = MockApprover {
            decision: UntrustedAppDecision::Approve,
            asked: Mutex::new(Vec::new()),
            on_ask: Some(Box::new(move || swapped.put(&swap_path, 999, 200))),
        };

        let err = authorize_with(&files, &approvals, &approver, untrusted_located(&exe))
            .expect_err("replaced file must be refused");
        assert!(err.contains("changed while waiting for approval"), "{err}");
        assert_eq!(approvals.lookup(&approval_key(&exe)), None, "no approval kept");
    }

    #[test]
    fn approval_does_not_survive_a_changed_file() {
        let exe = untrusted_exe();
        let files = FakeFiles::default();
        files.put(&exe.to_string_lossy(), 10, 100);
        let approvals = UntrustedApprovals::default();
        let approver = MockApprover::new(UntrustedAppDecision::Approve);
        authorize_with(&files, &approvals, &approver, untrusted_located(&exe)).expect("approved");

        // The file is replaced after approval. Same path, new size and mtime.
        files.put(&exe.to_string_lossy(), 11, 300);
        authorize_with(&files, &approvals, &approver, untrusted_located(&exe))
            .expect("re-approved after change");
        assert_eq!(approver.asked_count(), 2, "a changed file must be asked about again");
    }

    #[test]
    fn trusted_resolution_never_asks() {
        let real = PathBuf::from(r"C:\Windows\System32\notepad.exe");
        let files = FakeFiles::default();
        files.put(&real.to_string_lossy(), 10, 100);
        let approvals = UntrustedApprovals::default();
        let approver = MockApprover::new(UntrustedAppDecision::Deny);
        let located = LocatedApp { path: real.clone(), trusted: true };

        assert_eq!(authorize_with(&files, &approvals, &approver, located), Ok(real));
        assert_eq!(approver.asked_count(), 0, "trusted files must not prompt");
    }

    #[test]
    fn user_writable_path_hit_is_not_started_unasked_when_a_trusted_copy_exists() {
        // The planted copy is first on PATH; the trusted copy must win without a prompt.
        let planted = PathBuf::from(r"C:\Users\me\bin\notepad.exe");
        let real = PathBuf::from(r"C:\Windows\System32\notepad.exe");
        let present = [planted.clone(), real.clone()];
        let located = locate_app(
            "notepad",
            &trusted_fixture(),
            &[PathBuf::from(r"C:\Users\me\bin")],
            |p| present.iter().any(|q| q == p),
            |_| None,
        )
        .expect("located");
        assert_eq!(located, LocatedApp { path: real, trusted: true });
    }

    #[test]
    fn user_writable_only_hit_asks_with_full_path_and_is_not_started_unasked() {
        let planted = PathBuf::from(r"C:\Users\me\bin\notepad.exe");
        let located = locate_app(
            "notepad",
            &trusted_fixture(),
            &[PathBuf::from(r"C:\Users\me\bin")],
            |p| p == planted.as_path(),
            |_| None,
        )
        .expect("located");
        assert_eq!(located, LocatedApp { path: planted.clone(), trusted: false });

        let files = FakeFiles::default();
        files.put(&planted.to_string_lossy(), 10, 100);
        let approvals = UntrustedApprovals::default();
        let approver = MockApprover::new(UntrustedAppDecision::Deny);
        authorize_with(&files, &approvals, &approver, located).expect_err("denied");
        assert_eq!(approver.asked.lock().unwrap().as_slice(), std::slice::from_ref(&planted));
    }

    #[test]
    fn missing_untrusted_file_is_refused_without_asking() {
        let exe = untrusted_exe();
        let files = FakeFiles::default();
        let approvals = UntrustedApprovals::default();
        let approver = MockApprover::new(UntrustedAppDecision::Approve);

        let err = authorize_with(&files, &approvals, &approver, untrusted_located(&exe))
            .expect_err("missing file");
        assert!(err.contains("was not found"), "{err}");
        assert_eq!(approver.asked_count(), 0);
    }

    #[test]
    fn resolve_trusted_app_path_still_refuses_untrusted_hits() {
        // The existing refusal semantics are unchanged: the wrapper does not start an
        // untrusted file, which is what the default (deny) approver also enforces.
        let planted = PathBuf::from(r"C:\Users\me\bin\notepad.exe");
        let err = resolve_trusted_app_path(
            "notepad",
            &trusted_fixture(),
            &[PathBuf::from(r"C:\Users\me\bin")],
            |p| p == planted.as_path(),
            |_| None,
        )
        .expect_err("untrusted must not resolve through the trusted wrapper");
        assert!(err.contains("full path"), "{err}");
    }
}
