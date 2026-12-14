//! Process elevation probe (UIPI). A medium-integrity process cannot post input messages to a
//! window owned by an elevated process, so such targets are reported before any input is tried.

/// `Some(true)` when the process runs elevated, `Some(false)` when not, `None` when unknown
/// (access denied or not Windows). Access denied on an elevated process is itself a hint, but is
/// reported as unknown so callers never claim more than was measured.
#[cfg(windows)]
pub fn process_is_elevated(pid: u32) -> Option<bool> {
    use std::ffi::c_void;
    type Handle = *mut c_void;
    #[repr(C)]
    struct TokenElevation {
        is_elevated: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
    }
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
        fn GetTokenInformation(token: Handle, class: u32, info: *mut c_void, len: u32, ret: *mut u32) -> i32;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const TOKEN_QUERY: u32 = 0x8;
    const TOKEN_ELEVATION_CLASS: u32 = 20;
    // SAFETY: plain Win32 calls with valid out-pointers; every opened handle is closed.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut token: Handle = std::ptr::null_mut();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        CloseHandle(process);
        if opened == 0 {
            return None;
        }
        let mut info = TokenElevation { is_elevated: 0 };
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TOKEN_ELEVATION_CLASS,
            (&mut info as *mut TokenElevation).cast(),
            size_of::<TokenElevation>() as u32,
            &mut returned,
        );
        CloseHandle(token);
        (ok != 0).then_some(info.is_elevated != 0)
    }
}

#[cfg(not(windows))]
pub fn process_is_elevated(_pid: u32) -> Option<bool> {
    None
}

/// Whether this plugin process itself runs elevated.
#[cfg(windows)]
pub fn self_is_elevated() -> bool {
    process_is_elevated(std::process::id()).unwrap_or(false)
}

#[cfg(not(windows))]
pub fn self_is_elevated() -> bool {
    false
}

/// The model-facing message for input aimed at an elevated app from a non-elevated plugin.
pub fn elevated_target_message(app: &str) -> String {
    format!(
        "「{app}」以管理员权限运行，而本插件没有。Windows（UIPI）会拦截从低权限进程发给它的键盘和鼠标消息，\
         所以输入不会生效。请让用户关闭该应用后以普通权限重新打开，或改用不需要输入的方式。 / \
         `{app}` runs elevated and this plugin does not; Windows (UIPI) blocks input from a lower-integrity \
         process, so input to it would be silently dropped. Ask the user to restart it without administrator rights."
    )
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn own_process_elevation_is_readable() {
        assert!(process_is_elevated(std::process::id()).is_some());
    }

    #[test]
    fn message_names_the_app_and_uipi() {
        let text = elevated_target_message("regedit");
        assert!(text.contains("regedit") && text.contains("UIPI"));
    }
}
