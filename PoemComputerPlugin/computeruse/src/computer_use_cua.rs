//! cua-driver (MCP over stdio) backend for the computer-use helper commands.
//!
//! The Python bridge answers helper commands (`screenshot`, `click`, `key`, ...)
//! by running a one-shot helper process. This module answers the same commands by
//! calling `cua-driver mcp` tools over one persistent JSON-RPC stdio session.
//!
//! Input is either desktop scope (`scope: "desktop"`, physical screen coordinates, acts on
//! the user's real screen) or window scope (`scope: "window"` with `pid` + `window_id`,
//! window-local coordinates, background delivery). Desktop scope is refused unless it was
//! enabled explicitly; see [`DESKTOP_SCOPE_ENV`].
//!
//! Every backend lazily starts one cua-driver lifecycle session (`start_session`) and
//! passes its label as `session` to tools that accept it. The session is ended once by
//! [`CuaDriverBackend::finish`], [`CuaDriverBackend::cancel`], or drop. Ending a session
//! does not close apps it launched; their pids are reported by `launched_pids`.

use crate::computer_use::{
    COMPUTER_USE_ALLOW_DESKTOP_SCOPE_ENV, COMPUTER_USE_VIRTUAL_SCREEN_ENV, ISOLATED_CURSOR_NOTE,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};
use image::{Rgb, RgbImage};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Environment variable that overrides the cua-driver executable location.
pub const CUA_DRIVER_EXE_ENV: &str = "POEMAI_COMPUTER_USE_CUA_DRIVER";

/// Error for input that would act on the real desktop while desktop scope is disabled.
/// Refusal for a whole-desktop screenshot without desktop scope. Window mode captures only
/// granted windows through the virtual screen, so this path is never a fallback for them.
pub const DESKTOP_SCREENSHOT_DISABLED_MESSAGE: &str = "whole-desktop screenshot is disabled; set computerUse.allowDesktopScope=true (or POEMAI_COMPUTER_USE_ALLOW_DESKTOP_SCOPE=1) to capture the real desktop; otherwise use the granted-window capture (zoom/screenshot via the virtual screen, which hidden-desktop isolation enables)";
pub const DESKTOP_SCOPE_DISABLED_MESSAGE: &str ="desktop-scope input is disabled; set computerUse.allowDesktopScope=true (or POEMAI_COMPUTER_USE_ALLOW_DESKTOP_SCOPE=1) to let the agent drive the real desktop";

/// Budget for `start_session` / `end_session`, so shutdown never waits longer than this.
const SESSION_TIMEOUT: Duration = Duration::from_secs(3);

/// Tools whose input schema (cua-driver `tools.json`) declares a `session` property.
/// `session` is attached only to these.
const SESSION_TOOLS: [&str; 17] = [
    "get_desktop_state",
    "get_screen_size",
    "get_cursor_position",
    "list_apps",
    "list_windows",
    "get_window_state",
    "check_permissions",
    "clipboard_read",
    "clipboard_write",
    "click",
    "drag",
    "scroll",
    "type_text",
    "press_key",
    "hotkey",
    "move_cursor",
    "launch_app",
];

const MCP_PROTOCOL_VERSION: &str = "2025-06-18";
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const PRIMARY_DISPLAY_ID: i64 = 1;
const MAX_SCROLL_TICKS_PER_CALL: u64 = 50;
const MAX_KEY_REPEAT: u64 = 50;
const MODIFIER_NAMES: [&str; 4] = ["ctrl", "shift", "alt", "win"];
const EXE_FILE_NAMES: [&str; 2] = ["cua-driver.exe", "cua-driver"];
const CANCELLED_MESSAGE: &str = "cua-driver call cancelled";
/// How long a `list_windows` result is reused for window targeting.
const WINDOW_CACHE_TTL: Duration = Duration::from_millis(500);
/// How long a window capture is reused for pixel-targeted pointer actions.
const WINDOW_CAPTURE_TTL: Duration = Duration::from_secs(5);
/// Driver message when a screenshot was captured under another session; retried once after a refresh.
const SESSION_MISMATCH_TEXT: &str = "belongs to another session";
/// How long hidden-desktop `open_app` waits for a launched app's window.
const HIDDEN_LAUNCH_WINDOW_WAIT: Duration = Duration::from_secs(8);
/// Poll interval while waiting for the launched app's window.
const HIDDEN_LAUNCH_POLL: Duration = Duration::from_millis(400);

/// Executable stem of an app name or path: `C:\x\notepad.exe` and `notepad.exe` both give
/// `notepad`. A name without an extension is returned as is.
fn app_stem(app: &str) -> String {
    let tail = app.rsplit(['\\', '/']).next().unwrap_or(app);
    match tail.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_string(),
        _ => tail.to_string(),
    }
}

/// Parent of the per-launch browser profile dirs, under the system temp dir. One predictable name
/// lets leftovers from a session that never reached teardown be found and removed by hand.
const BROWSER_PROFILE_PARENT: &str = "poem-computer-use-profiles";
/// Per-process counter that keeps profile dir names distinct within one clock tick.
static PROFILE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Browser engine whose hidden-desktop launch gets a fresh profile instead of the user's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BrowserFamily {
    /// Chrome, Edge, Brave, Chromium, Vivaldi, Opera: selected with `--user-data-dir`.
    Chromium,
    /// Firefox: selected with `-profile <dir> -no-remote`.
    Firefox,
}

/// Browser family of `app` (a name or path), matched on its lowercase executable stem.
/// `None` for every other app, which launches with no arguments as before.
fn browser_family(app: &str) -> Option<BrowserFamily> {
    match app_stem(app).to_ascii_lowercase().as_str() {
        "chrome" | "msedge" | "brave" | "chromium" | "vivaldi" | "opera" => {
            Some(BrowserFamily::Chromium)
        }
        "firefox" => Some(BrowserFamily::Firefox),
        _ => None,
    }
}

/// Launch arguments that open `profile_dir`, a directory the caller created for this launch.
/// Pure: the caller decides which directory is passed, and it is never a user profile path.
fn browser_launch_args(family: BrowserFamily, profile_dir: &str) -> Vec<String> {
    match family {
        BrowserFamily::Chromium => vec![
            format!("--user-data-dir={profile_dir}"),
            "--no-first-run".to_string(),
            "--no-default-browser-check".to_string(),
        ],
        BrowserFamily::Firefox => vec![
            "-profile".to_string(),
            profile_dir.to_string(),
            "-no-remote".to_string(),
        ],
    }
}

/// Leaf name of a profile dir: process id, nanoseconds since the Unix epoch, and a sequence number.
fn profile_dir_leaf(pid: u32, nanos: u128, seq: u64) -> String {
    format!("{pid}-{nanos}-{seq}")
}

/// Creates a new, empty profile dir under [`BROWSER_PROFILE_PARENT`] in the system temp dir.
/// `create_dir` on the leaf fails if the name already exists, so a dir is never reused.
fn create_browser_profile_dir() -> Result<PathBuf, String> {
    let parent = std::env::temp_dir().join(BROWSER_PROFILE_PARENT);
    std::fs::create_dir_all(&parent)
        .map_err(|error| format!("browser profile parent {}: {error}", parent.display()))?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let seq = PROFILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = parent.join(profile_dir_leaf(std::process::id(), nanos, seq));
    std::fs::create_dir(&dir)
        .map_err(|error| format!("browser profile dir {}: {error}", dir.display()))?;
    Ok(dir)
}

/// Packaged (UWP / MSIX) apps whose windows are owned by a host process, not the granted exe.
///
/// Rule: a window is attributed to a grant through an alias only when BOTH hold:
/// (a) the window's app name (lowercase, no `.exe`) is listed for the grant's stem here, and
/// (b) the window's pid is one the harness itself launched for that same grant on the hidden
///     desktop (see `CuaDriverBackend::record_launched_for_grant`).
/// Condition (b) is what keeps other ApplicationFrameHost windows (other UWP apps) and any other
/// app out: a grant of `calc.exe` never allows `notepad` or an ApplicationFrameHost window whose
/// pid the harness did not launch. Entries are `(grant stem, aliases)`, both lowercase.
const PACKAGED_APP_ALIASES: [(&str, &[&str]); 3] = [
    (
        "calc",
        &["calculator", "calculatorapp", "applicationframehost"],
    ),
    ("notepad", &["notepad"]),
    ("mspaint", &["paint", "paintstudio.view"]),
];

/// Matches an executable-style target to an installed packaged-app record.
/// `list_apps` is authoritative for the app kind; aliases cover Windows names such as `calc.exe`
/// that differ from their packaged display names.
fn packaged_app_display_name(app: &str, installed: &[Value]) -> Option<String> {
    let target = grant_stem(&app_stem(app));
    installed.iter().find_map(|entry| {
        let kind = entry.get("kind").and_then(Value::as_str).unwrap_or_default();
        let launch_path = entry
            .get("launch_path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let packaged = kind.eq_ignore_ascii_case("uwp")
            || launch_path
                .to_ascii_lowercase()
                .starts_with("shell:appsfolder\\");
        if !packaged {
            return None;
        }
        let name = entry.get("name").and_then(Value::as_str).unwrap_or_default();
        let name_stem = grant_stem(&app_stem(name));
        let matches_alias = PACKAGED_APP_ALIASES
            .iter()
            .any(|(grant, aliases)| *grant == target && aliases.contains(&name_stem.as_str()));
        (name_stem == target || matches_alias).then(|| {
            if name.trim().is_empty() {
                app.to_string()
            } else {
                name.to_string()
            }
        })
    })
}

/// Refusal for a packaged Windows app. Mentions the `/computer isolation window` command and
/// carries the settings link the GUI turns into the isolation prompt.
fn packaged_app_refusal(app: &str, display_name: &str) -> String {
    format!(
        "\"{app}\" resolves to packaged Windows app \"{display_name}\". Windows does not place packaged-app activation on the private desktop, so it was not launched. To use it, switch Computer Use isolation to \"window\" (Settings > Computer Use, or `/computer isolation window` in the TUI; computerUse.isolation=window) and restart Poem; the app will run on the user's desktop, while Computer Use remains limited to apps approved with request_access. Only the user can change this setting; do not try to edit configuration files or call Config for it. [Open Computer Use settings](poemai://settings/computerUse)"
    )
}

/// How long a launched process may stay gone, with no window, before the launch is treated as a
/// packaged-app stub and failed immediately.
const LAUNCH_EXIT_GRACE: Duration = Duration::from_millis(1200);

/// Whether an executable path or size marks a packaged-app stub: it lives under a `WindowsApps`
/// directory (an app-execution alias or package payload), or it is a tiny system launcher such as
/// the 49 KB `calc.exe` that only forwards to the packaged app.
pub(crate) fn looks_like_packaged_stub(path: &str, size_bytes: Option<u64>) -> bool {
    let lower = path.replace('/', "\\").to_ascii_lowercase();
    if lower.contains("\\windowsapps\\") {
        return true;
    }
    let in_system = lower.contains("\\windows\\system32\\") || lower.contains("\\windows\\syswow64\\");
    let stem = app_stem(&lower);
    let known_stub = PACKAGED_APP_ALIASES.iter().any(|(grant, _)| *grant == stem);
    in_system && known_stub && size_bytes.is_some_and(|size| size < 128 * 1024)
}

/// Lowercase grant identifier without a trailing `.exe` (same suffixes `CuaTargetGrants::allows`
/// strips). `Calc.exe` and `calc` both give `calc`.
fn grant_stem(name: &str) -> String {
    let name = name.trim();
    name.strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".EXE"))
        .unwrap_or(name)
        .to_ascii_lowercase()
}

/// Whether `window_app` (lowercase, no `.exe`) is a listed packaged-app alias of `grant_stem`.
fn is_packaged_alias(grant_stem: &str, window_app: &str) -> bool {
    PACKAGED_APP_ALIASES
        .iter()
        .any(|(grant, aliases)| *grant == grant_stem && aliases.contains(&window_app))
}

/// Host process name that owns the windows of several packaged apps at once.
const PACKAGED_HOST_APP: &str = "applicationframehost";

/// Whether `window` is a packaged-app window of the grant with stem `target`, through an alias.
/// A host window (`ApplicationFrameHost`) is shared by every UWP app, so it is accepted only when
/// its title is the grant itself or one of its aliases. Another UWP app's window (for example
/// `Photos`) is refused even if its pid was launched for the grant.
fn is_packaged_alias_window(target: &str, window: &WindowInfo) -> bool {
    let window_app = grant_stem(&window.app_name);
    if !is_packaged_alias(target, &window_app) {
        return false;
    }
    if window_app != PACKAGED_HOST_APP {
        return true;
    }
    let title = window.title.trim().to_ascii_lowercase();
    title != PACKAGED_HOST_APP && (title == target || is_packaged_alias(target, &title))
}

/// Longest side of a composite canvas in virtual-screen px; larger canvases are scaled down.
const VIRTUAL_CANVAS_MAX_SIDE: f64 = 8192.0;
/// Canvas size when no window is visible.
const VIRTUAL_EMPTY_SIZE: (i64, i64) = (1280, 720);
/// Background of the composite canvas (#202020).
const VIRTUAL_BACKGROUND: [u8; 3] = [0x20, 0x20, 0x20];
/// Flat fill (#303030) of a visible window whose content may not be shown (ungranted or failed).
const VIRTUAL_GRAY_WINDOW: [u8; 3] = [0x30, 0x30, 0x30];
/// JPEG quality used when the payload gives none (1..=100 scale).
const VIRTUAL_DEFAULT_JPEG_QUALITY: f64 = 80.0;
const REQUIRED_TOOLS: [&str; 16] = [
    "get_desktop_state",
    "get_screen_size",
    "get_cursor_position",
    "list_apps",
    "list_windows",
    "check_permissions",
    "clipboard_read",
    "clipboard_write",
    "click",
    "drag",
    "scroll",
    "type_text",
    "press_key",
    "hotkey",
    "move_cursor",
    "launch_app",
];

/// Result of a single cua-driver `tools/call`.
#[derive(Debug, Clone, PartialEq)]
pub struct CuaToolResult {
    /// `structuredContent` (or the JSON object embedded in the text content when absent).
    pub structured: Value,
    /// Raw MCP `content` items (image / text).
    pub content: Vec<Value>,
}

/// Transport that performs cua-driver MCP calls. Implemented by the stdio transport
/// in production and by mocks in tests.
pub trait CuaToolTransport: Send + Sync {
    fn call_tool(
        &self,
        name: &str,
        args: Value,
        timeout: Duration,
    ) -> Result<CuaToolResult, String>;

    /// Names of the tools advertised by the server (`tools/list`).
    fn list_tool_names(&self, timeout: Duration) -> Result<Vec<String>, String>;

    /// Aborts any in-flight call and discards the session. Default: no-op.
    fn cancel(&self) {}
}

/// Starts applications on the private hidden desktop. Implemented by `HiddenDesktop`.
///
/// When a backend has a launcher, `open_app` uses it instead of cua-driver `launch_app`, so
/// the app starts on the hidden desktop and never on the user's desktop.
pub trait AppLauncher: Send + Sync {
    /// Starts `app` (an executable name or path) with `args` and returns the launched process id.
    fn launch(&self, app: &str, args: &[String]) -> Result<u32, String>;

    /// Starts a Chromium browser with a DevTools pipe pair and returns its pid with the parent
    /// ends `(writer, reader)`. The default reports that the launcher has no such channel, and the
    /// caller falls back to a plain `launch`.
    fn launch_browser_with_cdp(
        &self,
        _app: &str,
        _args: &[String],
    ) -> Result<(u32, std::fs::File, std::fs::File), String> {
        Err("this launcher has no DevTools channel".to_string())
    }

    /// Terminates every process on the hidden desktop. Called on session end.
    fn teardown(&self) -> Result<Vec<u32>, String> {
        Ok(Vec::new())
    }

    /// Terminates one process started by `launch`. Used to undo a launch whose window never
    /// appeared, so retries do not accumulate processes. The default refuses; the pid then
    /// stays tracked and is ended by `teardown` at session end.
    fn terminate(&self, _pid: u32) -> Result<(), String> {
        Err("this launcher cannot terminate a single process".to_string())
    }

    /// Pids currently owning a window on the hidden desktop. Used by tests and diagnostics.
    fn window_pids(&self) -> Result<Vec<u32>, String> {
        Ok(Vec::new())
    }

    /// Resolves an app name or path to its executable path, or `None` when it is not installed.
    fn resolve(&self, _app: &str) -> Option<String> {
        None
    }

    /// Whether the process started by `launch` is still running. `None` means the launcher
    /// cannot tell. A launcher stub that hands activation to Windows and exits returns `false`.
    fn is_running(&self, _pid: u32) -> Option<bool> {
        None
    }

    /// Whether `app` resolves to a Windows packaged-app (UWP/MSIX) stub, from its executable
    /// location or size alone. Independent of `list_apps`, which can come back without
    /// packaged apps. `None` means unknown.
    fn resolves_to_packaged_app(&self, _app: &str) -> Option<bool> {
        None
    }

    /// Pids owning visible top-level windows on the user's real (input) desktop. Used only to
    /// notice a window that escaped the private desktop; the harness never touches those windows.
    fn real_desktop_window_pids(&self) -> Result<Vec<u32>, String> {
        Ok(Vec::new())
    }
}

/// Result of [`CuaDriverBackend::health_check`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuaHealth {
    pub ready: bool,
    pub tool_count: usize,
    pub missing_tools: Vec<String>,
    /// `uia` from `check_permissions`, when reported.
    pub accessibility: Option<bool>,
    pub error: Option<String>,
}

/// Computer-use helper backend that answers bridge helper commands via cua-driver.
pub struct CuaDriverBackend {
    transport: Arc<dyn CuaToolTransport>,
    /// Whether input without a window target may act on the real desktop.
    desktop_scope_allowed: bool,
    /// Apps the session runtime has granted; input without a window target must land in one.
    target_grants: CuaTargetGrants,
    /// Last `list_windows` result and when it was fetched.
    window_cache: Mutex<Option<(Instant, Vec<WindowInfo>)>>,
    window_cache_ttl: Duration,
    /// `(pid, window_id)` of the granted window the most recent grant-resolved click landed in.
    last_click_window: Mutex<Option<(u64, u64)>>,
    /// Pids the user allowed to take foreground focus this session.
    focus_approved: Mutex<std::collections::HashSet<u64>>,
    /// Geometry of the latest virtual-screen composite (`None` before the first one).
    last_composite: Mutex<Option<CompositeGeometry>>,
    /// Per-window capture scale `(screenshot px / bounds px)` from the latest composite.
    capture_scales: Mutex<HashMap<(u64, u64), (f64, f64)>>,
    /// Latest `get_window_state` capture per `(pid, window_id)`, for pixel-targeted pointer actions.
    window_captures: Mutex<HashMap<(u64, u64), WindowCapture>>,
    /// How long a window capture is reused for pixel-targeted pointer actions.
    window_capture_ttl: Duration,
    /// Virtual-screen mode: screenshot and zoom show one composite of the granted windows.
    virtual_screen: bool,
    /// What `screenshot` returns (image, UI element list, or both).
    screenshot_mode: ScreenshotMode,
    /// Hidden-desktop mode: the driver and every app run on a private desktop. Desktop scope
    /// is forced off, so no input can reach the real desktop.
    hidden_desktop: bool,
    /// Starts apps on the hidden desktop for `open_app`. `None` falls back to `launch_app`.
    app_launcher: Option<Arc<dyn AppLauncher>>,
    /// How long hidden-desktop `open_app` waits for the new window.
    launch_window_wait: Duration,
    /// Fresh browser profile dirs created for hidden-desktop launches. Removed on teardown.
    launch_profiles: Mutex<Vec<PathBuf>>,
    /// DevTools channels of browsers this backend launched, keyed by browser pid.
    cdp_channels: Mutex<HashMap<u64, Arc<crate::cdp::CdpChannel>>>,
    session: Mutex<SessionState>,
    /// Virtual-screen point (logical points) of the last successful click or scroll. The
    /// isolated mode has no physical mouse, so `cursor_position` reports this instead.
    last_acted_point: Mutex<Option<(i64, i64)>>,
    /// Isolated `mouse_down`: the point where the button was pressed. The press is replayed on
    /// `mouse_up` as a click (no movement) or a drag (moved), because the driver has no separate
    /// press/release tool.
    pending_mouse_down: Mutex<Option<(i64, i64)>>,
    /// Every call sent to the transport, with the `session` field. Test builds only.
    #[cfg(test)]
    recorded_calls: Mutex<Vec<(String, Value)>>,
}

/// One `get_window_state` capture of a window, as used for pixel-targeted pointer actions.
#[derive(Debug, Clone)]
struct WindowCapture {
    taken: Instant,
    /// Session label the capture was made under. Reuse requires the same label.
    session: Option<String>,
    /// Driver `capture_id`. Cleared once a click consumed it, since the driver consumes it.
    capture_id: Option<String>,
    /// Capture scale `(screenshot px / bounds px)` of this capture.
    scale: (f64, f64),
}

/// Resolved target of one pointer command.
#[derive(Debug, Clone)]
struct PointerTarget {
    scope: InputScope,
    /// Window-local (or desktop) coordinates to send.
    local: (i64, i64),
    /// Driver `capture_id` of the pixel baseline, when one exists.
    capture_id: Option<String>,
    /// The window the action targets, when it is window scoped.
    window: Option<WindowInfo>,
}

/// Where a composite canvas sits in virtual-screen px, and how it was scaled.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CompositeGeometry {
    /// Canvas origin in virtual-screen px.
    origin: (i64, i64),
    /// Canvas size in virtual-screen px, before any downscale.
    display: (i64, i64),
    /// Image size in px after the optional downscale (`display` when not scaled).
    image: (u32, u32),
}

/// Apps the session runtime has granted, shared with the cua backend.
///
/// Entries are the identifiers the backend reports as `bundleId` (on Windows the app name).
/// Matching is case-insensitive against a window's `app_name`. The default is empty, which
/// grants nothing.
#[derive(Clone, Default)]
pub struct CuaTargetGrants(Arc<Mutex<Vec<String>>>);

impl CuaTargetGrants {
    /// Replaces the whole grant set. Blank identifiers are dropped.
    pub fn replace<I: IntoIterator<Item = String>>(&self, ids: I) {
        *lock(&self.0) = ids
            .into_iter()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
            .collect();
    }

    /// The current grant identifiers, as stored.
    fn ids(&self) -> Vec<String> {
        lock(&self.0).clone()
    }

    /// Whether an app with this name is granted.
    pub fn allows(&self, app_name: &str) -> bool {
        let name = app_name.trim();
        // Windows reports the executable name (`Notepad.exe`) while a grant is the display name
        // (`Notepad`). Only a trailing `.exe` is dropped; the rest must match exactly.
        let stem = name
            .strip_suffix(".exe")
            .or_else(|| name.strip_suffix(".EXE"))
            .unwrap_or(name);
        // A grant can be a full executable path (`C:\Program Files\...\chrome.exe`). A bare name
        // (a window's app name) matches it by the path's file stem; a queried path must still
        // equal the grant exactly, so `C:\other\chrome.exe` never passes as another grant.
        let bare_name = !name.contains(['\\', '/', ':']);
        !name.is_empty()
            && lock(&self.0).iter().any(|granted| {
                granted.eq_ignore_ascii_case(name)
                    || granted.eq_ignore_ascii_case(stem)
                    || (bare_name
                        && granted.contains(['\\', '/'])
                        && app_stem(granted).eq_ignore_ascii_case(stem))
            })
    }
}

/// One entry of cua-driver `list_windows`, reduced to what targeting needs.
#[derive(Debug, Clone, PartialEq)]
struct WindowInfo {
    app_name: String,
    title: String,
    pid: u64,
    window_id: u64,
    /// Screen-absolute bounds in physical pixels.
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    on_screen: bool,
    minimized: bool,
    /// Higher means nearer the front. `None` means cua could not report the order.
    z_index: Option<i64>,
}

impl WindowInfo {
    fn parse(value: &Value) -> Option<Self> {
        let bounds = value.get("bounds")?;
        let edge = |key: &str| {
            bounds
                .get(key)
                .and_then(Value::as_f64)
                .filter(|number| number.is_finite())
                .map(|number| number.round() as i64)
        };
        let text = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        Some(Self {
            app_name: text("app_name"),
            title: text("title"),
            pid: value.get("pid").and_then(Value::as_u64)?,
            window_id: value.get("window_id").and_then(Value::as_u64)?,
            x: edge("x")?,
            y: edge("y")?,
            width: edge("width")?,
            height: edge("height")?,
            on_screen: flag(value, "is_on_screen"),
            minimized: flag(value, "minimized"),
            z_index: value.get("z_index").and_then(Value::as_i64),
        })
    }

    /// On screen, not minimized, and with a non-empty rectangle.
    fn is_visible(&self) -> bool {
        self.on_screen && !self.minimized && self.width > 0 && self.height > 0
    }

    fn contains(&self, (x, y): (i64, i64)) -> bool {
        self.is_visible()
            && x >= self.x
            && x < self.x + self.width
            && y >= self.y
            && y < self.y + self.height
    }
}

/// Window-scope fields for one resolved window. Input is always background-delivered.
fn window_scope(window: &WindowInfo) -> InputScope {
    InputScope::Window {
        pid: window.pid,
        window_id: window.window_id,
    }
}

/// Picks the nearest-front window from `candidates` (highest `z_index`). Fails closed when the
/// order is unknown or ambiguous.
fn top_window(candidates: &[&WindowInfo], what: &str) -> Result<WindowInfo, String> {
    match candidates {
        [] => Err(format!("no visible window {what}")),
        [only] => Ok((*only).clone()),
        many => {
            if many.iter().any(|window| window.z_index.is_none()) {
                return Err(format!(
                    "window order {what} is unknown; refusing to guess the target"
                ));
            }
            let top_z = many.iter().filter_map(|window| window.z_index).max();
            let tops: Vec<&&WindowInfo> = many
                .iter()
                .filter(|window| window.z_index == top_z)
                .collect();
            match tops.as_slice() {
                [top] => Ok((**top).clone()),
                _ => Err(format!(
                    "two windows share the top z-order {what}; refusing to guess the target"
                )),
            }
        }
    }
}

/// The window a screen point lands on, considering every visible window (granted or not),
/// so a granted window beneath an ungranted one is never picked.
fn topmost_window_at(windows: &[WindowInfo], point: (i64, i64)) -> Result<WindowInfo, String> {
    let hits: Vec<&WindowInfo> = windows.iter().filter(|window| window.contains(point)).collect();
    top_window(&hits, &format!("at ({}, {})", point.0, point.1))
}

/// Refuses a protected window (deny list) regardless of grants. Used on its own when desktop
/// scope is on, and as the first step of [`CuaDriverBackend::ensure_grantable`].
fn ensure_not_protected(window: &WindowInfo) -> Result<(), String> {
    match protected_window_reason(window, &host_window_markers()) {
        Some(reason) => Err(format!(
            "\"{}\" is {reason} and cannot be a computer-use target",
            window.app_name
        )),
        None => Ok(()),
    }
}

/// Windows that are never targeted, even when their app is granted. Returns why.
fn protected_window_reason(window: &WindowInfo, host_markers: &[String]) -> Option<&'static str> {
    let names = [
        window.app_name.to_ascii_lowercase(),
        window.title.to_ascii_lowercase(),
    ];
    let exact = |wanted: &str| names.iter().any(|name| name == wanted);
    let contains = |needle: &str| names.iter().any(|name| name.contains(needle));
    // Host identity comes from the app name only: a window whose title merely mentions
    // "poem" (for example a document) must stay targetable.
    let app = window.app_name.to_ascii_lowercase();
    if host_markers.iter().any(|marker| app.contains(marker.as_str())) {
        return Some("the Poem host window");
    }
    if exact("program manager") {
        return Some("the desktop");
    }
    if ["shell_traywnd", "shell_secondarytraywnd", "taskbar"]
        .iter()
        .any(|name| exact(name))
    {
        return Some("the taskbar");
    }
    if contains("windows security") || contains("user account control") || exact("consent") {
        return Some("a Windows security prompt");
    }
    // The taskbar and desktop are hosted by explorer.exe. Their titles are empty or generic, so
    // match them by shell title. A File Explorer folder window has a real title and stays allowed.
    if app == "explorer" || app == "explorer.exe" {
        let title = window.title.trim().to_ascii_lowercase();
        if title.is_empty()
            || ["program manager", "shell_traywnd", "shell_secondarytraywnd", "taskbar"]
                .contains(&title.as_str())
        {
            return Some("the Windows shell (taskbar or desktop)");
        }
    }
    None
}

/// Substrings that identify the Poem host's own windows: `poem` plus the running exe name.
fn host_window_markers() -> Vec<String> {
    let mut markers = vec!["poem".to_string()];
    if let Some(stem) = std::env::current_exe()
        .ok()
        .and_then(|path| path.file_stem().map(|stem| stem.to_string_lossy().to_ascii_lowercase()))
    {
        if stem.len() >= 3 && !markers.contains(&stem) {
            markers.push(stem);
        }
    }
    markers
}

/// Converts a screen-absolute point to window-local coordinates for window-scoped input.
///
/// `scale` is the window's capture scale, `(screenshot px / bounds px)` per axis, remembered
/// from the latest virtual-screen composite. The local point is measured in the window's
/// screenshot pixels, so `local = (screen - bounds.origin) * scale`. `(1.0, 1.0)` is used when
/// the scale is unknown.
///
/// ASSUMPTION, NOT YET VERIFIED LIVE: cua-driver expects window-scope coordinates in the
/// window screenshot's pixel space, and the window origin is `bounds.x`/`bounds.y`. If the
/// driver reports DPI-scaled or client-area-relative coordinates, change this function only.
fn screen_to_window_local(point: (i64, i64), window: &WindowInfo, scale: (f64, f64)) -> (i64, i64) {
    (
        ((point.0 - window.x) as f64 * scale.0).round() as i64,
        ((point.1 - window.y) as f64 * scale.1).round() as i64,
    )
}

/// Whether the payload names a window (`windowId` or `pid`), even partially.
fn has_window_fields(payload: &Value) -> bool {
    payload.get("windowId").is_some_and(|value| !value.is_null())
        || payload.get("pid").is_some_and(|value| !value.is_null())
}

/// Explicit `windowId` + `pid` from the payload, if given. Only one of the two is an error.
fn explicit_window_scope(command: &str, payload: &Value) -> Result<Option<InputScope>, String> {
    let window_id = payload.get("windowId").filter(|value| !value.is_null());
    let pid = payload.get("pid").filter(|value| !value.is_null());
    let mismatch = || {
        format!("{command}: windowId and pid must be provided together for window-scoped input")
    };
    match (window_id, pid) {
        (None, None) => Ok(None),
        (Some(window_id), Some(pid)) => match (window_id.as_u64(), pid.as_u64()) {
            (Some(window_id), Some(pid)) => Ok(Some(InputScope::Window { pid, window_id })),
            _ => Err(format!("{command}: windowId and pid must be unsigned integers")),
        },
        _ => Err(mismatch()),
    }
}


/// Lifecycle bookkeeping for the cua-driver session owned by one backend.
#[derive(Debug, Default)]
struct SessionState {
    /// Label of the started session; `None` when no session is active.
    label: Option<String>,
    /// A start was attempted for the current session (success or failure).
    start_attempted: bool,
    /// Pids of apps returned by `launch_app`. Never killed by this backend.
    launched_pids: Vec<u64>,
    /// `(grant stem, pid)` pairs the harness launched on the hidden desktop for that grant,
    /// including windows of packaged-app hosts that appeared during that launch. Gates alias
    /// matching in [`CuaDriverBackend::window_granted`].
    launched_for_grant: Vec<(String, u64)>,
    /// Most recent warning for the host (start/end failures, apps left open).
    warning: Option<String>,
}

/// Builds the lifecycle label `poem-<pid>-<unix-seconds>`. The label contains no secrets.
fn session_label_for(process_id: u32, unix_seconds: u64) -> String {
    format!("poem-{process_id}-{unix_seconds}")
}

/// Parses the `POEMAI_COMPUTER_USE_ALLOW_DESKTOP_SCOPE` value. Only `"1"` enables it.
fn desktop_scope_from_env_value(value: Option<&str>) -> bool {
    value.map(str::trim) == Some("1")
}

/// Reads `POEMAI_COMPUTER_USE_ALLOW_DESKTOP_SCOPE`; desktop scope is off unless it is `1`.
pub fn desktop_scope_from_env() -> bool {
    desktop_scope_from_env_value(
        std::env::var(COMPUTER_USE_ALLOW_DESKTOP_SCOPE_ENV)
            .ok()
            .as_deref(),
    )
}

/// Parses the `POEMAI_COMPUTER_USE_VIRTUAL_SCREEN` value. Only `"1"` enables it.
fn virtual_screen_from_env_value(value: Option<&str>) -> bool {
    value.map(str::trim) == Some("1")
}

/// Reads `POEMAI_COMPUTER_USE_VIRTUAL_SCREEN`; virtual-screen mode is off unless it is `1`.
pub fn virtual_screen_from_env() -> bool {
    virtual_screen_from_env_value(
        std::env::var(COMPUTER_USE_VIRTUAL_SCREEN_ENV)
            .ok()
            .as_deref(),
    )
}

/// Where the cua-driver and its apps run. Chosen from `POEMAI_COMPUTER_USE_ISOLATION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsolationMode {
    /// Driver and apps run on a private Win32 desktop the user never sees.
    HiddenDesktop,
    /// Driver runs on the user's desktop; input is limited to granted windows.
    Window,
}

/// Parses `POEMAI_COMPUTER_USE_ISOLATION`. Unset or empty means `Window`, the manual-run
/// default. The built-in MCP entry always sets the variable. An unknown value is an error,
/// never a silent fallback.
pub fn isolation_mode_from_env_value(value: Option<&str>) -> Result<IsolationMode, String> {
    match value.map(str::trim) {
        None | Some("") => Ok(IsolationMode::Window),
        Some("hidden-desktop") => Ok(IsolationMode::HiddenDesktop),
        Some("window") => Ok(IsolationMode::Window),
        Some(other) => Err(format!(
            "unknown POEMAI_COMPUTER_USE_ISOLATION value `{other}`; expected `hidden-desktop` or `window`"
        )),
    }
}

/// Reads `POEMAI_COMPUTER_USE_ISOLATION` from the process environment.
pub fn isolation_mode_from_env() -> Result<IsolationMode, String> {
    isolation_mode_from_env_value(
        std::env::var(crate::computer_use::COMPUTER_USE_ISOLATION_ENV)
            .ok()
            .as_deref(),
    )
}

/// What `screenshot` returns to the model.
///
/// `Text` exists for chat APIs that cannot carry images: the result is a list of the on-screen
/// UI elements (from the UIA tree) with click coordinates in screenshot pixels, so the model can
/// still operate the apps. `Both` is the server default: the image plus the same list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScreenshotMode {
    /// Image only (the historical behaviour).
    #[default]
    Image,
    /// UI element list only; no image is returned.
    Text,
    /// Image and UI element list.
    Both,
}

impl ScreenshotMode {
    /// Parses `image`, `text` or `both` (case-insensitive); anything else is `None`.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "image" => Some(Self::Image),
            "text" => Some(Self::Text),
            "both" => Some(Self::Both),
            _ => None,
        }
    }

    pub const fn includes_image(self) -> bool {
        matches!(self, Self::Image | Self::Both)
    }

    pub const fn includes_text(self) -> bool {
        matches!(self, Self::Text | Self::Both)
    }
}

/// Reads `POEMAI_COMPUTER_USE_SCREENSHOT_MODE`; unset or unknown means [`ScreenshotMode::Both`].
pub fn screenshot_mode_from_env() -> ScreenshotMode {
    std::env::var(crate::computer_use::COMPUTER_USE_SCREENSHOT_MODE_ENV)
        .ok()
        .and_then(|value| ScreenshotMode::parse(&value))
        .unwrap_or(ScreenshotMode::Both)
}

/// Where an input command acts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputScope {
    /// Screen-absolute coordinates on the user's real desktop.
    Desktop,
    /// Window-local coordinates, delivered to one window in the background.
    Window { pid: u64, window_id: u64 },
}

impl CuaDriverBackend {
    /// Backend that talks to `exe_path mcp` over a persistent stdio session.
    /// Desktop scope follows [`DESKTOP_SCOPE_ENV`]; this is the constructor used by the
    /// provider selector.
    pub fn new(exe_path: PathBuf) -> Self {
        Self::with_parts(
            Arc::new(StdioCuaTransport::new(exe_path)),
            desktop_scope_from_env(),
        )
        .with_virtual_screen(virtual_screen_from_env())
        .with_screenshot_mode(screenshot_mode_from_env())
    }

    /// Backend over an arbitrary transport (used by tests and alternative transports).
    /// Desktop scope is disabled unless [`CuaDriverBackend::with_desktop_scope`] enables it.
    pub fn with_transport(transport: Arc<dyn CuaToolTransport>) -> Self {
        Self::with_parts(transport, false)
    }

    fn with_parts(transport: Arc<dyn CuaToolTransport>, desktop_scope_allowed: bool) -> Self {
        Self {
            transport,
            desktop_scope_allowed,
            target_grants: CuaTargetGrants::default(),
            window_cache: Mutex::new(None),
            window_cache_ttl: WINDOW_CACHE_TTL,
            last_click_window: Mutex::new(None),
            focus_approved: Mutex::new(std::collections::HashSet::new()),
            last_composite: Mutex::new(None),
            capture_scales: Mutex::new(HashMap::new()),
            window_captures: Mutex::new(HashMap::new()),
            window_capture_ttl: WINDOW_CAPTURE_TTL,
            virtual_screen: false,
            screenshot_mode: ScreenshotMode::Image,
            hidden_desktop: false,
            app_launcher: None,
            launch_window_wait: HIDDEN_LAUNCH_WINDOW_WAIT,
            launch_profiles: Mutex::new(Vec::new()),
            cdp_channels: Mutex::new(HashMap::new()),
            session: Mutex::new(SessionState::default()),
            last_acted_point: Mutex::new(None),
            pending_mouse_down: Mutex::new(None),
            #[cfg(test)]
            recorded_calls: Mutex::new(Vec::new()),
        }
    }

    /// Sets whether input without a window target may act on the real desktop.
    /// Ignored in hidden-desktop mode, which always keeps desktop scope off.
    pub fn with_desktop_scope(mut self, allowed: bool) -> Self {
        self.desktop_scope_allowed = allowed && !self.hidden_desktop;
        self
    }

    /// Marks the backend as running on a private hidden desktop. Desktop scope is forced off:
    /// desktop-scope input would go through SendInput to the real desktop.
    pub fn with_hidden_desktop(mut self) -> Self {
        self.hidden_desktop = true;
        self.desktop_scope_allowed = false;
        self
    }

    /// Test-only: one raw driver call through the same session path the provider uses.
    #[cfg(test)]
    pub fn raw_tool_call(&self, name: &str, arguments: Value) -> Result<CuaToolResult, String> {
        self.call(name, arguments)
    }

    /// Test-only: every call sent to the transport so far, with the `session` field.
    #[cfg(test)]
    pub fn recorded_calls(&self) -> Vec<(String, Value)> {
        lock(&self.recorded_calls).clone()
    }

    /// Whether the backend is running on a private hidden desktop.
    pub fn is_hidden_desktop(&self) -> bool {
        self.hidden_desktop
    }

    /// Routes `open_app` through `launcher` (the hidden desktop) instead of cua-driver `launch_app`.
    pub fn with_app_launcher(mut self, launcher: Arc<dyn AppLauncher>) -> Self {
        self.app_launcher = Some(launcher);
        self
    }

    /// Executable path for `app` through the hidden-desktop launcher, or `None`.
    pub fn resolve_app(&self, app: &str) -> Option<String> {
        self.app_launcher.as_ref().and_then(|launcher| launcher.resolve(app))
    }

    /// Window pids on the hidden desktop, empty when no launcher is attached.
    pub fn hidden_desktop_window_pids(&self) -> Vec<u32> {
        self.app_launcher
            .as_ref()
            .and_then(|launcher| launcher.window_pids().ok())
            .unwrap_or_default()
    }

    /// Sets how long hidden-desktop `open_app` waits for the app's window.
    pub fn with_launch_window_wait(mut self, wait: Duration) -> Self {
        self.launch_window_wait = wait;
        self
    }

    /// Ends the session, then terminates every process on the hidden desktop. Idempotent.
    /// Returns the window pids that were terminated, or the error text.
    pub fn teardown_hidden_desktop(&self) -> Result<Vec<u32>, String> {
        self.finish();
        let result = match &self.app_launcher {
            Some(launcher) => launcher.teardown(),
            None => Ok(Vec::new()),
        };
        lock(&self.cdp_channels).clear();
        // Apps are terminated by the launcher teardown, so their profile files can be removed now.
        self.remove_launch_profiles();
        result
    }

    /// Removes the browser profile dirs created for hidden-desktop launches. Best effort: a dir
    /// still held by a live process is logged and left under [`BROWSER_PROFILE_PARENT`].
    fn remove_launch_profiles(&self) {
        let dirs = std::mem::take(&mut *lock(&self.launch_profiles));
        for dir in dirs {
            if let Err(error) = std::fs::remove_dir_all(&dir) {
                tracing::warn!(path = %dir.display(), %error, "browser profile dir not removed");
            }
        }
    }

    /// Sets virtual-screen mode. When on, screenshot, zoom, and display queries use one
    /// composite of the granted windows instead of the whole desktop.
    pub fn with_virtual_screen(mut self, enabled: bool) -> Self {
        self.virtual_screen = enabled;
        self
    }

    /// Sets what virtual-screen `screenshot` returns. Library users keep `Image` unless they
    /// ask; the server entry point reads `POEMAI_COMPUTER_USE_SCREENSHOT_MODE`.
    pub fn with_screenshot_mode(mut self, mode: ScreenshotMode) -> Self {
        self.screenshot_mode = mode;
        self
    }

    /// Remembered capture scale of `window` from the latest composite; `(1.0, 1.0)` if unknown.
    fn capture_scale(&self, window: &WindowInfo) -> (f64, f64) {
        lock(&self.capture_scales)
            .get(&(window.pid, window.window_id))
            .copied()
            .unwrap_or((1.0, 1.0))
    }

    /// Sets how long a window capture is reused for pixel-targeted pointer actions.
    pub fn with_window_capture_ttl(mut self, ttl: Duration) -> Self {
        self.window_capture_ttl = ttl;
        self
    }

    /// Sets how long a `list_windows` result is reused for targeting.
    pub fn with_window_cache_ttl(mut self, ttl: Duration) -> Self {
        self.window_cache_ttl = ttl;
        self
    }

    /// Shared handle to the grant list. The session runtime replaces its contents whenever
    /// its allowed apps change; targeting reads it on every input command.
    pub fn target_grants(&self) -> CuaTargetGrants {
        self.target_grants.clone()
    }

    /// Label of the active cua-driver session, if one was started.
    pub fn session_label(&self) -> Option<String> {
        lock(&self.session).label.clone()
    }

    /// Pids returned by `launch_app` calls. These apps are not closed on session end.
    pub fn launched_pids(&self) -> Vec<u64> {
        lock(&self.session).launched_pids.clone()
    }

    /// Latest warning for the host, e.g. a failed `start_session` or apps left open.
    pub fn last_warning(&self) -> Option<String> {
        lock(&self.session).warning.clone()
    }

    /// Ends the active session once (`end_session`, best effort). Idempotent: a later
    /// call without an active session does nothing. The next helper call starts a new
    /// session. Does not close apps the session launched.
    pub fn finish(&self) {
        let (label, pids) = {
            let mut state = lock(&self.session);
            let label = state.label.take();
            state.start_attempted = false;
            (label, state.launched_pids.clone())
        };
        let Some(label) = label else {
            return;
        };
        let mut warnings = Vec::new();
        if let Err(error) = self.bounded_end_session(&label) {
            warnings.push(format!(
                "cua-driver end_session failed for session `{label}`: {error}"
            ));
        }
        if !pids.is_empty() {
            let pids_text = pids
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            tracing::info!(session = %label, pids = %pids_text, "cua-driver session ended; launched apps left open");
            warnings.push(format!(
                "apps launched by computer use remain open (pids: {pids_text}); they were not closed"
            ));
        } else {
            tracing::info!(session = %label, "cua-driver session ended");
        }
        if !warnings.is_empty() {
            lock(&self.session).warning = Some(warnings.join("; "));
        }
    }

    /// Sends `end_session` on a detached thread and waits at most [`SESSION_TIMEOUT`], so a
    /// hung driver cannot block shutdown. A timed-out thread is left to finish on its own.
    fn bounded_end_session(&self, label: &str) -> Result<(), String> {
        let (sender, receiver) = mpsc::channel();
        let transport = Arc::clone(&self.transport);
        let arguments = json!({ "session": label });
        thread::spawn(move || {
            let result = transport
                .call_tool("end_session", arguments, SESSION_TIMEOUT)
                .map(|_| ());
            let _ = sender.send(result);
        });
        match receiver.recv_timeout(SESSION_TIMEOUT) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => Err(format!(
                "no reply within {} ms",
                SESSION_TIMEOUT.as_millis()
            )),
            Err(RecvTimeoutError::Disconnected) => Err("end_session thread stopped".to_string()),
        }
    }

    /// Aborts any in-flight cua-driver call and ends the active session.
    pub fn cancel(&self) {
        self.transport.cancel();
        self.finish();
    }

    /// Starts the session on the first call. A failure is recorded as a warning and the
    /// backend continues without a session.
    fn ensure_session(&self) {
        {
            let mut state = lock(&self.session);
            if state.start_attempted {
                return;
            }
            state.start_attempted = true;
        }
        let unix_seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let label = session_label_for(std::process::id(), unix_seconds);
        let result = self.transport.call_tool(
            "start_session",
            json!({ "session": label }),
            SESSION_TIMEOUT,
        );
        let mut state = lock(&self.session);
        match result {
            Ok(_) => state.label = Some(label),
            Err(error) => {
                state.warning = Some(format!(
                    "cua-driver start_session failed; continuing without a session: {error}"
                ));
            }
        }
    }

    /// Input gate for commands with no window target (desktop-scope input).
    fn require_desktop_scope(&self) -> Result<(), String> {
        if self.desktop_scope_allowed {
            Ok(())
        } else {
            Err(DESKTOP_SCOPE_DISABLED_MESSAGE.to_string())
        }
    }

    /// Lists on-screen windows, reusing a result for `window_cache_ttl`.
    fn visible_windows(&self) -> Result<Vec<WindowInfo>, String> {
        if let Some((fetched, windows)) = lock(&self.window_cache).as_ref()
            && fetched.elapsed() < self.window_cache_ttl
        {
            return Ok(windows.clone());
        }
        let windows = self.fetch_windows()?;
        *lock(&self.window_cache) = Some((Instant::now(), windows.clone()));
        Ok(windows)
    }

    /// Lists on-screen windows from the driver, bypassing the cache.
    fn fetch_windows(&self) -> Result<Vec<WindowInfo>, String> {
        let result = self.call("list_windows", json!({ "on_screen_only": true }))?;
        Ok(result
            .structured
            .get("windows")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(WindowInfo::parse)
            .collect())
    }

    /// Fail-closed gate for a window that input may target. Protected windows are refused
    /// even when their app is granted. The grant list is read live, so revocations apply
    /// to the next call.
    fn ensure_grantable(&self, window: &WindowInfo) -> Result<(), String> {
        ensure_not_protected(window)?;
        if !self.window_granted(window) {
            return Err(format!(
                "\"{}\" is not granted for this session; call request_access first",
                window.app_name
            ));
        }
        Ok(())
    }

    /// Resolves an explicit `windowId` + `pid` from the payload and verifies it before any
    /// input is sent. With desktop scope off, the window must be listed by `list_windows` and
    /// pass [`CuaDriverBackend::ensure_grantable`]. With desktop scope on, a listed window is
    /// still checked against the protected-window deny list, and an unlisted one passes
    /// through unchanged.
    fn explicit_target(&self, command: &str, payload: &Value) -> Result<Option<InputScope>, String> {
        let Some(scope) = explicit_window_scope(command, payload)? else {
            return Ok(None);
        };
        let InputScope::Window { pid, window_id } = scope else {
            return Ok(Some(scope));
        };
        let windows = self.visible_windows()?;
        match windows
            .iter()
            .find(|window| window.pid == pid && window.window_id == window_id)
        {
            Some(window) if self.desktop_scope_allowed => ensure_not_protected(window)?,
            Some(window) => self.ensure_grantable(window)?,
            None if self.desktop_scope_allowed => {}
            None => {
                return Err(format!(
                    "{command}: window {window_id} of pid {pid} is not a visible window; \
                     call request_access and list windows first"
                ));
            }
        }
        Ok(Some(scope))
    }

    /// Chooses where a pointer command (click, scroll) goes.
    ///
    /// Explicit `windowId` + `pid` is verified by [`CuaDriverBackend::explicit_target`], with
    /// coordinates already window-local. Otherwise
    /// desktop scope sends screen-absolute coordinates. Otherwise the window under the
    /// screen point must be the topmost visible window and belong to a granted app; its
    /// coordinates are converted to window-local. Nothing is ever clicked through to a
    /// window beneath it.
    fn pointer_target(
        &self,
        command: &str,
        payload: &Value,
        point: (i64, i64),
    ) -> Result<PointerTarget, String> {
        if let Some(scope) = self.explicit_target(command, payload)? {
            // Explicit coordinates are already window-local.
            let window = match scope {
                InputScope::Window { pid, window_id } => self.listed_window(pid, window_id)?,
                InputScope::Desktop => None,
            };
            let capture_id = match &window {
                Some(window) if self.pixel_baseline_needed() => {
                    self.ensure_window_capture(window)?.capture_id
                }
                _ => None,
            };
            return Ok(PointerTarget { scope, local: point, capture_id, window });
        }
        if self.desktop_scope_allowed {
            return Ok(PointerTarget {
                scope: InputScope::Desktop,
                local: point,
                capture_id: None,
                window: None,
            });
        }
        let windows = self.visible_windows()?;
        let top = topmost_window_at(&windows, point)?;
        self.ensure_grantable(&top)?;
        let (scale, capture_id) = if self.pixel_baseline_needed() {
            let capture = self.ensure_window_capture(&top)?;
            (capture.scale, capture.capture_id)
        } else {
            (self.capture_scale(&top), None)
        };
        Ok(PointerTarget {
            scope: window_scope(&top),
            local: screen_to_window_local(point, &top, scale),
            capture_id,
            window: Some(top),
        })
    }

    /// Whether pointer actions need a `get_window_state` pixel baseline on this connection.
    /// Virtual-screen and hidden-desktop modes address window pixels; the driver checks them.
    fn pixel_baseline_needed(&self) -> bool {
        self.virtual_screen || self.hidden_desktop
    }

    /// The listed on-screen window with this pid and window id, if any.
    fn listed_window(&self, pid: u64, window_id: u64) -> Result<Option<WindowInfo>, String> {
        Ok(self
            .visible_windows()?
            .into_iter()
            .find(|window| window.pid == pid && window.window_id == window_id))
    }

    /// Latest capture of `window` if it was made under the current session label and is
    /// younger than `window_capture_ttl`; otherwise a fresh `get_window_state` capture.
    fn ensure_window_capture(&self, window: &WindowInfo) -> Result<WindowCapture, String> {
        self.ensure_session();
        let label = self.session_label();
        let key = (window.pid, window.window_id);
        if let Some(capture) = lock(&self.window_captures).get(&key).cloned()
            && capture.session == label
            && capture.taken.elapsed() < self.window_capture_ttl
        {
            return Ok(capture);
        }
        self.capture_window(window).map(|(_, capture)| capture)
    }

    /// Drops the cached capture of `window` so the next pointer action captures it again.
    fn forget_window_capture(&self, window: &WindowInfo) {
        lock(&self.window_captures).remove(&(window.pid, window.window_id));
    }

    /// Marks the cached capture of `window` as consumed by a click, so no `capture_id` is reused.
    fn consume_capture_id(&self, window: &WindowInfo) {
        if let Some(capture) = lock(&self.window_captures).get_mut(&(window.pid, window.window_id)) {
            capture.capture_id = None;
        }
    }

    /// Sends one window-scoped pointer call. Click carries the pixel baseline's `capture_id`
    /// when the capture returned one. A `belongs to another session` error refreshes the capture
    /// and retries exactly once; any other error (including background_unavailable) is returned
    /// unchanged. Nothing is ever retried with `delivery_mode: "foreground"`.
    fn pointer_call(
        &self,
        tool: &str,
        mut arguments: Value,
        target: &PointerTarget,
    ) -> Result<CuaToolResult, String> {
        if tool == "click"
            && let Some(id) = &target.capture_id
        {
            arguments["capture_id"] = json!(id);
        }
        let first = self.call(tool, arguments.clone());
        let outcome = match first {
            Err(error) if is_session_mismatch(&error) => {
                let Some(window) = target.window.as_ref() else {
                    return Err(error);
                };
                // Refresh the pixel baseline on this connection, then retry exactly once.
                self.forget_window_capture(window);
                let fresh = self.ensure_window_capture(window)?;
                if tool == "click" {
                    match fresh.capture_id {
                        Some(id) => arguments["capture_id"] = json!(id),
                        None => {
                            if let Some(fields) = arguments.as_object_mut() {
                                fields.remove("capture_id");
                            }
                        }
                    }
                }
                self.call(tool, arguments)
            }
            other => other,
        };
        // A driver call consumes the capture_id even when it fails, so drop it.
        if let Some(window) = &target.window {
            self.consume_capture_id(window);
        }
        match outcome {
            Ok(result) => {
                // Only a successful pointer action makes its window the keyboard target.
                self.record_click_window(target.scope);
                Ok(result)
            }
            Err(error) => Err(map_background_error(tool, &error)),
        }
    }

    /// Chooses where a keyboard command (type, key) goes. It has no coordinates, so without
    /// an explicit or desktop target it uses the window last clicked in this session when that
    /// window is still present and granted, else the topmost window of the active app.
    fn keyboard_target(&self, command: &str, payload: &Value) -> Result<InputScope, String> {
        if let Some(scope) = self.explicit_target(command, payload)? {
            return Ok(scope);
        }
        if self.desktop_scope_allowed {
            return Ok(InputScope::Desktop);
        }
        let windows = self.visible_windows()?;
        let last_click = *lock(&self.last_click_window);
        if let Some((pid, window_id)) = last_click
            && let Some(window) = windows
                .iter()
                .find(|window| window.pid == pid && window.window_id == window_id)
            && self.ensure_grantable(window).is_ok()
        {
            return Ok(window_scope(window));
        }
        let active_name = self
            .list_apps()?
            .iter()
            .find(|app| flag(app, "active"))
            .and_then(|app| app.get("name").and_then(Value::as_str).map(str::to_string));
        if let Some(name) = active_name {
            let candidates: Vec<&WindowInfo> = windows
                .iter()
                .filter(|window| window.is_visible() && window.app_name.eq_ignore_ascii_case(&name))
                .collect();
            if !candidates.is_empty() {
                let top = top_window(&candidates, &format!("for app {name}"))?;
                self.ensure_grantable(&top)?;
                return Ok(window_scope(&top));
            }
        }
        Err("no target window for keyboard input; click inside the target app first".to_string())
    }

    fn record_click_window(&self, scope: InputScope) {
        if let InputScope::Window { pid, window_id } = scope {
            *lock(&self.last_click_window) = Some((pid, window_id));
        }
    }

    /// Rejects window targets for commands that only have desktop-scope support.
    fn desktop_only(&self, command: &str, payload: &Value) -> Result<(), String> {
        if has_window_fields(payload) {
            return Err(format!("{command} does not support window scope"));
        }
        self.require_desktop_scope()
    }

    fn record_launched_pid(&self, pid: u64) {
        let mut state = lock(&self.session);
        if !state.launched_pids.contains(&pid) {
            state.launched_pids.push(pid);
        }
    }

    /// Records a pid the harness launched (or saw appear during that launch) for `grant`.
    fn record_launched_for_grant(&self, grant: &str, pid: u64) {
        let mut state = lock(&self.session);
        let entry = (grant_stem(grant), pid);
        if !state.launched_for_grant.contains(&entry) {
            state.launched_for_grant.push(entry);
        }
    }

    /// Whether `window` belongs to a granted app. Two ways, both fail-closed:
    /// (a) the window's app name matches a grant as [`CuaTargetGrants::allows`] decides;
    /// (b) a packaged-app alias: the grant has an entry in [`PACKAGED_APP_ALIASES`], the window's
    ///     app name is one of that entry's aliases, and the window's pid was recorded by the
    ///     harness for that same grant on the hidden desktop.
    fn window_granted(&self, window: &WindowInfo) -> bool {
        if self.target_grants.allows(&window.app_name) {
            return true;
        }
        let state = lock(&self.session);
        self.target_grants.ids().iter().any(|granted| {
            let stem = grant_stem(granted);
            is_packaged_alias_window(&stem, window)
                && state
                    .launched_for_grant
                    .iter()
                    .any(|(grant, pid)| *grant == stem && *pid == window.pid)
        })
    }

    /// Verifies the handshake, the required tools, and `check_permissions`.
    /// Returns `Err` only when the handshake / tool listing itself fails.
    pub fn health_check(&self) -> Result<CuaHealth, String> {
        let names = self.transport.list_tool_names(HANDSHAKE_TIMEOUT)?;
        let tool_count = names.len();
        let missing_tools: Vec<String> = REQUIRED_TOOLS
            .iter()
            .filter(|required| !names.iter().any(|name| name == *required))
            .map(|required| (*required).to_string())
            .collect();
        if !missing_tools.is_empty() {
            return Ok(CuaHealth {
                ready: false,
                tool_count,
                error: Some(format!(
                    "cua-driver is missing required tools: {}",
                    missing_tools.join(", ")
                )),
                missing_tools,
                accessibility: None,
            });
        }
        match self.call("check_permissions", json!({})) {
            Ok(result) => Ok(CuaHealth {
                ready: true,
                tool_count,
                missing_tools,
                accessibility: result.structured.get("uia").and_then(Value::as_bool),
                error: None,
            }),
            Err(error) => Ok(CuaHealth {
                ready: false,
                tool_count,
                missing_tools,
                accessibility: None,
                error: Some(error),
            }),
        }
    }

    /// Answers one bridge helper command. `Ok` carries the helper `result` value,
    /// `Err` carries the failure message.
    pub fn helper_result(&self, command: &str, payload: Value) -> Result<Value, String> {
        match command {
            "screenshot" => self.screenshot(&payload),
            "zoom" if self.virtual_screen => self.virtual_zoom(&payload),
            "zoom" => Err(
                "zoom is not supported by cua-driver on Windows (no desktop-scope zoom and no PNG decoder wired)"
                    .to_string(),
            ),
            "click" => self.click(&payload),
            "type" => self.type_text(&payload),
            "key" => self.key(&payload),
            "scroll" => self.scroll(&payload),
            "drag" => self.drag(&payload),
            "move_mouse" => self.move_mouse(&payload),
            "mouse_down" if self.isolated_pointer() => self.isolated_mouse_down(),
            "mouse_up" if self.isolated_pointer() => self.isolated_mouse_up(),
            "mouse_down" | "mouse_up" | "hold_key" => Err(format!(
                "{command} is not supported by cua-driver on Windows"
            )),
            "open_app" => self.open_app(&payload),
            "frontmost_app" => self.frontmost_app(),
            "list_running_apps" => self.list_running_apps(),
            "list_installed_apps" => self.list_installed_apps(),
            "check_permissions" => self.check_permissions_value(),
            "read_clipboard" => self.read_clipboard(),
            "write_clipboard" => self.write_clipboard(&payload),
            "get_display_size" => self.get_display_size(),
            "list_displays" => Ok(json!([self.display_for_mode()?])),
            "cursor_position" => self.cursor_position(),
            "find_window_displays" => self.find_window_displays(&payload),
            "resolve_prepare_capture" => self.resolve_prepare_capture(&payload),
            "restore_hidden_apps" | "unhide_apps" => Ok(json!({ "restored": [] })),
            "prepare_for_action" => Ok(json!({ "hidden": [] })),
            "preview_hide_set" => Ok(json!([])),
            "user_denied_bundle_ids" => Ok(json!([])),
            "auto_unhide_enabled" => Ok(json!(false)),
            other => Err(format!(
                "unsupported computer-use helper command `{other}` for cua-driver"
            )),
        }
    }

    /// Calls one cua-driver tool. Starts the session before the first real call and adds
    /// `session` for tools whose schema accepts it.
    fn call(&self, name: &str, mut arguments: Value) -> Result<CuaToolResult, String> {
        self.ensure_session();
        if SESSION_TOOLS.contains(&name)
            && let Some(label) = self.session_label()
            && let Some(fields) = arguments.as_object_mut()
        {
            fields.insert("session".to_string(), json!(label));
        }
        #[cfg(test)]
        lock(&self.recorded_calls).push((name.to_string(), arguments.clone()));
        self.transport.call_tool(name, arguments, CALL_TIMEOUT)
    }

    fn screenshot(&self, payload: &Value) -> Result<Value, String> {
        if self.virtual_screen {
            return self.virtual_screenshot(payload);
        }
        // `get_desktop_state` returns the whole real desktop, not only granted windows. Without
        // desktop scope it must not leave the backend, so the grant-limited path is refused.
        if !self.desktop_scope_allowed {
            return Err(DESKTOP_SCREENSHOT_DISABLED_MESSAGE.to_string());
        }
        let target = [payload.get("targetWidth"), payload.get("targetHeight")]
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
            .max();
        let arguments = match target {
            Some(max_dimension) if max_dimension > 0 => {
                json!({ "max_image_dimension": max_dimension })
            }
            _ => json!({}),
        };
        let result = self.call("get_desktop_state", arguments)?;
        let base64 = result
            .content
            .iter()
            .find(|item| item.get("type").and_then(Value::as_str) == Some("image"))
            .and_then(|item| item.get("data").and_then(Value::as_str))
            .ok_or_else(|| "get_desktop_state returned no image content".to_string())?;
        let screen_width = number_field(&result.structured, "screen_width")?;
        let screen_height = number_field(&result.structured, "screen_height")?;
        let image_width = result
            .structured
            .get("screenshot_width")
            .and_then(Value::as_f64)
            .unwrap_or(screen_width);
        let image_height = result
            .structured
            .get("screenshot_height")
            .and_then(Value::as_f64)
            .unwrap_or(screen_height);
        Ok(json!({
            "base64": base64,
            "mimeType": "image/png",
            "width": image_width,
            "height": image_height,
            "displayWidth": screen_width,
            "displayHeight": screen_height,
            "originX": 0,
            "originY": 0,
            "displayId": PRIMARY_DISPLAY_ID
        }))
    }

    /// The DevTools channel for `scope`'s window, when that window belongs to a browser this
    /// backend launched. Attaches to the first page on first use.
    fn cdp_for_scope(&self, scope: InputScope) -> Option<Arc<crate::cdp::CdpChannel>> {
        let InputScope::Window { pid, .. } = scope else {
            return None;
        };
        let channel = lock(&self.cdp_channels).get(&pid).cloned();
        if channel.is_none() {
            eprintln!("[computer-use] no DevTools channel for window pid {pid}; known: {:?}", lock(&self.cdp_channels).keys().collect::<Vec<_>>());
        }
        let channel = channel?;
        if !channel.is_attached() {
            // The page target can take a moment to exist after launch.
            for _ in 0..20 {
                if channel.attach_first_page().is_ok() {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
        channel.is_attached().then_some(channel)
    }

    /// Converts window-local physical pixels to page CSS coordinates for a CDP browser window.
    fn cdp_point(
        &self,
        channel: &crate::cdp::CdpChannel,
        window: Option<&WindowInfo>,
        local: (i64, i64),
    ) -> Result<(f64, f64), String> {
        let metrics = channel.window_metrics()?;
        let width = window.map_or(0.0, |window| window.width as f64);
        Ok(metrics.page_point(local.0 as f64, local.1 as f64, width))
    }

    fn click(&self, payload: &Value) -> Result<Value, String> {
        let (x, y) = point_of(payload, "x", "y")?;
        let button = payload
            .get("button")
            .and_then(Value::as_str)
            .unwrap_or("left");
        if !matches!(button, "left" | "right" | "middle") {
            return Err(format!("unsupported mouse button `{button}`"));
        }
        let count = payload
            .get("count")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .clamp(1, 3);
        let point = (x, y);
        let target = self.pointer_target("click", payload, point)?;
        let (x, y) = target.local;
        if let Some(channel) = self.cdp_for_scope(target.scope) {
            let flags = modifier_names(payload.get("modifiers"))?
                .iter()
                .filter_map(|name| crate::cdp::modifier_bit(name))
                .fold(0, |acc, bit| acc | bit);
            let (px, py) = self.cdp_point(&channel, target.window.as_ref(), target.local)?;
            channel.click(px, py, button, count as u32, flags)?;
            self.record_click_window(target.scope);
            *lock(&self.last_acted_point) = Some(point);
            return Ok(Value::Null);
        }
        let mut arguments = json!({
            "x": x,
            "y": y,
            "button": button,
            "count": count
        });
        let modifiers = modifier_names(payload.get("modifiers"))?;
        if !modifiers.is_empty() {
            arguments["modifier"] = json!(modifiers);
        }
        apply_scope(&mut arguments, target.scope);
        // `pointer_call` records the window as the keyboard target only on success.
        self.pointer_call("click", arguments, &target)?;
        *lock(&self.last_acted_point) = Some(point);
        Ok(Value::Null)
    }

    fn type_text(&self, payload: &Value) -> Result<Value, String> {
        let text = payload
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing text".to_string())?;
        let scope = self.keyboard_target("type", payload)?;
        if let Some(channel) = self.cdp_for_scope(scope) {
            if !text.is_empty() {
                channel.insert_text(text)?;
            }
            return Ok(Value::Null);
        }
        if !text.is_empty() {
            self.reject_elevated_target(scope)?;
            let before = self.editable_values(scope);
            let mut arguments = json!({ "text": text });
            apply_scope(&mut arguments, scope);
            let background = self
                .call("type_text", arguments.clone())
                .map_err(|error| map_background_error("type_text", &error))
                .and_then(|_| self.verify_typed(scope, text, before.clone()));
            if let Err(error) = background {
                return self
                    .foreground_fallback("type_text", "type", arguments, scope, error)
                    .map(|_| Value::Null);
            }
        }
        Ok(Value::Null)
    }

    /// Reads `(element_token, value)` for every editable element with a readable value in the
    /// scoped window. `None` when the window cannot be read, so the caller cannot verify.
    fn editable_values(&self, scope: InputScope) -> Option<Vec<(String, String, bool)>> {
        let InputScope::Window { pid, window_id } = scope else {
            return None;
        };
        let tree = self
            .call(
                "get_window_state",
                json!({
                    "pid": pid,
                    "window_id": window_id,
                    "include_screenshot": false,
                    "include_accessibility_tree": true,
                    "tree_format": "elements",
                    "max_elements": TEXT_MODE_MAX_ELEMENTS
                }),
            )
            .ok()?;
        let elements = tree.structured.get("elements")?.as_array()?;
        Some(
            elements
                .iter()
                .filter(|element| {
                    let role = element.get("role").and_then(Value::as_str).unwrap_or_default();
                    matches!(role, "Edit" | "Document" | "ComboBox")
                        && element.get("enabled").and_then(Value::as_bool) != Some(false)
                })
                .filter_map(|element| {
                    let token = element.get("element_token")?.as_str()?.to_string();
                    let value = element.get("value").and_then(Value::as_str).unwrap_or_default();
                    let focused = element.get("focused").and_then(Value::as_bool).unwrap_or(false);
                    Some((token, value.to_string(), focused))
                })
                .collect(),
        )
    }

    /// Read-back check for background typing. If an editable control exists but none of them
    /// changed, retry through UIA `set_value` on the first one and fail loudly when that does
    /// not change anything either, instead of reporting a silent success.
    fn verify_typed(
        &self,
        scope: InputScope,
        text: &str,
        before: Option<Vec<(String, String, bool)>>,
    ) -> Result<(), String> {
        let Some(before) = before.filter(|values| !values.is_empty()) else {
            return Ok(()); // nothing readable, so nothing to verify against
        };
        let InputScope::Window { pid, window_id } = scope else {
            return Ok(());
        };
        let Some(after) = self.editable_values(scope) else {
            return Ok(());
        };
        // Tokens change with every snapshot, so compare by position.
        let changed = |a: &[(String, String, bool)]| {
            a.len() == before.len() && a.iter().zip(&before).any(|(x, y)| x.1 != y.1)
        };
        if changed(&after) || after.len() != before.len() {
            return Ok(());
        }
        let Some((token, current, _)) = after.iter().find(|e| e.2).or_else(|| after.first()).cloned() else {
            return Ok(());
        };
        let new_value = format!("{}{text}", current.trim_end_matches(['\r', '\n']));
        // `set_value` takes the element token with pid and window_id only; the `scope` and
        // `delivery_mode` fields that input calls carry are not part of its schema.
        let arguments = json!({ "pid": pid, "window_id": window_id, "element_token": token, "value": new_value });
        let wrote = self.call("set_value", arguments);
        if let Err(error) = &wrote {
            tracing::warn!(%error, "type: UIA set_value fallback failed");
        }
        let wrote = wrote.is_ok();
        let verified = wrote
            && self
                .editable_values(scope)
                .is_some_and(|values| values.iter().any(|(_, v, _)| v.contains(text)));
        if verified {
            Ok(())
        } else {
            Err("type: the text was sent but the focused control's value did not change, and a UIA set_value fallback did not work either. This app drops background keyboard input; the text was NOT entered.".to_string())
        }
    }

    /// Normalises a key sequence to the plugin vocabulary (`cmd` becomes `ctrl`, aliases resolved).
    fn map_sequence(&self, sequence: &str) -> Result<String, String> {
        let parts = sequence
            .split('+')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(map_key_name)
            .collect::<Result<Vec<String>, String>>()?;
        Ok(parts.join("+"))
    }

    fn key(&self, payload: &Value) -> Result<Value, String> {
        let sequence = payload
            .get("keySequence")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing keySequence".to_string())?;
        let repeat = payload
            .get("repeat")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .clamp(1, MAX_KEY_REPEAT);
        let scope = self.keyboard_target("key", payload)?;
        if let Some(channel) = self.cdp_for_scope(scope) {
            let (flags, key) = crate::cdp::parse_sequence(&self.map_sequence(sequence)?)?;
            for _ in 0..repeat {
                channel.press_key(&key, flags)?;
            }
            return Ok(Value::Null);
        }
        self.reject_elevated_target(scope)?;
        let (tool, mut arguments) = key_call(sequence)?;
        apply_scope(&mut arguments, scope);
        // Keys that edit text can be verified by reading the controls back. Shortcuts cannot,
        // so they keep the driver's own answer.
        let before = if key_edits_text(sequence) {
            self.editable_values(scope)
                .filter(|values| values.iter().any(|(_, value, _)| !value.is_empty() || !is_backspace(sequence)))
        } else {
            None
        };
        for _ in 0..repeat {
            if let Err(error) = self.call(tool, arguments.clone()) {
                let mapped = map_background_error(tool, &error);
                if !is_background_unavailable(&error) {
                    return Err(mapped);
                }
                self.foreground_fallback(tool, "key", arguments.clone(), scope, mapped)?;
            }
        }
        if let Some(before) = before.filter(|values| !values.is_empty())
            && let Some(after) = self.editable_values(scope)
            && after.len() == before.len()
            && after.iter().zip(&before).all(|(x, y)| x.1 == y.1)
        {
            // The driver said "pressed", but no control changed: the app dropped the key.
            let original = format!(
                "key `{sequence}`: the key was sent but no control's value changed, so the app dropped the background input."
            );
            // UIA writes work on the hidden desktop and need no focus, so they go first.
            if self.uia_apply_text_key(scope, sequence, repeat) {
                return Ok(json!({"route": "uia_set_value"}));
            }
            for _ in 0..repeat {
                self.foreground_fallback(tool, "key", arguments.clone(), scope, original.clone())?;
            }
            return Ok(Value::Null);
        }
        if !key_edits_text(sequence) {
            // Shortcuts and navigation keys change no readable value, so delivery is unproven.
            return Ok(json!({"unverified": true}));
        }
        Ok(Value::Null)
    }

    /// Refuses input aimed at an elevated app when this plugin is not elevated (UIPI would drop
    /// it silently, and a foreground retry cannot cross the integrity boundary either).
    fn reject_elevated_target(&self, scope: InputScope) -> Result<(), String> {
        let InputScope::Window { pid, window_id } = scope else {
            return Ok(());
        };
        if crate::elevation::self_is_elevated() {
            return Ok(());
        }
        let pid32 = u32::try_from(pid).unwrap_or(0);
        if pid32 != 0 && crate::elevation::process_is_elevated(pid32) == Some(true) {
            let app = self
                .visible_windows()
                .ok()
                .and_then(|windows| windows.into_iter().find(|w| w.pid == pid && w.window_id == window_id))
                .map(|w| w.app_name)
                .unwrap_or_else(|| format!("pid {pid}"));
            return Err(crate::elevation::elevated_target_message(&app));
        }
        Ok(())
    }

    /// Hidden-desktop rescue for a dropped text key: apply the key's text effect through UIA
    /// `set_value` on the focused editable control. A printable key appends itself and backspace
    /// removes the last character. Returns whether the control now shows the expected value.
    fn uia_apply_text_key(&self, scope: InputScope, sequence: &str, repeat: u64) -> bool {
        let InputScope::Window { pid, window_id } = scope else {
            return false;
        };
        let Some(values) = self.editable_values(scope) else {
            return false;
        };
        let Some((token, current, _)) = values.iter().find(|e| e.2).or_else(|| values.first()).cloned() else {
            return false;
        };
        let mut text: Vec<char> = current.trim_end_matches(['\r', '\n']).chars().collect();
        for _ in 0..repeat {
            if is_backspace(sequence) {
                text.pop();
            } else if let Some(ch) = sequence.trim().chars().next() {
                text.push(ch);
            }
        }
        let expected: String = text.into_iter().collect();
        let arguments = json!({ "pid": pid, "window_id": window_id, "element_token": token, "value": expected });
        if self.call("set_value", arguments).is_err() {
            return false;
        }
        self.editable_values(scope).is_some_and(|after| {
            after.iter().any(|(_, value, _)| value.trim_end_matches(['\r', '\n']) == expected)
        })
    }

    /// Last resort for an app that drops background input: with the user's explicit, per-app,
    /// per-session approval, send this one call with `delivery_mode: "foreground"`. Fails closed
    /// (returns `original`) without a handler, on a denial, on the hidden desktop (the app is not
    /// on the screen, so focus cannot help) and for desktop scope.
    fn foreground_fallback(
        &self,
        tool: &str,
        action: &str,
        mut arguments: Value,
        scope: InputScope,
        original: String,
    ) -> Result<CuaToolResult, String> {
        let InputScope::Window { pid, window_id } = scope else {
            return Err(original);
        };
        if self.hidden_desktop {
            return Err(original);
        }
        let app = self
            .visible_windows()
            .ok()
            .and_then(|windows| windows.into_iter().find(|w| w.pid == pid && w.window_id == window_id))
            .map(|w| w.app_name)
            .unwrap_or_else(|| format!("pid {pid}"));
        let approved = lock(&self.focus_approved).contains(&pid);
        if !approved {
            if !crate::server_requests::ask_focus(&app, action) {
                return Err(format!(
                    "{original} Foreground focus was not granted by the user (or the client cannot ask)."
                ));
            }
            lock(&self.focus_approved).insert(pid);
        }
        arguments["delivery_mode"] = json!("foreground");
        self.call(tool, arguments)
    }

    fn scroll(&self, payload: &Value) -> Result<Value, String> {
        let (x, y) = point_of(payload, "x", "y")?;
        let point = (x, y);
        let target = self.pointer_target("scroll", payload, point)?;
        let (x, y) = target.local;
        let delta_x = payload.get("deltaX").and_then(Value::as_i64).unwrap_or(0);
        let delta_y = payload.get("deltaY").and_then(Value::as_i64).unwrap_or(0);
        if let Some(channel) = self.cdp_for_scope(target.scope) {
            // The bridge sends deltaY > 0 for "up" and deltaX > 0 for "right"; a wheel event
            // uses the opposite sign for the vertical axis. One tick is one wheel notch.
            const WHEEL_NOTCH: f64 = 100.0;
            let (px, py) = self.cdp_point(&channel, target.window.as_ref(), target.local)?;
            channel.scroll(px, py, delta_x as f64 * WHEEL_NOTCH, -(delta_y as f64) * WHEEL_NOTCH)?;
            *lock(&self.last_acted_point) = Some(point);
            return Ok(Value::Null);
        }
        // The bridge sends deltaY > 0 for "up" (it negates scroll_delta's dy), and
        // deltaX > 0 for "right". Invert that back into cua-driver direction + amount.
        let mut moves: Vec<(&str, u64)> = Vec::new();
        if delta_y != 0 {
            moves.push((
                if delta_y > 0 { "up" } else { "down" },
                delta_y.unsigned_abs(),
            ));
        }
        if delta_x != 0 {
            moves.push((
                if delta_x > 0 { "right" } else { "left" },
                delta_x.unsigned_abs(),
            ));
        }
        for (direction, amount) in moves {
            let mut remaining = amount;
            while remaining > 0 {
                let chunk = remaining.min(MAX_SCROLL_TICKS_PER_CALL);
                let mut arguments = json!({
                    "x": x,
                    "y": y,
                    "direction": direction,
                    "amount": chunk
                });
                apply_scope(&mut arguments, target.scope);
                match self.pointer_call("scroll", arguments, &target) {
                    Ok(_) => {}
                    // The wheel needs the real foreground (SendInput reaches the user's actual
                    // desktop, which isolation must never do). Fall back to background keys sent to
                    // the same window, which the driver does deliver.
                    Err(error)
                        if self.pixel_baseline_needed()
                            && matches!(target.scope, InputScope::Window { .. })
                            && is_background_unavailable(&error) =>
                    {
                        // A real scroll first (UIA ScrollPattern, no caret movement); arrow keys
                        // only when nothing in the window exposes scrolling.
                        let scrolled = self
                            .scroll_with_uia(direction, remaining, target.scope, target.window.as_ref(), (x, y))
                            .unwrap_or_else(|error| {
                                eprintln!("[computer-use] UIA scroll unavailable, using keys: {error}");
                                false
                            });
                        if !scrolled {
                            eprintln!("[computer-use] scroll: no scrollable element, using arrow keys");
                            self.scroll_with_keys(direction, remaining, target.scope)?;
                        } else {
                            eprintln!("[computer-use] scroll: UI Automation ScrollPattern");
                        }
                        remaining = 0;
                        continue;
                    }
                    Err(error) => return Err(error),
                }
                remaining -= chunk;
            }
        }
        *lock(&self.last_acted_point) = Some(point);
        Ok(Value::Null)
    }

    /// Scrolls with UI Automation's ScrollPattern, which the driver delivers in the background.
    /// Picks the scrollable element that contains the point (smallest one wins, so a nested list
    /// beats the page around it), else the window's first scrollable element. Returns `Ok(false)`
    /// when no element in the window can scroll, so the caller can fall back.
    fn scroll_with_uia(
        &self,
        direction: &str,
        ticks: u64,
        scope: InputScope,
        window: Option<&WindowInfo>,
        local: (i64, i64),
    ) -> Result<bool, String> {
        let (Some(window), InputScope::Window { pid, window_id }) = (window, scope) else {
            return Ok(false);
        };
        let tree = self.call(
            "get_window_state",
            json!({
                "pid": pid,
                "window_id": window_id,
                "include_screenshot": false,
                "include_accessibility_tree": true,
                "tree_format": "elements",
                "max_elements": TEXT_MODE_MAX_ELEMENTS
            }),
        )?;
        let elements = tree.structured.get("elements").and_then(Value::as_array).cloned().unwrap_or_default();
        let scale = self.capture_scale(window);
        let point = (local.0 as f64, local.1 as f64);
        let rect = |element: &Value| {
            let frame = element.get("frame")?;
            let num = |key: &str| frame.get(key).and_then(Value::as_f64);
            Some((num("x")?, num("y")?, num("w")?, num("h")?))
        };
        let scrollable: Vec<&Value> = elements
            .iter()
            .filter(|element| {
                element
                    .get("actions")
                    .and_then(Value::as_array)
                    .is_some_and(|actions| actions.iter().any(|action| action.as_str() == Some("scroll")))
                    && element.get("element_token").and_then(Value::as_str).is_some()
            })
            .collect();
        let contains = |element: &Value| {
            rect(element).is_some_and(|(x, y, w, h)| {
                // `frame` is screen-absolute; `local` is window-local pixels.
                let (px, py) = (
                    (window.x as f64) + point.0 / scale.0.max(f64::EPSILON),
                    (window.y as f64) + point.1 / scale.1.max(f64::EPSILON),
                );
                px >= x && px <= x + w && py >= y && py <= y + h
            })
        };
        let area = |element: &Value| rect(element).map_or(f64::MAX, |(_, _, w, h)| w * h);
        let chosen = scrollable
            .iter()
            .copied()
            .filter(|element| contains(element))
            .min_by(|a, b| area(a).total_cmp(&area(b)))
            .or_else(|| scrollable.first().copied());
        let Some(chosen) = chosen else {
            return Ok(false);
        };
        let token = chosen.get("element_token").and_then(Value::as_str).unwrap_or_default();
        let mut remaining = ticks;
        while remaining > 0 {
            let chunk = remaining.min(MAX_SCROLL_TICKS_PER_CALL);
            let mut arguments = json!({
                "element_token": token,
                "direction": direction,
                "amount": chunk,
                "by": "page"
            });
            apply_scope(&mut arguments, scope);
            self.call("scroll", arguments).map_err(|error| map_background_error("scroll", &error))?;
            remaining -= chunk;
        }
        Ok(true)
    }

    /// Scrolls a window with background arrow keys: three presses per wheel tick, capped. The
    /// caret or selection in the app moves as a side effect, which a wheel would not do.
    fn scroll_with_keys(&self, direction: &str, ticks: u64, scope: InputScope) -> Result<(), String> {
        let key = match direction {
            "up" => "up",
            "down" => "down",
            "left" => "left",
            "right" => "right",
            other => return Err(format!("unknown scroll direction `{other}`")),
        };
        let presses = ticks.saturating_mul(3).min(MAX_KEY_REPEAT);
        let mut arguments = json!({ "key": key });
        apply_scope(&mut arguments, scope);
        for _ in 0..presses {
            self.call("press_key", arguments.clone())
                .map_err(|error| map_background_error("press_key", &error))?;
        }
        Ok(())
    }

    fn drag(&self, payload: &Value) -> Result<Value, String> {
        if has_window_fields(payload) {
            // Verify the named window first so an ungranted or protected target is reported as
            // such. Drag has no window-scoped form, so a verified target is still refused.
            self.explicit_target("drag", payload)?;
            return Err("drag does not support window scope".to_string());
        }
        let to_value = payload.get("to").cloned().unwrap_or(Value::Null);
        let to = point_of(&to_value, "x", "y")?;
        let from = match payload.get("from") {
            Some(from) if from.is_object() => point_of(from, "x", "y")?,
            _ if self.virtual_screen => self.isolated_cursor_point()?,
            _ => {
                let result = self.call("get_cursor_position", json!({}))?;
                point_of(&result.structured, "x", "y")?
            }
        };
        if self.desktop_scope_allowed {
            self.call(
                "drag",
                json!({
                    "scope": "desktop",
                    "from_x": from.0,
                    "from_y": from.1,
                    "to_x": to.0,
                    "to_y": to.1
                }),
            )?;
            return Ok(Value::Null);
        }
        // Without desktop scope both endpoints must fall in the same granted window.
        let from_target = self.pointer_target("drag", &json!({}), from)?;
        let to_target = self.pointer_target("drag", &json!({}), to)?;
        if from_target.scope != to_target.scope {
            return Err("drag endpoints must both fall inside the same window".to_string());
        }
        if let Some(channel) = self.cdp_for_scope(from_target.scope) {
            let start = self.cdp_point(&channel, from_target.window.as_ref(), from_target.local)?;
            let end = self.cdp_point(&channel, to_target.window.as_ref(), to_target.local)?;
            channel.drag(start, end)?;
            self.record_click_window(from_target.scope);
            return Ok(Value::Null);
        }
        // The driver resolves pixel coordinates against the window's latest read. A text-mode
        // `screenshot` reads every window with `include_screenshot:false`, which leaves that read
        // without a frame, and drag (unlike click) carries no `capture_id` to restore it. Take a
        // fresh screenshot read right before the drag.
        if self.pixel_baseline_needed()
            && let Some(window) = &from_target.window
        {
            self.forget_window_capture(window);
            self.ensure_window_capture(window)?;
        }
        let mut arguments = json!({
            "from_x": from_target.local.0,
            "from_y": from_target.local.1,
            "to_x": to_target.local.0,
            "to_y": to_target.local.1
        });
        apply_scope(&mut arguments, from_target.scope);
        self.pointer_call("drag", arguments, &from_target)?;
        Ok(Value::Null)
    }

    /// Virtual-screen mode without desktop scope: pointer actions address granted windows only.
    fn isolated_pointer(&self) -> bool {
        self.virtual_screen && !self.desktop_scope_allowed
    }

    /// Isolated `mouse_down`: remember where the agent is. Nothing is sent yet.
    fn isolated_mouse_down(&self) -> Result<Value, String> {
        let point = self.isolated_cursor_point()?;
        self.pointer_target("mouse_down", &json!({}), point)?;
        *lock(&self.pending_mouse_down) = Some(point);
        Ok(Value::Null)
    }

    /// Isolated `mouse_up`: a click if the pointer did not move since the press, else a drag.
    fn isolated_mouse_up(&self) -> Result<Value, String> {
        let Some(from) = lock(&self.pending_mouse_down).take() else {
            return Ok(Value::Null);
        };
        let to = self.isolated_cursor_point()?;
        if from == to {
            self.click(&json!({"x": from.0, "y": from.1}))
        } else {
            self.drag(&json!({
                "from": {"x": from.0, "y": from.1},
                "to": {"x": to.0, "y": to.1}
            }))
        }
    }

    fn move_mouse(&self, payload: &Value) -> Result<Value, String> {
        if self.isolated_pointer() {
            if has_window_fields(payload) {
                return Err("move_mouse does not support window scope".to_string());
            }
            // The private desktop has no physical pointer and the driver cannot hover, so a move
            // only sets where the next press, release or cursor_position starts. The point must
            // still lie in a granted window.
            let point = point_of(payload, "x", "y")?;
            self.pointer_target("move_mouse", &json!({}), point)?;
            *lock(&self.last_acted_point) = Some(point);
            return Ok(Value::Null);
        }
        self.desktop_only("move_mouse", payload)?;
        let (x, y) = point_of(payload, "x", "y")?;
        self.call(
            "move_cursor",
            json!({ "scope": "desktop", "x": x, "y": y }),
        )?;
        Ok(Value::Null)
    }

    fn open_app(&self, payload: &Value) -> Result<Value, String> {
        let app = payload
            .get("bundleId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|app| !app.is_empty())
            .ok_or_else(|| "missing bundleId".to_string())?;
        let url = payload
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|url| !url.is_empty());
        if let Some(launcher) = self.app_launcher.clone() {
            return self.open_app_on_hidden_desktop(&launcher, app, url);
        }
        let arguments = if app.contains('!') {
            json!({ "aumid": app })
        } else if looks_like_path(app) {
            json!({ "path": app })
        } else {
            json!({ "name": app })
        };
        let result = self.call("launch_app", arguments)?;
        if let Some(pid) = result.structured.get("pid").and_then(Value::as_u64) {
            self.record_launched_pid(pid);
        }
        Ok(Value::Null)
    }

    /// Hidden-desktop `open_app`: starts the app with the hidden-desktop launcher.
    ///
    /// Only apps the session granted may start. The grant check runs before any launch.
    /// Returns once a window of the app is visible. A process without a visible
    /// window is an error because it cannot be inspected or controlled.
    fn open_app_on_hidden_desktop(
        &self,
        launcher: &Arc<dyn AppLauncher>,
        app: &str,
        url: Option<&str>,
    ) -> Result<Value, String> {
        // A bare name may match its granted executable stem (`notepad.exe` for `Notepad`). A path
        // must match a grant exactly, so `C:\other\notepad.exe` never passes as `notepad`.
        let bare_name = !app.contains(['\\', '/', ':']);
        let granted = self.target_grants.allows(app)
            || (bare_name && self.target_grants.allows(&app_stem(app)));
        if !granted {
            return Err(format!(
                "\"{app}\" is not granted for this session; call request_access first"
            ));
        }
        if let Some(display_name) = packaged_app_display_name(app, &self.list_apps()?) {
            return Err(packaged_app_refusal(app, &display_name));
        }
        // `list_apps` can miss packaged apps (the WinRT scan may be unavailable), so also refuse on
        // what the executable itself says. Starting a packaged-app stub would only activate the
        // app on the user's real desktop, which this mode must never do.
        if launcher.resolves_to_packaged_app(app) == Some(true) {
            return Err(packaged_app_refusal(app, app));
        }
        let real_before = launcher.real_desktop_window_pids().unwrap_or_default();
        let before_windows = self.fetch_windows()?;
        let before: Vec<(u64, u64)> = before_windows
            .iter()
            .map(|window| (window.pid, window.window_id))
            .collect();
        let before_pids: Vec<u64> = before_windows.iter().map(|window| window.pid).collect();
        // The grant this launch was made for, keyed by stem (`calc.exe` -> `calc`).
        let grant = if self.target_grants.allows(app) { app.to_string() } else { app_stem(app) };
        // A browser gets a fresh profile so the user's default profile and sessions are never
        // attached. A failed profile dir fails the launch; it never falls back to no arguments.
        let args = match browser_family(app) {
            Some(family) => {
                let dir = create_browser_profile_dir()?;
                let dir_text = dir.display().to_string();
                lock(&self.launch_profiles).push(dir);
                let mut args = browser_launch_args(family, &dir_text);
                // The URL goes last, after every flag, so it is always read as the page to open.
                if let Some(url) = url {
                    args.push(url.to_string());
                }
                args
            }
            None if url.is_some() => {
                return Err("url is only supported for browser apps (Chrome, Edge, Firefox, Brave, ...)".to_string());
            }
            None => Vec::new(),
        };
        let cdp_family = matches!(browser_family(app), Some(BrowserFamily::Chromium));
        let launched_pid = if cdp_family {
            match launcher.launch_browser_with_cdp(app, &args) {
                Ok((pid, writer, reader)) => {
                    let channel = crate::cdp::CdpChannel::new(Box::new(writer), Box::new(reader));
                    lock(&self.cdp_channels).insert(u64::from(pid), channel);
                    pid
                }
                // No DevTools channel on this launcher: start the browser plainly, as before.
                Err(error) => {
                    eprintln!("[computer-use] no DevTools channel ({error}); starting the browser without one");
                    launcher.launch(app, &args)?
                }
            }
        } else {
            launcher.launch(app, &args)?
        };
        self.record_launched_pid(u64::from(launched_pid));
        self.record_launched_for_grant(&grant, u64::from(launched_pid));
        match self.wait_for_launched_window(
            launcher,
            app,
            &grant,
            launched_pid,
            &before,
            &before_pids,
        ) {
            Ok(value) => Ok(value),
            Err(mut error) => {
                self.abort_launch(launcher, launched_pid);
                // A stub that activated a packaged app shows its window on the user's desktop. It
                // is not ours to close, so say so instead of leaving the user guessing.
                let real_after = launcher.real_desktop_window_pids().unwrap_or_default();
                if real_after.iter().any(|pid| !real_before.contains(pid)) {
                    error.push_str(" A new window may have opened on your real desktop instead; Computer Use did not touch it and you can close it yourself.");
                }
                Err(error)
            }
        }
    }

    /// Ends a process whose launch did not produce a usable window and forgets its pid, so a
    /// retry does not stack processes. If the launcher cannot terminate it, the pid stays
    /// tracked and session teardown ends it.
    fn abort_launch(&self, launcher: &Arc<dyn AppLauncher>, pid: u32) {
        *lock(&self.window_cache) = None;
        match launcher.terminate(pid) {
            Ok(()) => {
                let pid64 = u64::from(pid);
                let mut state = lock(&self.session);
                state.launched_pids.retain(|known| *known != pid64);
                state.launched_for_grant.retain(|(_, known)| *known != pid64);
            }
            Err(error) => {
                tracing::warn!(pid, %error, "failed hidden-desktop launch not terminated; left for session teardown");
            }
        }
    }

    /// Waits for a window of a process started by `open_app`. Any error here is handled by
    /// the caller, which terminates the launched process.
    fn wait_for_launched_window(
        &self,
        launcher: &Arc<dyn AppLauncher>,
        app: &str,
        grant: &str,
        launched_pid: u32,
        before: &[(u64, u64)],
        before_pids: &[u64],
    ) -> Result<Value, String> {
        // Drop the cache so the wait below sees fresh window lists.
        *lock(&self.window_cache) = None;

        let stem = app_stem(app);
        let deadline = Instant::now() + self.launch_window_wait;
        let mut exited_at: Option<Instant> = None;
        let mut stub_exited = false;
        loop {
            let windows = self.fetch_windows()?;
            let appeared = windows.iter().any(|window| {
                window.is_visible()
                    && (window.pid == u64::from(launched_pid)
                        || window.app_name.eq_ignore_ascii_case(&stem)
                        || !before.contains(&(window.pid, window.window_id)))
            });
            if appeared {
                // A packaged app's window is owned by its host (ApplicationFrameHost, or the
                // app's own exe). Record such a pid for this grant only when no window of that
                // pid existed before the launch, so a host already running for another app is
                // never adopted. Alias matching then accepts only these pids.
                for window in &windows {
                    if window.is_visible()
                        && !before_pids.contains(&window.pid)
                        && is_packaged_alias_window(&grant_stem(&grant), window)
                    {
                        self.record_launched_for_grant(&grant, window.pid);
                    }
                }
                *lock(&self.window_cache) = None;
                return Ok(json!({ "pid": launched_pid, "window": true }));
            }
            // The launched process exited and left no window on the private desktop: it was a
            // stub that handed activation to Windows (packaged apps), so waiting out the
            // deadline cannot help. Allow a short grace period first, because a launcher that
            // forwards to a sibling process can need a moment before its window appears.
            if launcher.is_running(launched_pid) == Some(false) {
                let exited_at = *exited_at.get_or_insert_with(Instant::now);
                if exited_at.elapsed() >= LAUNCH_EXIT_GRACE {
                    stub_exited = true;
                    break;
                }
            }
            if Instant::now() >= deadline {
                break;
            }
            thread::sleep(HIDDEN_LAUNCH_POLL);
        }
        *lock(&self.window_cache) = None;
        // `list_apps` can come back without packaged apps (for example when the WinRT package
        // scan is unavailable in this process), so the pre-launch refusal may not have fired.
        // A grant that has a known packaged-app alias (calc, notepad, mspaint) is then almost
        // certainly a stub that activated the packaged app on the user's desktop.
        let likely_packaged = stub_exited
            || PACKAGED_APP_ALIASES
                .iter()
                .any(|(grant_name, _)| *grant_name == grant_stem(&app_stem(app)));
        let hint = if stub_exited {
            "The process exited without creating a window on the private desktop, so it handed activation to Windows; this is how packaged Windows apps start, and Windows does not place packaged-app activation on the private desktop. "
        } else if likely_packaged {
            "This app is probably a packaged Windows app, and Windows does not place packaged-app activation on the private desktop. "
        } else {
            ""
        };
        Err(format!(
            "\"{app}\" started (pid {launched_pid}) but no window appeared on the private desktop within {:.1} s. {hint}Use a classic Win32 executable that creates its window in the requested desktop, or switch Computer Use isolation to \"window\" (Settings > Computer Use, or `/computer isolation window` in the TUI; computerUse.isolation=window) and restart Poem. Only the user can change this setting; do not try to edit configuration files or call Config for it. [Open Computer Use settings](poemai://settings/computerUse)",
            self.launch_window_wait.as_secs_f64()
        ))
    }

    fn list_apps(&self) -> Result<Vec<Value>, String> {
        let result = self.call("list_apps", json!({}))?;
        Ok(result
            .structured
            .get("apps")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    fn frontmost_app(&self) -> Result<Value, String> {
        let apps = self.list_apps()?;
        if let Some(active) = apps.iter().find(|app| flag(app, "active")) {
            return Ok(app_identity(active));
        }
        let result = self.call("list_windows", json!({ "on_screen_only": true }))?;
        let top = result
            .structured
            .get("windows")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|window| {
                let z = window.get("z_index").and_then(Value::as_i64)?;
                Some((z, window))
            })
            .max_by_key(|(z, _)| *z);
        Ok(match top {
            Some((_, window)) => {
                let name = window
                    .get("app_name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                json!({ "bundleId": name, "displayName": name })
            }
            None => Value::Null,
        })
    }

    fn list_running_apps(&self) -> Result<Value, String> {
        Ok(Value::Array(
            self.list_apps()?
                .iter()
                .filter(|app| flag(app, "running"))
                .map(app_identity)
                .collect(),
        ))
    }

    fn list_installed_apps(&self) -> Result<Value, String> {
        Ok(Value::Array(
            self.list_apps()?
                .iter()
                .map(|app| {
                    let name = app.get("name").and_then(Value::as_str).unwrap_or_default();
                    let identity = app_identity(app);
                    json!({
                        "displayName": name,
                        "bundleId": identity["bundleId"],
                        "path": app.get("launch_path").cloned().unwrap_or(Value::Null)
                    })
                })
                .collect(),
        ))
    }

    fn check_permissions_value(&self) -> Result<Value, String> {
        let result = self.call("check_permissions", json!({}))?;
        let accessibility = result
            .structured
            .get("uia")
            .and_then(Value::as_bool)
            .map_or(Value::Null, Value::Bool);
        Ok(json!({
            "accessibility": accessibility,
            "screenRecording": true
        }))
    }

    fn read_clipboard(&self) -> Result<Value, String> {
        let result = self.call("clipboard_read", json!({ "include_text": true }))?;
        let text = result
            .structured
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| "clipboard does not contain plain text".to_string())?;
        Ok(Value::String(text.to_string()))
    }

    fn write_clipboard(&self, payload: &Value) -> Result<Value, String> {
        let text = payload
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing text".to_string())?;
        self.call("clipboard_write", json!({ "text": text }))?;
        Ok(Value::Null)
    }

    fn primary_display(&self) -> Result<Value, String> {
        let result = self.call("get_screen_size", json!({}))?;
        let width = number_field(&result.structured, "width")?;
        let height = number_field(&result.structured, "height")?;
        let scale = result
            .structured
            .get("scale_factor")
            .and_then(Value::as_f64)
            .filter(|scale| *scale > 0.0)
            .unwrap_or(1.0);
        // The bridge expects logical size plus scale factor (physical = logical * scale).
        Ok(json!({
            "displayId": PRIMARY_DISPLAY_ID,
            "label": "primary",
            "isPrimary": true,
            "width": width / scale,
            "height": height / scale,
            "scaleFactor": scale,
            "originX": 0,
            "originY": 0
        }))
    }

    /// Display the bridge should use: the virtual canvas in virtual-screen mode, else the primary.
    fn display_for_mode(&self) -> Result<Value, String> {
        if self.virtual_screen {
            self.virtual_display()
        } else {
            self.primary_display()
        }
    }

    fn get_display_size(&self) -> Result<Value, String> {
        self.display_for_mode()
    }

    fn cursor_position(&self) -> Result<Value, String> {
        if self.virtual_screen {
            return self.isolated_cursor_position();
        }
        let result = self.call("get_cursor_position", json!({}))?;
        let (x, y) = point_of(&result.structured, "x", "y")?;
        Ok(json!({ "x": x, "y": y }))
    }

    /// Virtual-screen (isolated) mode: the private desktop has no physical mouse, and the
    /// driver's `get_cursor_position` describes that hidden desktop, which means nothing to the
    /// model. Report where the agent last acted instead. The runtime converts it to image pixels.
    fn isolated_cursor_position(&self) -> Result<Value, String> {
        // Logical points on the virtual canvas. The runtime converts them to composite image
        // pixels with the last screenshot, and keeps the note (see perform_cursor_position_action).
        let (x, y) = self.isolated_cursor_point()?;
        Ok(json!({
            "x": x,
            "y": y,
            "coordinateSpace": "logical_points",
            "note": ISOLATED_CURSOR_NOTE
        }))
    }

    /// Last acted point in virtual-screen logical points, else the center of the last composite.
    fn isolated_cursor_point(&self) -> Result<(i64, i64), String> {
        if let Some(point) = *lock(&self.last_acted_point) {
            return Ok(point);
        }
        match *lock(&self.last_composite) {
            Some(geometry) => Ok((
                geometry.origin.0 + geometry.display.0 / 2,
                geometry.origin.1 + geometry.display.1 / 2,
            )),
            None => Err(
                "no screenshot yet, so there is no position to report; take a screenshot first"
                    .to_string(),
            ),
        }
    }

    fn find_window_displays(&self, payload: &Value) -> Result<Value, String> {
        let bundle_ids: Vec<String> = payload
            .get("bundleIds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        let result = self.call("list_windows", json!({ "on_screen_only": true }))?;
        let windows = result
            .structured
            .get("windows")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut locations = Vec::new();
        for bundle_id in bundle_ids {
            let matched = windows.iter().find_map(|window| {
                let app_name = window.get("app_name").and_then(Value::as_str)?;
                app_name
                    .eq_ignore_ascii_case(&bundle_id)
                    .then(|| app_name.to_string())
            });
            if let Some(display_name) = matched {
                locations.push(json!({
                    "bundleId": bundle_id,
                    "displayName": display_name,
                    "displayIds": [PRIMARY_DISPLAY_ID]
                }));
            }
        }
        Ok(Value::Array(locations))
    }

    fn resolve_prepare_capture(&self, payload: &Value) -> Result<Value, String> {
        // cua-driver does not hide apps, so nothing is hidden and the primary display
        // is always the resolved capture target.
        let mut output = self.screenshot(payload)?;
        if let Some(fields) = output.as_object_mut() {
            fields.insert("hidden".to_string(), json!([]));
            fields.insert("resolvedDisplayId".to_string(), json!(PRIMARY_DISPLAY_ID));
        }
        Ok(output)
    }
}

/// One rendered virtual-screen image and where it sits in virtual-screen px.
struct Composite {
    image: RgbImage,
    geometry: CompositeGeometry,
}

impl CompositeGeometry {
    /// Maps a point in image px to virtual-screen px (the bridge's `x * displayW / width + originX`).
    fn to_virtual(&self, (x, y): (f64, f64)) -> (f64, f64) {
        (
            self.origin.0 as f64 + x * self.display.0 as f64 / self.image.0 as f64,
            self.origin.1 as f64 + y * self.display.1 as f64 / self.image.1 as f64,
        )
    }

    /// Maps a point in virtual-screen px to image px (inverse of [`CompositeGeometry::to_virtual`]).
    fn to_image(&self, (x, y): (f64, f64)) -> (f64, f64) {
        (
            (x - self.origin.0 as f64) * self.image.0 as f64 / self.display.0 as f64,
            (y - self.origin.1 as f64) * self.image.1 as f64 / self.display.1 as f64,
        )
    }
}

/// Canvas origin and size covering `windows`; the default empty canvas when there are none.
fn union_canvas(windows: &[WindowInfo]) -> ((i64, i64), (i64, i64)) {
    if windows.is_empty() {
        return ((0, 0), VIRTUAL_EMPTY_SIZE);
    }
    let min_x = windows.iter().map(|window| window.x).min().unwrap_or(0);
    let min_y = windows.iter().map(|window| window.y).min().unwrap_or(0);
    let max_x = windows.iter().map(|window| window.x + window.width).max().unwrap_or(min_x);
    let max_y = windows.iter().map(|window| window.y + window.height).max().unwrap_or(min_y);
    ((min_x, min_y), (max_x - min_x, max_y - min_y))
}

/// Uniform scale for the composite: at most 1, capped so the longest side is
/// [`VIRTUAL_CANVAS_MAX_SIDE`], and fitted into the payload target size (keeping aspect).
fn composite_scale(display: (i64, i64), target: (Option<f64>, Option<f64>)) -> f64 {
    let width = display.0.max(1) as f64;
    let height = display.1.max(1) as f64;
    let mut scale: f64 = 1.0;
    let longest = width.max(height);
    if longest > VIRTUAL_CANVAS_MAX_SIDE {
        scale = VIRTUAL_CANVAS_MAX_SIDE / longest;
    }
    if let Some(target_width) = target.0 {
        scale = scale.min(target_width / width);
    }
    if let Some(target_height) = target.1 {
        scale = scale.min(target_height / height);
    }
    scale
}

/// Positive `targetWidth` / `targetHeight` from a helper payload.
fn target_dims_from_payload(payload: &Value) -> (Option<f64>, Option<f64>) {
    let get = |key: &str| {
        payload
            .get(key)
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite() && *value > 0.0)
    };
    (get("targetWidth"), get("targetHeight"))
}

/// JPEG quality from `jpegQuality`. Values up to 1.0 are fractions (the bridge sends 0..1),
/// larger values are a 1..100 scale. Missing values use [`VIRTUAL_DEFAULT_JPEG_QUALITY`].
fn jpeg_quality_from_payload(payload: &Value) -> u8 {
    payload
        .get("jpegQuality")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0)
        .map_or(VIRTUAL_DEFAULT_JPEG_QUALITY, |value| {
            if value <= 1.0 { value * 100.0 } else { value }
        })
        .round()
        .clamp(1.0, 100.0) as u8
}

/// Scales a length in virtual px to image px (at least 1).
fn scaled_px(value: i64, scale: f64) -> u32 {
    (value as f64 * scale).round().max(1.0) as u32
}

/// Most UI elements requested per window in text mode.
const TEXT_MODE_MAX_ELEMENTS: u32 = 200;
/// Most element lines kept per window, to bound the size of the result.
const TEXT_MODE_MAX_LINES: usize = 120;

/// Single-line, length-limited label for the text view. Control characters become spaces.
fn clean_label(text: &str, max_chars: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max_chars {
        let cut: String = flat.chars().take(max_chars).collect();
        format!("{cut}...")
    } else {
        flat
    }
}

/// Lines for one window: its UIA elements that have a frame and a name, value or action, with the
/// centre of each element converted to screenshot pixels. Elements centred outside the image
/// (scrolled or clipped away) are skipped.
fn describe_elements(window: &WindowInfo, elements: &[Value], geometry: &CompositeGeometry) -> String {
    let mut out = format!(
        "\nWindow \"{}\" ({}) pid={} window_id={}\n",
        clean_label(&window.title, 60),
        clean_label(&window.app_name, 40),
        window.pid,
        window.window_id
    );
    let mut lines = 0usize;
    let mut skipped = 0usize;
    for element in elements {
        let Some(frame) = element.get("frame") else { continue };
        let num = |key: &str| frame.get(key).and_then(Value::as_f64);
        let (Some(x), Some(y), Some(w), Some(h)) = (num("x"), num("y"), num("w"), num("h")) else {
            continue;
        };
        if w <= 0.0 || h <= 0.0 {
            continue;
        }
        let text_field = |key: &str| {
            element
                .get(key)
                .and_then(Value::as_str)
                .map(|value| clean_label(value, 80))
                .filter(|value| !value.is_empty())
        };
        let label = text_field("label");
        let value = text_field("value");
        let actionable = element
            .get("actions")
            .and_then(Value::as_array)
            .is_some_and(|actions| !actions.is_empty());
        if label.is_none() && value.is_none() && !actionable {
            continue;
        }
        let (cx, cy) = geometry.to_image((x + w / 2.0, y + h / 2.0));
        let inside = cx >= 0.0 && cy >= 0.0 && cx <= geometry.image.0 as f64 && cy <= geometry.image.1 as f64;
        if !inside || lines >= TEXT_MODE_MAX_LINES {
            skipped += 1;
            continue;
        }
        let role = element.get("role").and_then(Value::as_str).unwrap_or("element");
        let index = element.get("element_index").and_then(Value::as_u64).unwrap_or(0);
        let mut line = format!("  [{index}] {role}");
        if let Some(label) = &label {
            line.push_str(&format!(" \"{label}\""));
        }
        if let Some(value) = &value
            && Some(value) != label.as_ref()
        {
            line.push_str(&format!(" value=\"{value}\""));
        }
        if element.get("enabled").and_then(Value::as_bool) == Some(false) {
            line.push_str(" (disabled)");
        }
        line.push_str(&format!(" at ({}, {})\n", cx.round() as i64, cy.round() as i64));
        out.push_str(&line);
        lines += 1;
    }
    if lines == 0 {
        out.push_str("  (no readable elements; this window may draw its own UI)\n");
    }
    if skipped > 0 {
        out.push_str(&format!("  ({skipped} more elements omitted: off-screen or over the limit)\n"));
    }
    out
}

/// Bridge-compatible screenshot JSON for one composite.
fn composite_output(composite: &Composite, quality: u8) -> Result<Value, String> {
    let mut buffer = Vec::new();
    JpegEncoder::new_with_quality(&mut buffer, quality)
        .encode_image(&composite.image)
        .map_err(|error| format!("jpeg encode failed: {error}"))?;
    let geometry = composite.geometry;
    Ok(json!({
        "base64": BASE64_STANDARD.encode(&buffer),
        "mimeType": "image/jpeg",
        "width": geometry.image.0,
        "height": geometry.image.1,
        "displayWidth": geometry.display.0,
        "displayHeight": geometry.display.1,
        "originX": geometry.origin.0,
        "originY": geometry.origin.1,
        "displayId": PRIMARY_DISPLAY_ID
    }))
}

impl CuaDriverBackend {
    /// Windows that appear in the composite, in list order: visible and not protected.
    fn composite_windows(&self) -> Result<Vec<WindowInfo>, String> {
        let markers = host_window_markers();
        Ok(self
            .visible_windows()?
            .into_iter()
            .filter(|window| {
                window.is_visible() && protected_window_reason(window, &markers).is_none()
            })
            .collect())
    }

    /// Virtual display reported to the bridge: the composite canvas at scale 1.
    fn virtual_display(&self) -> Result<Value, String> {
        let windows = self.composite_windows()?;
        let ((origin_x, origin_y), (width, height)) = union_canvas(&windows);
        Ok(json!({
            "displayId": PRIMARY_DISPLAY_ID,
            "label": "virtual",
            "isPrimary": true,
            "width": width,
            "height": height,
            "scaleFactor": 1.0,
            "originX": origin_x,
            "originY": origin_y
        }))
    }

    /// Captures one window with `get_window_state` under the current session label and caches
    /// it as the pixel baseline for pointer actions. Returns the image and the cached capture.
    fn capture_window(&self, window: &WindowInfo) -> Result<(RgbImage, WindowCapture), String> {
        // `call` attaches `session` (get_window_state is in SESSION_TOOLS), so the capture and
        // the later click carry the same label.
        let result = self.call(
            "get_window_state",
            json!({
                "pid": window.pid,
                "window_id": window.window_id,
                "include_screenshot": true,
                "include_accessibility_tree": false
            }),
        )?;
        let base64 = result
            .content
            .iter()
            .find(|item| item.get("type").and_then(Value::as_str) == Some("image"))
            .and_then(|item| item.get("data").and_then(Value::as_str))
            .ok_or_else(|| "get_window_state returned no image content".to_string())?;
        let bytes = BASE64_STANDARD
            .decode(base64)
            .map_err(|error| format!("invalid window screenshot data: {error}"))?;
        let image = image::load_from_memory(&bytes)
            .map_err(|error| format!("window screenshot is not a decodable image: {error}"))?
            .to_rgb8();
        let (pixels_width, pixels_height) = image.dimensions();
        let scale = (
            pixels_width as f64 / window.width as f64,
            pixels_height as f64 / window.height as f64,
        );
        let capture = WindowCapture {
            taken: Instant::now(),
            session: self.session_label(),
            capture_id: result
                .structured
                .get("capture_id")
                .and_then(Value::as_str)
                .map(str::to_string),
            scale,
        };
        lock(&self.window_captures).insert((window.pid, window.window_id), capture.clone());
        Ok((image, capture))
    }

    /// Renders one composite of the visible, unprotected windows. Granted windows show their
    /// capture; other windows are flat #303030. Painting is in ascending z-order, with null
    /// z-order first. Records each captured window's capture scale for clicks.
    fn virtual_composite(&self, target: (Option<f64>, Option<f64>)) -> Result<Composite, String> {
        let windows = self.composite_windows()?;
        let ((origin_x, origin_y), display) = union_canvas(&windows);
        let scale = composite_scale(display, target);
        let image_size = (scaled_px(display.0, scale), scaled_px(display.1, scale));
        let mut canvas = RgbImage::from_pixel(image_size.0, image_size.1, Rgb(VIRTUAL_BACKGROUND));

        let mut captured_windows = Vec::with_capacity(windows.len());
        let mut scales = HashMap::new();
        let mut failures = Vec::new();
        for window in windows {
            let capture = if self.window_granted(&window) {
                match self.capture_window(&window) {
                    Ok((image, capture)) => {
                        scales.insert((window.pid, window.window_id), capture.scale);
                        Some(image)
                    }
                    Err(error) => {
                        failures.push(format!("\"{}\": {error}", window.app_name));
                        None
                    }
                }
            } else {
                None
            };
            captured_windows.push((window, capture));
        }
        // Stable sort: null z-order sorts before every number and keeps list order.
        captured_windows.sort_by_key(|(window, _)| window.z_index);

        for (window, capture) in &captured_windows {
            let dest_x = ((window.x - origin_x) as f64 * scale).round() as i64;
            let dest_y = ((window.y - origin_y) as f64 * scale).round() as i64;
            let dest_width = scaled_px(window.width, scale);
            let dest_height = scaled_px(window.height, scale);
            match capture {
                Some(image) if image.dimensions() == (dest_width, dest_height) => {
                    imageops::overlay(&mut canvas, image, dest_x, dest_y);
                }
                Some(image) => {
                    let resized = imageops::resize(image, dest_width, dest_height, FilterType::Triangle);
                    imageops::overlay(&mut canvas, &resized, dest_x, dest_y);
                }
                None => {
                    let flat = RgbImage::from_pixel(dest_width, dest_height, Rgb(VIRTUAL_GRAY_WINDOW));
                    imageops::overlay(&mut canvas, &flat, dest_x, dest_y);
                }
            }
        }

        *lock(&self.capture_scales) = scales;
        if !failures.is_empty() {
            lock(&self.session).warning = Some(format!(
                "virtual screen: {} window(s) shown as flat gray: {}",
                failures.len(),
                failures.join("; ")
            ));
        }
        Ok(Composite {
            image: canvas,
            geometry: CompositeGeometry {
                origin: (origin_x, origin_y),
                display,
                image: image_size,
            },
        })
    }

    /// Virtual-screen `screenshot`: one composite, remembered for the next zoom and clicks.
    fn virtual_screenshot(&self, payload: &Value) -> Result<Value, String> {
        let composite = self.virtual_composite(target_dims_from_payload(payload))?;
        *lock(&self.last_composite) = Some(composite.geometry);
        let mut output = composite_output(&composite, jpeg_quality_from_payload(payload))?;
        // `imageOnly` is set by internal pixel comparisons, which never need the element list.
        let mode = if payload.get("imageOnly").and_then(Value::as_bool) == Some(true) {
            ScreenshotMode::Image
        } else {
            self.screenshot_mode
        };
        if mode.includes_text() {
            let text = self.describe_windows(&composite.geometry);
            if let Some(fields) = output.as_object_mut() {
                fields.insert("text".to_string(), json!(text));
            }
        }
        if !mode.includes_image()
            && let Some(fields) = output.as_object_mut()
        {
            fields.remove("base64");
            fields.remove("mimeType");
        }
        Ok(output)
    }

    /// Text view of the composite: for each granted window (front first) its UIA elements with
    /// the click point in screenshot pixels. A window whose tree cannot be read is listed with
    /// the reason, so the model knows to fall back to the image or another window.
    fn describe_windows(&self, geometry: &CompositeGeometry) -> String {
        let mut windows: Vec<WindowInfo> = match self.composite_windows() {
            Ok(windows) => windows
                .into_iter()
                .filter(|window| self.window_granted(window))
                .collect(),
            Err(error) => return format!("UI element list unavailable: {error}"),
        };
        windows.sort_by_key(|window| std::cmp::Reverse(window.z_index));
        let mut out = format!(
            "Screenshot is {}x{} px. Coordinates below are in this image; pass them to left_click, scroll, etc.\n",
            geometry.image.0, geometry.image.1
        );
        if windows.is_empty() {
            out.push_str("No granted window is visible. Call request_access, or open the app first.\n");
        }
        for window in &windows {
            let tree = self.call(
                "get_window_state",
                json!({
                    "pid": window.pid,
                    "window_id": window.window_id,
                    "include_screenshot": false,
                    "include_accessibility_tree": true,
                    "tree_format": "elements",
                    "max_elements": TEXT_MODE_MAX_ELEMENTS
                }),
            );
            match tree {
                Ok(result) => {
                    let elements = result
                        .structured
                        .get("elements")
                        .and_then(Value::as_array)
                        .map_or(&[][..], Vec::as_slice);
                    out.push_str(&describe_elements(window, elements, geometry));
                }
                Err(error) => {
                    out.push_str(&format!(
                        "\nWindow \"{}\" ({}): UI tree unavailable: {error}\n",
                        clean_label(&window.title, 60),
                        clean_label(&window.app_name, 40)
                    ));
                }
            }
        }
        out
    }

    /// Virtual-screen `zoom`. The region `x,y,width,height` is in image px of the last
    /// composite. It is mapped through virtual-screen px onto a fresh composite, cropped, and
    /// resized to `targetWidth`/`targetHeight`. The crop becomes the new last composite.
    fn virtual_zoom(&self, payload: &Value) -> Result<Value, String> {
        if !self.screenshot_mode.includes_image() {
            return Err(
                "zoom is unavailable in text screenshot mode; use screenshot and read the element list"
                    .to_string(),
            );
        }
        let last = (*lock(&self.last_composite))
            .ok_or_else(|| "zoom requires a prior screenshot".to_string())?;
        let (x, y) = (number_field(payload, "x")?, number_field(payload, "y")?);
        let (width, height) = (number_field(payload, "width")?, number_field(payload, "height")?);
        if width <= 0.0 || height <= 0.0 {
            return Err("zoom region must have a positive size".to_string());
        }
        let top_left = last.to_virtual((x, y));
        let bottom_right = last.to_virtual((x + width, y + height));

        let fresh = self.virtual_composite((None, None))?;
        let fresh_geometry = fresh.geometry;
        let (left, top) = fresh_geometry.to_image(top_left);
        let (right, bottom) = fresh_geometry.to_image(bottom_right);
        let (image_width, image_height) = fresh_geometry.image;
        let clamp_x = |value: f64| value.round().clamp(0.0, image_width as f64) as u32;
        let clamp_y = |value: f64| value.round().clamp(0.0, image_height as f64) as u32;
        let (x0, y0, x1, y1) = (clamp_x(left), clamp_y(top), clamp_x(right), clamp_y(bottom));
        if x1 <= x0 || y1 <= y0 {
            return Err("zoom region is outside the virtual screen".to_string());
        }
        let crop = imageops::crop_imm(&fresh.image, x0, y0, x1 - x0, y1 - y0).to_image();
        let (crop_width, crop_height) = crop.dimensions();
        let (target_width, target_height) = target_dims_from_payload(payload);
        let out_size = match (target_width, target_height) {
            (Some(tw), Some(th)) => (tw.round().max(1.0) as u32, th.round().max(1.0) as u32),
            (Some(tw), None) => (
                tw.round().max(1.0) as u32,
                (crop_height as f64 * tw / crop_width as f64).round().max(1.0) as u32,
            ),
            (None, Some(th)) => (
                (crop_width as f64 * th / crop_height as f64).round().max(1.0) as u32,
                th.round().max(1.0) as u32,
            ),
            (None, None) => (crop_width, crop_height),
        };
        let image = if out_size == (crop_width, crop_height) {
            crop
        } else {
            imageops::resize(&crop, out_size.0, out_size.1, FilterType::Triangle)
        };
        let geometry = CompositeGeometry {
            origin: (top_left.0.round() as i64, top_left.1.round() as i64),
            display: (
                (bottom_right.0 - top_left.0).round().max(1.0) as i64,
                (bottom_right.1 - top_left.1).round().max(1.0) as i64,
            ),
            image: out_size,
        };
        *lock(&self.last_composite) = Some(geometry);
        composite_output(&Composite { image, geometry }, jpeg_quality_from_payload(payload))
    }
}

/// Whether a driver error says the screenshot / capture belongs to another session.
fn is_session_mismatch(error: &str) -> bool {
    error.contains(SESSION_MISMATCH_TEXT)
}

/// Whether a key sequence is a bare backspace.
fn is_backspace(sequence: &str) -> bool {
    sequence.trim().eq_ignore_ascii_case("backspace")
}

/// Whether a key sequence changes the text of a focused edit control: one printable character
/// or a backspace. Shortcuts (`ctrl+a`) and navigation keys return false because a read-back
/// cannot tell whether they worked.
fn key_edits_text(sequence: &str) -> bool {
    let key = sequence.trim();
    is_backspace(key) || (key.chars().count() == 1 && !key.chars().all(char::is_whitespace))
}

/// Whether a driver error reports that background delivery is unavailable for this target.
/// Such errors ask for a `delivery_mode: "foreground"` retry, which is never sent automatically.
fn is_background_unavailable(error: &str) -> bool {
    error.contains("background_unavailable") || error.contains("Background delivery is not available")
}

/// Clear model-facing text for a background_unavailable driver error. `hint` names the
/// alternative the model should use. The driver message is kept after it. Never suggests an
/// automatic foreground retry.
fn background_unavailable_message(action: &str, hint: &str, error: &str) -> String {
    format!(
        "{action} is not supported in the isolated background mode for this app (the app only \
         accepts {action} in the foreground, which would take focus from your screen). {hint} \
         Driver: {error}"
    )
}

/// Maps a driver error for `tool`: background_unavailable becomes the clear message with a
/// tool-specific hint, everything else is returned unchanged.
fn map_background_error(tool: &str, error: &str) -> String {
    if error.contains("click modifiers require delivery_mode") {
        return "modifier-key clicks (shift/ctrl/alt + click) are not available in isolated mode:                 Windows only delivers them as real foreground input, which would take over your                 screen. Use the plain click, or the keyboard, instead."
            .to_string();
    }
    if !is_background_unavailable(error) {
        return error.to_string();
    }
    let hint = match tool {
        "scroll" => "Use keyboard keys (Page Down / arrows) or scroll bars via click instead.",
        "click" | "drag" => "Use keyboard keys or a different control for this action instead.",
        "press_key" | "type_text" | "hotkey" => {
            "Use a different key path, or click a control instead of typing into this app."
        }
        _ => "Use another action for this app.",
    };
    background_unavailable_message(tool, hint, error)
}

/// Locks a mutex, recovering from poisoning (the protected state is always consistent).
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn number_field(value: &Value, key: &str) -> Result<f64, String> {
    value
        .get(key)
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite())
        .ok_or_else(|| format!("missing numeric field `{key}`"))
}

fn point_of(value: &Value, x_key: &str, y_key: &str) -> Result<(i64, i64), String> {
    let x = number_field(value, x_key)?.round() as i64;
    let y = number_field(value, y_key)?.round() as i64;
    Ok((x, y))
}

fn flag(app: &Value, key: &str) -> bool {
    app.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn app_identity(app: &Value) -> Value {
    let name = app
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // bundle_id is null on Windows; the app name is the stable identifier.
    let bundle_id = app
        .get("bundle_id")
        .and_then(Value::as_str)
        .filter(|bundle_id| !bundle_id.is_empty())
        .unwrap_or(name);
    json!({ "bundleId": bundle_id, "displayName": name })
}

fn looks_like_path(value: &str) -> bool {
    value.contains('\\') || value.contains('/') || value.to_ascii_lowercase().ends_with(".exe")
}

fn is_modifier(name: &str) -> bool {
    MODIFIER_NAMES.contains(&name)
}

/// Maps bridge key names to the cua-driver key/modifier vocabulary.
///
/// `cmd`/`command` map to `ctrl` on Windows: the bridge's clipboard paste sends `cmd+v`,
/// which must be Ctrl+V here (Win+V opens clipboard history instead).
fn map_key_name(name: &str) -> Result<String, String> {
    let lower = name.trim().to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "ctrl" | "control" => "ctrl",
        "shift" => "shift",
        "alt" | "option" | "opt" => "alt",
        "cmd" | "command" => "ctrl",
        "win" | "windows" | "super" | "meta" => "win",
        "return" | "enter" => "return",
        "tab" => "tab",
        "escape" | "esc" => "escape",
        "space" | "spacebar" => "space",
        "up" | "arrowup" => "up",
        "down" | "arrowdown" => "down",
        "left" | "arrowleft" => "left",
        "right" | "arrowright" => "right",
        "home" => "home",
        "end" => "end",
        "pageup" | "pgup" | "page_up" => "pageup",
        "pagedown" | "pgdn" | "pgdown" | "page_down" => "pagedown",
        "delete" | "del" => "delete",
        // Absent from the documented vocabulary, but verified live on a hidden-desktop Notepad:
        // the driver delivers it as VK_BACK and the last character is removed.
        "backspace" | "bksp" | "back_space" => "backspace",
        other => return Ok(other.to_string()),
    };
    Ok(mapped.to_string())
}

/// Builds the cua-driver tool call for a bridge key sequence such as `ctrl+shift+t`.
fn key_call(sequence: &str) -> Result<(&'static str, Value), String> {
    let parts: Vec<&str> = sequence
        .split('+')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    if parts.is_empty() {
        return Err("empty key sequence".to_string());
    }
    let mapped = parts
        .iter()
        .map(|part| map_key_name(part))
        .collect::<Result<Vec<String>, String>>()?;
    if mapped.len() == 1 {
        return Ok((
            "press_key",
            json!({ "key": mapped[0] }),
        ));
    }
    let Some((last, modifiers)) = mapped.split_last() else {
        return Err("empty key sequence".to_string());
    };
    if let Some(bad) = modifiers.iter().find(|name| !is_modifier(name)) {
        return Err(format!(
            "`{bad}` is not a modifier in key sequence `{sequence}`"
        ));
    }
    if is_modifier(last) {
        return Err(format!(
            "key sequence `{sequence}` must end with a non-modifier key"
        ));
    }
    Ok(("hotkey", json!({ "keys": mapped })))
}

/// Adds the cua-driver scope fields for one input call.
///
/// Desktop: `scope: "desktop"`, screen coordinates. Window: `scope: "window"`, `pid`,
/// `window_id`, and `delivery_mode: "background"` so the target window is not foregrounded.
fn apply_scope(arguments: &mut Value, scope: InputScope) {
    match scope {
        InputScope::Desktop => {
            arguments["scope"] = json!("desktop");
        }
        InputScope::Window { pid, window_id } => {
            arguments["scope"] = json!("window");
            arguments["pid"] = json!(pid);
            arguments["window_id"] = json!(window_id);
            arguments["delivery_mode"] = json!("background");
        }
    }
}

fn modifier_names(value: Option<&Value>) -> Result<Vec<String>, String> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| "modifiers must be an array of strings".to_string())?;
    items
        .iter()
        .map(|item| {
            let name = item
                .as_str()
                .ok_or_else(|| "modifiers must be an array of strings".to_string())?;
            let mapped = map_key_name(name)?;
            if is_modifier(&mapped) {
                Ok(mapped)
            } else {
                Err(format!("`{name}` is not a modifier key"))
            }
        })
        .collect()
}

/// Resolves the cua-driver executable: explicit env override, package-adjacent and per-user
/// installs, then PATH as the final fallback.
/// Only existing files are returned.
pub fn resolve_cua_driver_exe() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    resolve_cua_driver_exe_with(
        std::env::var_os(CUA_DRIVER_EXE_ENV),
        std::env::var_os("PATH"),
        exe_dir.as_deref(),
        local_app_data.as_deref(),
    )
}

/// Ordered cua-driver search list as `(source label, candidate path)`, without checking existence.
/// The resolver below returns the first existing entry, so diagnostics that print this list
/// always describe the same search order the runtime uses.
pub fn cua_driver_exe_candidates(
    env_override: Option<OsString>,
    path_var: Option<OsString>,
    exe_dir: Option<&Path>,
    local_app_data: Option<&Path>,
) -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    if let Some(explicit) = env_override.filter(|value| !value.is_empty()) {
        out.push((CUA_DRIVER_EXE_ENV, PathBuf::from(explicit)));
    }
    // Bundled drivers are versioned with this plugin. Prefer them over PATH so a
    // machine-wide cua-driver cannot silently change the backend contract.
    if let Some(dir) = exe_dir {
        out.push(("exe-dir", dir.join("cua-driver.exe")));
        // The plugin package keeps its bundled driver below `bin/cua-driver/` next to
        // `poem-computer-use.exe`. Keep this ahead of PATH so an installed plugin is
        // deterministic and cannot silently pick an unrelated system driver.
        out.push(("exe-dir/cua-driver-bundle", dir.join("cua-driver").join("cua-driver.exe")));
        out.push((
            "exe-dir/../cua-target",
            dir.join("..").join("cua-target").join("release").join("cua-driver.exe"),
        ));
    }
    if let Some(local) = local_app_data {
        out.push((
            "LOCALAPPDATA",
            local.join("PoemAI").join("cua-driver").join("cua-driver.exe"),
        ));
    }
    if let Some(dir) = exe_dir {
        out.push(("exe-dir/runtime", dir.join("runtime").join("cua-driver.exe")));
        out.push((
            "exe-dir/resources",
            dir.join("resources").join("cua-driver").join("cua-driver.exe"),
        ));
    }
    if let Some(path_var) = path_var {
        for dir in std::env::split_paths(&path_var) {
            for name in EXE_FILE_NAMES {
                out.push(("PATH", dir.join(name)));
            }
        }
    }
    out
}

/// The real cua-driver search list for the current process environment (see `resolve_cua_driver_exe`).
pub fn cua_driver_exe_search_list() -> Vec<(&'static str, PathBuf)> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    cua_driver_exe_candidates(
        std::env::var_os(CUA_DRIVER_EXE_ENV),
        std::env::var_os("PATH"),
        exe_dir.as_deref(),
        local_app_data.as_deref(),
    )
}

fn resolve_cua_driver_exe_with(
    env_override: Option<OsString>,
    path_var: Option<OsString>,
    exe_dir: Option<&Path>,
    local_app_data: Option<&Path>,
) -> Option<PathBuf> {
    cua_driver_exe_candidates(env_override, path_var, exe_dir, local_app_data)
        .into_iter()
        .map(|(_, candidate)| candidate)
        .find(|candidate| candidate.is_file())
}

/// Persistent `cua-driver mcp` child with a JSON-RPC stdio session.
///
/// One child is kept alive across calls. It is spawned and handshaked lazily, restarted
/// once if it died before a request was written, and killed on timeout, cancel, and drop.
/// stderr is discarded.
pub struct StdioCuaTransport {
    exe_path: PathBuf,
    session: Mutex<Option<McpSession>>,
    process: Mutex<Option<Child>>,
    epoch: AtomicU64,
    next_id: AtomicU64,
}

struct McpSession {
    stdin: ChildStdin,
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
            .map_err(|error| SessionError::NotSent(format!("failed to write to cua-driver: {error}")))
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

impl StdioCuaTransport {
    pub fn new(exe_path: PathBuf) -> Self {
        Self {
            exe_path,
            session: Mutex::new(None),
            process: Mutex::new(None),
            epoch: AtomicU64::new(0),
            next_id: AtomicU64::new(0),
        }
    }

    fn next_request_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn kill_process(&self) {
        if let Some(mut child) = lock(&self.process).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn process_has_exited(&self) -> bool {
        match lock(&self.process).as_mut() {
            Some(child) => !matches!(child.try_wait(), Ok(None)),
            None => true,
        }
    }

    fn drop_session(&self, session: &mut Option<McpSession>) {
        *session = None;
        self.kill_process();
    }

    fn spawn(&self) -> Result<McpSession, String> {
        let mut command = Command::new(&self.exe_path);
        command
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().map_err(|error| {
            format!(
                "failed to start cua-driver `{}`: {error}",
                self.exe_path.display()
            )
        })?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cua-driver stdio pipes are unavailable".to_string());
        };
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Ok(message) = serde_json::from_str::<Value>(line.trim())
                    && sender.send(Some(message)).is_err()
                {
                    return;
                }
            }
            let _ = sender.send(None);
        });
        *lock(&self.process) = Some(child);
        Ok(McpSession { stdin, lines })
    }

    fn ensure_session(
        &self,
        session: &mut Option<McpSession>,
        timeout: Duration,
    ) -> Result<(), String> {
        if session.is_some() && !self.process_has_exited() {
            return Ok(());
        }
        self.drop_session(session);
        let mut fresh = self.spawn()?;
        let init_id = self.next_request_id();
        let handshake = fresh
            .request(
                init_id,
                "initialize",
                json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {"name": "poem-mcp", "version": env!("CARGO_PKG_VERSION")}
                }),
                timeout,
            )
            .map_err(SessionError::into_message)
            .and_then(|response| match response.get("error") {
                Some(error) => Err(format!("initialize rejected: {}", rpc_error_text(error))),
                None => Ok(()),
            })
            .and_then(|()| fresh.notify("notifications/initialized").map_err(SessionError::into_message));
        if let Err(message) = handshake {
            self.kill_process();
            return Err(format!("cua-driver handshake failed: {message}"));
        }
        *session = Some(fresh);
        Ok(())
    }

    /// Sends one JSON-RPC request, restarting the child once if it was not reachable.
    fn exchange(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        label: &str,
    ) -> Result<Value, String> {
        let epoch = self.epoch.load(Ordering::SeqCst);
        let mut guard = lock(&self.session);
        for attempt in 0..2 {
            self.ensure_session(&mut guard, timeout)?;
            let id = self.next_request_id();
            let Some(session) = guard.as_mut() else {
                return Err("cua-driver session is unavailable".to_string());
            };
            match session.request(id, method, params.clone(), timeout) {
                Ok(response) => return Ok(response),
                Err(SessionError::NotSent(message)) => {
                    self.drop_session(&mut guard);
                    if self.epoch.load(Ordering::SeqCst) != epoch {
                        return Err(CANCELLED_MESSAGE.to_string());
                    }
                    if attempt == 0 {
                        continue;
                    }
                    return Err(message);
                }
                Err(SessionError::Lost(message)) => {
                    self.drop_session(&mut guard);
                    return Err(if self.epoch.load(Ordering::SeqCst) != epoch {
                        CANCELLED_MESSAGE.to_string()
                    } else {
                        message
                    });
                }
                Err(SessionError::Timeout) => {
                    self.drop_session(&mut guard);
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

impl CuaToolTransport for StdioCuaTransport {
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
        self.kill_process();
    }
}

impl Drop for StdioCuaTransport {
    fn drop(&mut self) {
        self.kill_process();
    }
}

impl Drop for CuaDriverBackend {
    fn drop(&mut self) {
        // The transport is still alive here (fields drop after this body), so end_session
        // reaches the driver before the child is killed.
        self.finish();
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
        return Err(text_of(&content).unwrap_or_else(|| format!("cua-driver {name} reported an error")));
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
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    type Calls = Arc<Mutex<Vec<(String, Value)>>>;
    type Responder = Box<dyn Fn(&str, &Value) -> Result<CuaToolResult, String> + Send + Sync>;

    struct MockTransport {
        calls: Calls,
        cancels: Arc<AtomicUsize>,
        tools: Result<Vec<String>, String>,
        responder: Responder,
    }

    impl CuaToolTransport for MockTransport {
        fn call_tool(
            &self,
            name: &str,
            args: Value,
            _timeout: Duration,
        ) -> Result<CuaToolResult, String> {
            lock(&self.calls).push((name.to_string(), args.clone()));
            (self.responder)(name, &args)
        }

        fn list_tool_names(&self, _timeout: Duration) -> Result<Vec<String>, String> {
            self.tools.clone()
        }

        fn cancel(&self) {
            self.cancels.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct Harness {
        backend: CuaDriverBackend,
        calls: Calls,
        cancels: Arc<AtomicUsize>,
    }

    impl Harness {
        /// Real tool calls with the lifecycle `session` field removed, so argument
        /// assertions check the bridge-to-driver mapping. Use `raw_calls` for `session`.
        fn calls(&self) -> Vec<(String, Value)> {
            self.raw_calls()
                .into_iter()
                .map(|(name, mut args)| {
                    if let Some(fields) = args.as_object_mut() {
                        fields.remove("session");
                    }
                    (name, args)
                })
                .collect()
        }

        /// Real tool calls exactly as sent (lifecycle calls excluded).
        fn raw_calls(&self) -> Vec<(String, Value)> {
            lock(&self.calls)
                .iter()
                .filter(|(name, _)| !is_lifecycle(name))
                .cloned()
                .collect()
        }

        /// Lifecycle calls only (`start_session` / `end_session`), in order.
        fn lifecycle(&self) -> Vec<(String, Value)> {
            lock(&self.calls)
                .iter()
                .filter(|(name, _)| is_lifecycle(name))
                .cloned()
                .collect()
        }

        fn only_call(&self) -> (String, Value) {
            let calls = self.calls();
            assert_eq!(calls.len(), 1, "expected one call, got {calls:?}");
            calls.into_iter().next().expect("one call")
        }
    }

    fn is_lifecycle(name: &str) -> bool {
        matches!(name, "start_session" | "end_session")
    }

    fn required_tools() -> Vec<String> {
        REQUIRED_TOOLS.iter().map(|tool| (*tool).to_string()).collect()
    }

    fn harness_full<F>(tools: Result<Vec<String>, String>, responder: F) -> Harness
    where
        F: Fn(&str, &Value) -> Result<CuaToolResult, String> + Send + Sync + 'static,
    {
        let calls: Calls = Arc::new(Mutex::new(Vec::new()));
        let cancels = Arc::new(AtomicUsize::new(0));
        let transport = MockTransport {
            calls: calls.clone(),
            cancels: cancels.clone(),
            tools,
            responder: Box::new(responder),
        };
        Harness {
            // Desktop scope is on by default in tests so existing input tests exercise
            // the desktop path; disabled-scope tests build their own backend.
            backend: CuaDriverBackend::with_transport(Arc::new(transport))
                .with_desktop_scope(true),
            calls,
            cancels,
        }
    }

    fn harness_with<F>(responder: F) -> Harness
    where
        F: Fn(&str, &Value) -> Result<CuaToolResult, String> + Send + Sync + 'static,
    {
        harness_full(Ok(required_tools()), responder)
    }

    fn harness() -> Harness {
        harness_with(canned)
    }

    fn ok(structured: Value) -> CuaToolResult {
        CuaToolResult {
            structured,
            content: Vec::new(),
        }
    }

    /// Canned cua-driver responses shaped like the verified live tool outputs.
    fn canned(name: &str, _args: &Value) -> Result<CuaToolResult, String> {
        let structured = match name {
            "get_desktop_state" => {
                return Ok(CuaToolResult {
                    structured: json!({
                        "screen_width": 3840,
                        "screen_height": 2160,
                        "scale_factor": 2.0,
                        "screenshot_width": 1920,
                        "screenshot_height": 1080,
                        "screenshot_mime_type": "image/png"
                    }),
                    content: vec![
                        json!({"type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png"}),
                        json!({"type": "text", "text": "captured"}),
                    ],
                });
            }
            "get_screen_size" => json!({"width": 3840, "height": 2160, "scale_factor": 2.0}),
            "get_cursor_position" => json!({"x": 100, "y": 200}),
            "list_apps" => json!({"apps": [
                {"name": "Notepad", "pid": 10, "running": true, "active": true, "bundle_id": null,
                 "kind": "desktop", "launch_path": "C:\\Windows\\notepad.exe", "windows": 1},
                {"name": "Calculator", "pid": 0, "running": false, "active": false, "bundle_id": null,
                 "kind": "desktop", "launch_path": "calc.exe", "windows": 0}
            ]}),
            "list_windows" => json!({"windows": [
                {"app_name": "Notepad", "pid": 10, "window_id": 1, "z_index": 5, "is_on_screen": true,
                 "minimized": false, "bounds": {"x": 0, "y": 0, "width": 800, "height": 600}}
            ]}),
            "check_permissions" => json!({"elevated": false, "integrity_level": "medium",
                "post_message": true, "uia": true}),
            "clipboard_read" => json!({"supported": true, "types": ["text"], "text": "hello"}),
            _ => json!({}),
        };
        Ok(ok(structured))
    }

    fn assert_has_keys(value: &Value, keys: &[&str]) {
        for key in keys {
            assert!(value.get(*key).is_some(), "missing field `{key}` in {value}");
        }
    }

    // --- screenshot / zoom ---

    #[test]
    fn screenshot_maps_desktop_state_to_bridge_snapshot_fields() {
        let h = harness();
        let value = h
            .backend
            .helper_result("screenshot", json!({"targetWidth": 1280, "targetHeight": 720}))
            .expect("screenshot");
        let (name, args) = h.only_call();
        assert_eq!(name, "get_desktop_state");
        assert_eq!(args, json!({"max_image_dimension": 1280}));
        assert_has_keys(
            &value,
            &["base64", "mimeType", "width", "height", "displayWidth", "displayHeight", "originX", "originY", "displayId"],
        );
        assert_eq!(value["base64"], "iVBORw0KGgo=");
        assert_eq!(value["mimeType"], "image/png");
        assert_eq!(value["width"], 1920.0);
        assert_eq!(value["height"], 1080.0);
        assert_eq!(value["displayWidth"], 3840.0);
        assert_eq!(value["displayHeight"], 2160.0);
        assert_eq!(value["originX"], 0);
        assert_eq!(value["originY"], 0);
        assert_eq!(value["displayId"], 1);
    }

    #[test]
    fn window_mode_screenshot_uses_virtual_screen_without_desktop_scope() {
        // Window isolation enables the virtual screen, so a screenshot composites the granted
        // window and never calls get_desktop_state, even with allowDesktopScope off.
        let h = virtual_harness(
            vec![win("Notepad", 10, 1, Some(1), (100, 50, 200, 100))],
            &["Notepad"],
            |_| Ok(solid(200, 100, [200, 0, 0])),
        );
        let value = h
            .backend
            .helper_result("screenshot", json!({}))
            .expect("window-mode screenshot must not be refused");
        assert_eq!(value["mimeType"], "image/jpeg");
        assert!(
            !h.calls().iter().any(|(name, _)| name == "get_desktop_state"),
            "window mode must not take the whole-desktop path"
        );
    }

    #[test]
    fn whole_desktop_screenshot_is_refused_without_desktop_scope() {
        // Window mode: the desktop image would expose the user's whole desktop, so it must not
        // be requested while allowDesktopScope is off.
        let h = harness_without_desktop_scope();
        let error = h
            .backend
            .helper_result("screenshot", json!({}))
            .expect_err("whole-desktop screenshot must be refused");
        assert_eq!(error, DESKTOP_SCREENSHOT_DISABLED_MESSAGE);
        assert!(
            !h.calls().iter().any(|(name, _)| name == "get_desktop_state"),
            "get_desktop_state must not be called without desktop scope"
        );
    }

    #[test]
    fn screenshot_without_targets_requests_full_size() {
        let h = harness();
        h.backend.helper_result("screenshot", json!({})).expect("screenshot");
        assert_eq!(h.only_call().1, json!({}));
    }

    #[test]
    fn screenshot_without_image_content_is_error() {
        let h = harness_with(|_, _| Ok(ok(json!({"screen_width": 1, "screen_height": 1}))));
        assert!(h.backend.helper_result("screenshot", json!({})).is_err());
    }

    #[test]
    fn zoom_is_unsupported_and_makes_no_call() {
        let h = harness();
        let err = h
            .backend
            .helper_result("zoom", json!({"x": 0, "y": 0, "width": 10, "height": 10}))
            .expect_err("zoom must fail");
        assert!(err.contains("zoom"), "{err}");
        assert!(h.calls().is_empty());
    }

    // --- pointer ---

    #[test]
    fn click_maps_payload_to_desktop_click() {
        let h = harness();
        h.backend
            .helper_result(
                "click",
                json!({"x": 640.0, "y": 480.0, "button": "right", "count": 2, "modifiers": ["shift"]}),
            )
            .expect("click");
        let (name, args) = h.only_call();
        assert_eq!(name, "click");
        assert_eq!(
            args,
            json!({"scope": "desktop", "x": 640, "y": 480, "button": "right", "count": 2, "modifier": ["shift"]})
        );
    }

    #[test]
    fn click_with_null_modifiers_sends_no_modifier_field() {
        let h = harness();
        h.backend
            .helper_result("click", json!({"x": 1.0, "y": 2.0, "button": "left", "count": 1, "modifiers": null}))
            .expect("click");
        let (_, args) = h.only_call();
        assert!(args.get("modifier").is_none(), "{args}");
    }

    #[test]
    fn click_rejects_unknown_button_without_calling() {
        let h = harness();
        assert!(h
            .backend
            .helper_result("click", json!({"x": 1.0, "y": 2.0, "button": "side"}))
            .is_err());
        assert!(h.calls().is_empty());
    }

    #[test]
    fn move_mouse_uses_desktop_move_cursor() {
        let h = harness();
        h.backend
            .helper_result("move_mouse", json!({"x": 12.0, "y": 34.0}))
            .expect("move_mouse");
        assert_eq!(
            h.only_call(),
            ("move_cursor".to_string(), json!({"scope": "desktop", "x": 12, "y": 34}))
        );
    }

    #[test]
    fn drag_with_null_from_uses_cursor_position() {
        let h = harness();
        h.backend
            .helper_result("drag", json!({"from": null, "to": {"x": 300.0, "y": 400.0}}))
            .expect("drag");
        let calls = h.calls();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert_eq!(calls[0].0, "get_cursor_position");
        assert_eq!(
            calls[1],
            (
                "drag".to_string(),
                json!({"scope": "desktop", "from_x": 100, "from_y": 200, "to_x": 300, "to_y": 400})
            )
        );
    }

    #[test]
    fn drag_with_explicit_from_skips_cursor_lookup() {
        let h = harness();
        h.backend
            .helper_result("drag", json!({"from": {"x": 5.0, "y": 6.0}, "to": {"x": 7.0, "y": 8.0}}))
            .expect("drag");
        assert_eq!(
            h.only_call(),
            (
                "drag".to_string(),
                json!({"scope": "desktop", "from_x": 5, "from_y": 6, "to_x": 7, "to_y": 8})
            )
        );
    }

    #[test]
    fn cursor_position_returns_x_and_y() {
        let h = harness();
        let value = h.backend.helper_result("cursor_position", json!({})).expect("cursor");
        assert_eq!(value, json!({"x": 100, "y": 200}));
        assert_eq!(h.only_call().0, "get_cursor_position");
    }

    // --- scroll inversion ---
    // Payloads below are what the bridge sends: scroll_delta(direction, amount) followed by
    // helper_delta_y = -delta_y, so Up(3) gives deltaY = +3 and Down(2) gives deltaY = -2.

    #[test]
    fn scroll_bridge_up_maps_to_direction_up() {
        let h = harness();
        h.backend
            .helper_result("scroll", json!({"x": 10.0, "y": 20.0, "deltaX": 0, "deltaY": 3}))
            .expect("scroll");
        assert_eq!(
            h.only_call(),
            ("scroll".to_string(), json!({"scope": "desktop", "x": 10, "y": 20, "direction": "up", "amount": 3}))
        );
    }

    #[test]
    fn scroll_bridge_down_maps_to_direction_down() {
        let h = harness();
        h.backend
            .helper_result("scroll", json!({"x": 1.0, "y": 1.0, "deltaX": 0, "deltaY": -2}))
            .expect("scroll");
        let (_, args) = h.only_call();
        assert_eq!(args["direction"], "down");
        assert_eq!(args["amount"], 2);
    }

    #[test]
    fn scroll_bridge_right_and_left_map_from_delta_x() {
        let h = harness();
        h.backend
            .helper_result("scroll", json!({"x": 1.0, "y": 1.0, "deltaX": 4, "deltaY": 0}))
            .expect("scroll right");
        h.backend
            .helper_result("scroll", json!({"x": 1.0, "y": 1.0, "deltaX": -4, "deltaY": 0}))
            .expect("scroll left");
        let calls = h.calls();
        assert_eq!(calls[0].1["direction"], "right");
        assert_eq!(calls[0].1["amount"], 4);
        assert_eq!(calls[1].1["direction"], "left");
        assert_eq!(calls[1].1["amount"], 4);
    }

    #[test]
    fn scroll_large_amount_is_split_into_capped_ticks() {
        let h = harness();
        h.backend
            .helper_result("scroll", json!({"x": 1.0, "y": 1.0, "deltaX": 0, "deltaY": 120}))
            .expect("scroll");
        let amounts: Vec<Value> = h.calls().iter().map(|(_, args)| args["amount"].clone()).collect();
        assert_eq!(amounts, vec![json!(50), json!(50), json!(20)]);
    }

    #[test]
    fn scroll_zero_delta_makes_no_call() {
        let h = harness();
        h.backend
            .helper_result("scroll", json!({"x": 1.0, "y": 1.0, "deltaX": 0, "deltaY": 0}))
            .expect("scroll");
        assert!(h.calls().is_empty());
    }

    // --- keyboard ---

    #[test]
    fn type_sends_desktop_type_text() {
        let h = harness();
        h.backend.helper_result("type", json!({"text": "hi there"})).expect("type");
        assert_eq!(
            h.only_call(),
            ("type_text".to_string(), json!({"scope": "desktop", "text": "hi there"}))
        );
    }

    #[test]
    fn key_single_name_uses_press_key_with_alias_mapping() {
        let h = harness();
        h.backend
            .helper_result("key", json!({"keySequence": "enter", "repeat": 1}))
            .expect("key");
        assert_eq!(
            h.only_call(),
            ("press_key".to_string(), json!({"scope": "desktop", "key": "return"}))
        );
    }

    #[test]
    fn key_combo_uses_hotkey_with_modifiers_first() {
        let h = harness();
        h.backend
            .helper_result("key", json!({"keySequence": "ctrl+shift+t", "repeat": 1}))
            .expect("key");
        assert_eq!(
            h.only_call(),
            ("hotkey".to_string(), json!({"scope": "desktop", "keys": ["ctrl", "shift", "t"]}))
        );
    }

    #[test]
    fn key_cmd_v_paste_maps_to_ctrl_v_not_win_v() {
        let h = harness();
        h.backend
            .helper_result("key", json!({"keySequence": "cmd+v", "repeat": 1}))
            .expect("paste");
        assert_eq!(
            h.only_call(),
            ("hotkey".to_string(), json!({"scope": "desktop", "keys": ["ctrl", "v"]}))
        );
    }

    #[test]
    fn key_repeat_repeats_the_call() {
        let h = harness();
        h.backend
            .helper_result("key", json!({"keySequence": "tab", "repeat": 3}))
            .expect("key");
        assert_eq!(h.calls().len(), 3);
    }

    #[test]
    fn key_backspace_maps_to_press_key_backspace() {
        let (tool, args) = key_call("backspace").expect("backspace");
        assert_eq!(tool, "press_key");
        assert_eq!(args, json!({"key": "backspace"}));
        let (tool, args) = key_call("ctrl+BackSpace").expect("combo");
        assert_eq!(tool, "hotkey");
        assert_eq!(args, json!({"keys": ["ctrl", "backspace"]}));
    }

    #[test]
    fn key_sequence_must_end_with_non_modifier() {
        let h = harness();
        assert!(h
            .backend
            .helper_result("key", json!({"keySequence": "ctrl+shift", "repeat": 1}))
            .is_err());
        assert!(h.calls().is_empty());
    }

    #[test]
    fn key_name_mapping_table() {
        let cases = [
            ("Enter", "return"),
            ("return", "return"),
            ("esc", "escape"),
            ("PgUp", "pageup"),
            ("pgdn", "pagedown"),
            ("del", "delete"),
            ("option", "alt"),
            ("cmd", "ctrl"),
            ("command", "ctrl"),
            ("win", "win"),
            ("super", "win"),
            ("meta", "win"),
            ("ArrowLeft", "left"),
            ("f5", "f5"),
            ("a", "a"),
        ];
        for (input, expected) in cases {
            assert_eq!(map_key_name(input).expect(input), expected, "input {input}");
        }
        assert_eq!(map_key_name("Backspace").unwrap(), "backspace");
        assert_eq!(map_key_name("bksp").unwrap(), "backspace");
    }

    #[test]
    fn key_sequence_hotkey_keys_are_all_vocabulary() {
        let (tool, args) = key_call("cmd+shift+z").expect("combo");
        assert_eq!(tool, "hotkey");
        assert_eq!(args["keys"], json!(["ctrl", "shift", "z"]));
    }

    // --- app / window / display ---

    #[test]
    fn open_app_picks_launch_argument_by_identifier_shape() {
        let cases = [
            ("Pkg.App_8wekyb3d8bbwe!App", json!({"aumid": "Pkg.App_8wekyb3d8bbwe!App"})),
            ("C:\\Program Files\\x\\x.exe", json!({"path": "C:\\Program Files\\x\\x.exe"})),
            ("Notepad", json!({"name": "Notepad"})),
        ];
        for (app, expected) in cases {
            let h = harness();
            h.backend
                .helper_result("open_app", json!({"bundleId": app}))
                .expect("open_app");
            assert_eq!(h.only_call(), ("launch_app".to_string(), expected), "app {app}");
        }
    }

    #[test]
    fn frontmost_app_prefers_active_app_with_bridge_field_names() {
        let h = harness();
        let value = h.backend.helper_result("frontmost_app", json!({})).expect("frontmost");
        assert_has_keys(&value, &["bundleId", "displayName"]);
        assert_eq!(value, json!({"bundleId": "Notepad", "displayName": "Notepad"}));
    }

    #[test]
    fn frontmost_app_falls_back_to_top_z_order_window() {
        let h = harness_with(|name, args| {
            if name == "list_apps" {
                return Ok(ok(json!({"apps": [
                    {"name": "Notepad", "running": true, "active": false, "bundle_id": null}
                ]})));
            }
            if name == "list_windows" {
                // \`session\` is added by the backend; the mapping under test is on_screen_only.
                assert_eq!(args["on_screen_only"], json!(true));
                return Ok(ok(json!({"windows": [
                    {"app_name": "Notepad", "z_index": 3, "is_on_screen": true},
                    {"app_name": "Calc", "z_index": 7, "is_on_screen": true},
                    {"app_name": "Ghost", "z_index": null, "is_on_screen": true}
                ]})));
            }
            canned(name, args)
        });
        let value = h.backend.helper_result("frontmost_app", json!({})).expect("frontmost");
        assert_eq!(value, json!({"bundleId": "Calc", "displayName": "Calc"}));
    }

    #[test]
    fn list_running_apps_returns_only_running_with_bridge_field_names() {
        let h = harness();
        let value = h.backend.helper_result("list_running_apps", json!({})).expect("running");
        let apps = value.as_array().expect("array");
        assert_eq!(apps.len(), 1);
        assert_has_keys(&apps[0], &["bundleId", "displayName"]);
        assert_eq!(apps[0]["displayName"], "Notepad");
    }

    #[test]
    fn list_installed_apps_returns_all_apps_with_path() {
        let h = harness();
        let value = h.backend.helper_result("list_installed_apps", json!({})).expect("installed");
        let apps = value.as_array().expect("array");
        assert_eq!(apps.len(), 2);
        assert_has_keys(&apps[1], &["displayName", "bundleId", "path"]);
        assert_eq!(apps[1]["path"], "calc.exe");
    }

    #[test]
    fn check_permissions_maps_uia_to_accessibility() {
        let h = harness();
        let value = h.backend.helper_result("check_permissions", json!({})).expect("perm");
        assert_eq!(value, json!({"accessibility": true, "screenRecording": true}));
        assert_eq!(h.only_call().0, "check_permissions");
    }

    #[test]
    fn read_clipboard_returns_text_string() {
        let h = harness();
        let value = h.backend.helper_result("read_clipboard", json!({})).expect("read");
        assert_eq!(value, Value::String("hello".to_string()));
        assert_eq!(
            h.only_call(),
            ("clipboard_read".to_string(), json!({"include_text": true}))
        );
    }

    #[test]
    fn write_clipboard_sends_text() {
        let h = harness();
        h.backend
            .helper_result("write_clipboard", json!({"text": "copy me"}))
            .expect("write");
        assert_eq!(
            h.only_call(),
            ("clipboard_write".to_string(), json!({"text": "copy me"}))
        );
    }

    #[test]
    fn display_size_reports_logical_size_that_multiplies_back_to_physical() {
        let h = harness();
        let value = h.backend.helper_result("get_display_size", json!({"displayId": null})).expect("size");
        assert_has_keys(&value, &["displayId", "width", "height", "scaleFactor", "originX", "originY", "label"]);
        assert_eq!(value["displayId"], 1);
        let width = value["width"].as_f64().expect("width");
        let height = value["height"].as_f64().expect("height");
        let scale = value["scaleFactor"].as_f64().expect("scale");
        assert_eq!(width * scale, 3840.0);
        assert_eq!(height * scale, 2160.0);
        assert_eq!(h.only_call().0, "get_screen_size");
    }

    #[test]
    fn list_displays_returns_single_primary_display() {
        let h = harness();
        let value = h.backend.helper_result("list_displays", json!({})).expect("displays");
        let displays = value.as_array().expect("array");
        assert_eq!(displays.len(), 1);
        assert_has_keys(&displays[0], &["displayId", "isPrimary", "width", "height", "scaleFactor"]);
        assert_eq!(displays[0]["isPrimary"], true);
    }

    #[test]
    fn find_window_displays_reports_primary_for_matching_app() {
        let h = harness();
        let value = h
            .backend
            .helper_result("find_window_displays", json!({"bundleIds": ["notepad", "calc"]}))
            .expect("windows");
        let locations = value.as_array().expect("array");
        assert_eq!(locations.len(), 1);
        assert_has_keys(&locations[0], &["bundleId", "displayName", "displayIds"]);
        assert_eq!(locations[0]["bundleId"], "notepad");
        assert_eq!(locations[0]["displayIds"], json!([1]));
    }

    #[test]
    fn resolve_prepare_capture_hides_nothing_and_includes_screenshot() {
        let h = harness();
        let value = h
            .backend
            .helper_result("resolve_prepare_capture", json!({"targetWidth": 1280, "targetHeight": 720}))
            .expect("resolve");
        assert_eq!(value["hidden"], json!([]));
        assert_eq!(value["resolvedDisplayId"], 1);
        assert_has_keys(&value, &["base64", "width", "height", "displayWidth", "displayHeight", "originX", "originY", "displayId"]);
        assert_eq!(h.only_call().1, json!({"max_image_dimension": 1280}));
    }

    #[test]
    fn hide_and_policy_commands_have_nothing_to_report() {
        let h = harness();
        assert!(h.backend.helper_result("restore_hidden_apps", json!({"bundleIds": ["x"]})).is_ok());
        assert!(h.backend.helper_result("unhide_apps", json!({"bundleIds": ["x"]})).is_ok());
        assert_eq!(h.backend.helper_result("user_denied_bundle_ids", json!({})).expect("denied"), json!([]));
        assert_eq!(h.backend.helper_result("auto_unhide_enabled", json!({})).expect("auto"), json!(false));
        assert!(h.calls().is_empty());
    }

    #[test]
    fn unsupported_commands_return_err_without_calling() {
        let h = harness();
        for command in ["mouse_down", "mouse_up", "hold_key"] {
            let err = h
                .backend
                .helper_result(command, json!({}))
                .expect_err(command);
            assert_eq!(err, format!("{command} is not supported by cua-driver on Windows"));
        }
        let err = h
            .backend
            .helper_result("app_under_point_nonexistent", json!({}))
            .expect_err("unknown");
        assert!(err.contains("unsupported"), "{err}");
        assert!(h.calls().is_empty());
    }

    // --- health / cancel / protocol ---

    #[test]
    fn health_check_ready_when_tools_present_and_permissions_ok() {
        let h = harness();
        let health = h.backend.health_check().expect("health");
        assert!(health.ready, "{health:?}");
        assert_eq!(health.tool_count, REQUIRED_TOOLS.len());
        assert!(health.missing_tools.is_empty());
        assert_eq!(health.accessibility, Some(true));
        assert_eq!(h.only_call().0, "check_permissions");
    }

    #[test]
    fn health_check_not_ready_when_required_tool_missing() {
        let mut tools = required_tools();
        tools.retain(|tool| tool != "hotkey");
        let h = harness_full(Ok(tools), canned);
        let health = h.backend.health_check().expect("health");
        assert!(!health.ready);
        assert_eq!(health.missing_tools, vec!["hotkey".to_string()]);
        assert!(h.calls().is_empty(), "no permission call when tools are missing");
    }

    #[test]
    fn health_check_not_ready_when_permissions_call_fails() {
        let h = harness_with(|name, args| {
            if name == "check_permissions" {
                Err("permission probe failed".to_string())
            } else {
                canned(name, args)
            }
        });
        let health = h.backend.health_check().expect("health");
        assert!(!health.ready);
        assert_eq!(health.error.as_deref(), Some("permission probe failed"));
    }

    #[test]
    fn health_check_errors_when_tool_listing_fails() {
        let h = harness_full(Err("handshake failed".to_string()), canned);
        assert_eq!(h.backend.health_check().expect_err("listing"), "handshake failed");
    }

    #[test]
    fn cancel_delegates_to_transport() {
        let h = harness();
        h.backend.cancel();
        assert_eq!(h.cancels.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn tool_error_results_become_err() {
        let h = harness_with(|_, _| {
            Err("cua-driver click failed: window not found".to_string())
        });
        assert!(h
            .backend
            .helper_result("click", json!({"x": 1.0, "y": 1.0}))
            .expect_err("click")
            .contains("window not found"));
    }

    #[test]
    fn parse_success_keeps_structured_and_content() {
        let response = json!({"jsonrpc": "2.0", "id": 4, "result": {
            "content": [{"type": "text", "text": "ok"}],
            "structuredContent": {"x": 1},
            "isError": false
        }});
        let parsed = parse_tool_response("t", &response).expect("ok");
        assert_eq!(parsed.structured, json!({"x": 1}));
        assert_eq!(parsed.content.len(), 1);
    }

    #[test]
    fn parse_is_error_uses_text_as_message() {
        let response = json!({"jsonrpc": "2.0", "id": 4, "result": {
            "content": [{"type": "text", "text": "element not found"}], "isError": true
        }});
        assert_eq!(parse_tool_response("click", &response).expect_err("err"), "element not found");
    }

    #[test]
    fn parse_falls_back_to_json_text_when_no_structured_content() {
        let response = json!({"jsonrpc": "2.0", "id": 4, "result": {
            "content": [{"type": "text", "text": "{\"x\":2}"}], "isError": false
        }});
        assert_eq!(parse_tool_response("t", &response).expect("ok").structured, json!({"x": 2}));
    }

    #[test]
    fn parse_json_rpc_error_is_err() {
        let response = json!({"jsonrpc": "2.0", "id": 4, "error": {"code": -32602, "message": "bad args"}});
        assert_eq!(
            parse_tool_response("t", &response).expect_err("err"),
            "cua-driver t failed: bad args"
        );
    }

    /// Fresh empty temp directory unique to this test run; removed by the caller.
    fn resolve_temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "poem-cua-resolve-{tag}-{}-{nanos}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    /// Creates a placeholder file at `path`, creating parent directories as needed.
    fn touch(path: &Path) -> PathBuf {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, b"stub").expect("write stub");
        path.to_path_buf()
    }

    #[test]
    fn resolve_uses_existing_env_override_only() {
        let this_exe = std::env::current_exe().expect("current exe");
        assert_eq!(
            resolve_cua_driver_exe_with(Some(this_exe.clone().into_os_string()), None, None, None),
            Some(this_exe)
        );
        let missing = std::env::temp_dir().join("poem-cua-no-such-driver-xyz.exe");
        assert_eq!(
            resolve_cua_driver_exe_with(Some(missing.clone().into_os_string()), None, None, None),
            None
        );
        assert_eq!(resolve_cua_driver_exe_with(None, None, None, None), None);
    }

    #[test]
    fn resolve_env_override_wins_over_all_candidates() {
        let root = resolve_temp_dir("env-wins");
        let env_exe = touch(&root.join("override").join("cua-driver.exe"));
        let path_exe = touch(&root.join("onpath").join("cua-driver.exe"));
        let local = root.join("local");
        touch(&local.join("PoemAI").join("cua-driver").join("cua-driver.exe"));
        let exe_dir = root.join("app");
        touch(&exe_dir.join("runtime").join("cua-driver.exe"));

        let got = resolve_cua_driver_exe_with(
            Some(env_exe.clone().into_os_string()),
            Some(path_exe.parent().unwrap().as_os_str().to_owned()),
            Some(&exe_dir),
            Some(&local),
        );
        assert_eq!(got, Some(env_exe));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_missing_env_path_falls_through_to_path() {
        let root = resolve_temp_dir("env-missing");
        let path_exe = touch(&root.join("onpath").join("cua-driver.exe"));
        let missing = root.join("nope").join("cua-driver.exe");
        let got = resolve_cua_driver_exe_with(
            Some(missing.into_os_string()),
            Some(path_exe.parent().unwrap().as_os_str().to_owned()),
            None,
            None,
        );
        assert_eq!(got, Some(path_exe));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_bundled_driver_precedes_path() {
        let root = resolve_temp_dir("bundled-before-path");
        let exe_dir = root.join("app");
        let bundled = touch(&exe_dir.join("cua-driver").join("cua-driver.exe"));
        let path_exe = touch(&root.join("onpath").join("cua-driver.exe"));
        let got = resolve_cua_driver_exe_with(
            None,
            Some(path_exe.parent().unwrap().as_os_str().to_owned()),
            Some(&exe_dir),
            None,
        );
        assert_eq!(got, Some(bundled));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_finds_local_app_data_install() {
        let root = resolve_temp_dir("localappdata");
        let local = root.join("local");
        let exe = touch(&local.join("PoemAI").join("cua-driver").join("cua-driver.exe"));
        let got = resolve_cua_driver_exe_with(None, None, None, Some(&local));
        assert_eq!(got, Some(exe));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_finds_exe_dir_runtime_candidate() {
        let root = resolve_temp_dir("runtime");
        let exe_dir = root.join("app");
        let exe = touch(&exe_dir.join("runtime").join("cua-driver.exe"));
        let got = resolve_cua_driver_exe_with(None, None, Some(&exe_dir), None);
        assert_eq!(got, Some(exe));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_finds_exe_dir_resources_candidate() {
        let root = resolve_temp_dir("resources");
        let exe_dir = root.join("app");
        let exe = touch(&exe_dir.join("resources").join("cua-driver").join("cua-driver.exe"));
        let got = resolve_cua_driver_exe_with(None, None, Some(&exe_dir), None);
        assert_eq!(got, Some(exe));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_local_app_data_wins_over_runtime_and_resources() {
        let root = resolve_temp_dir("ordering");
        let local = root.join("local");
        let local_exe = touch(&local.join("PoemAI").join("cua-driver").join("cua-driver.exe"));
        let exe_dir = root.join("app");
        touch(&exe_dir.join("runtime").join("cua-driver.exe"));
        touch(&exe_dir.join("resources").join("cua-driver").join("cua-driver.exe"));
        let got = resolve_cua_driver_exe_with(None, None, Some(&exe_dir), Some(&local));
        assert_eq!(got, Some(local_exe));
        let _ = std::fs::remove_dir_all(&root);
    }

    // --- session lifecycle / desktop scope (mock transport) ---

    fn count_calls(calls: &Calls, name: &str) -> usize {
        lock(calls).iter().filter(|(called, _)| called == name).count()
    }

    fn harness_without_desktop_scope() -> Harness {
        let h = harness_with(canned);
        Harness {
            backend: h.backend.with_desktop_scope(false),
            calls: h.calls,
            cancels: h.cancels,
        }
    }

    #[test]
    fn session_label_has_pid_and_unix_seconds_only() {
        assert_eq!(session_label_for(123, 456), "poem-123-456");
    }

    #[test]
    fn desktop_scope_env_enables_only_for_exact_one() {
        assert!(desktop_scope_from_env_value(Some("1")));
        assert!(desktop_scope_from_env_value(Some(" 1 ")));
        assert!(!desktop_scope_from_env_value(Some("true")));
        assert!(!desktop_scope_from_env_value(Some("0")));
        assert!(!desktop_scope_from_env_value(None));
    }

    #[test]
    fn isolation_env_parses_known_values_and_fails_closed_on_unknown() {
        assert_eq!(isolation_mode_from_env_value(None), Ok(IsolationMode::Window));
        assert_eq!(isolation_mode_from_env_value(Some("")), Ok(IsolationMode::Window));
        assert_eq!(isolation_mode_from_env_value(Some("  ")), Ok(IsolationMode::Window));
        assert_eq!(
            isolation_mode_from_env_value(Some("hidden-desktop")),
            Ok(IsolationMode::HiddenDesktop)
        );
        assert_eq!(
            isolation_mode_from_env_value(Some(" window ")),
            Ok(IsolationMode::Window)
        );
        let error = isolation_mode_from_env_value(Some("desktop")).expect_err("unknown value");
        assert!(error.contains("unknown POEMAI_COMPUTER_USE_ISOLATION value `desktop`"), "{error}");
    }

    #[test]
    fn hidden_desktop_forces_desktop_scope_off_even_when_requested() {
        let calls: Calls = Arc::new(Mutex::new(Vec::new()));
        let transport = MockTransport {
            calls: calls.clone(),
            cancels: Arc::new(AtomicUsize::new(0)),
            tools: Ok(required_tools()),
            responder: Box::new(canned),
        };
        let backend = CuaDriverBackend::with_transport(Arc::new(transport))
            .with_hidden_desktop()
            .with_desktop_scope(true);
        assert!(backend.is_hidden_desktop());
        assert!(!backend.desktop_scope_allowed, "hidden desktop must keep desktop scope off");
        // No window is granted or listed, so a click with no window target is refused.
        let error = backend
            .helper_result("click", json!({"x": 10, "y": 10}))
            .expect_err("desktop-scope click must be refused");
        assert!(
            error == DESKTOP_SCOPE_DISABLED_MESSAGE || error.contains("is not granted"),
            "{error}"
        );
        // The refusal happens before any input call reaches the driver.
        assert!(
            !lock(&calls).iter().any(|(name, _)| name == "click"),
            "no click may reach cua-driver in hidden-desktop mode"
        );
    }

    /// Launcher double that records launches and reports a fixed window table.
    struct MockLauncher {
        launched: Mutex<Vec<String>>,
        teardowns: AtomicUsize,
        /// Args of each launch, in call order (parallel to `launched`).
        launched_args: Mutex<Vec<Vec<String>>>,
        /// Pids passed to `terminate`, in call order.
        terminated: Mutex<Vec<u32>>,
        /// When set, `terminate` fails, as a launcher without per-pid kill would.
        refuse_terminate: bool,
        launch_pid: u32,
    }

    impl AppLauncher for MockLauncher {
        fn launch(&self, app: &str, args: &[String]) -> Result<u32, String> {
            lock(&self.launched).push(app.to_string());
            lock(&self.launched_args).push(args.to_vec());
            Ok(self.launch_pid)
        }

        fn teardown(&self) -> Result<Vec<u32>, String> {
            self.teardowns.fetch_add(1, Ordering::SeqCst);
            Ok(vec![self.launch_pid])
        }

        fn terminate(&self, pid: u32) -> Result<(), String> {
            if self.refuse_terminate {
                return Err("terminate refused".to_string());
            }
            lock(&self.terminated).push(pid);
            Ok(())
        }
    }

    /// Hidden-desktop backend whose driver lists `windows` and whose launcher is `launcher`.
    fn hidden_backend(
        launcher: Arc<MockLauncher>,
        windows: Vec<Value>,
        wait: Duration,
    ) -> CuaDriverBackend {
        hidden_backend_with_apps(launcher, windows, Vec::new(), wait)
    }

    fn hidden_backend_with_apps(
        launcher: Arc<MockLauncher>,
        windows: Vec<Value>,
        apps: Vec<Value>,
        wait: Duration,
    ) -> CuaDriverBackend {
        let windows = Arc::new(windows);
        let apps = Arc::new(apps);
        let transport = MockTransport {
            calls: Arc::new(Mutex::new(Vec::new())),
            cancels: Arc::new(AtomicUsize::new(0)),
            tools: Ok(required_tools()),
            responder: Box::new(move |name, _args| match name {
                "list_windows" => Ok(ok(json!({ "windows": windows.as_ref().clone() }))),
                "list_apps" => Ok(ok(json!({ "apps": apps.as_ref().clone() }))),
                _ => Ok(ok(json!({}))),
            }),
        };
        CuaDriverBackend::with_transport(Arc::new(transport))
            .with_hidden_desktop()
            .with_app_launcher(launcher)
            .with_launch_window_wait(wait)
    }

    #[test]
    fn packaged_app_detector_matches_uwp_name_and_shell_launch_path() {
        let installed = vec![
            json!({"name":"CalculatorApp","kind":"uwp","launch_path":"shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"}),
            json!({"name":"Paint","kind":"desktop","launch_path":"C:\\Windows\\mspaint.exe"}),
        ];
        assert_eq!(
            packaged_app_display_name("calc.exe", &installed).as_deref(),
            Some("CalculatorApp")
        );
        assert_eq!(packaged_app_display_name("mspaint.exe", &installed), None);
        let shell_path_only = vec![json!({"name":"Notepad","kind":"desktop","launch_path":"shell:AppsFolder\\Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"})];
        assert_eq!(
            packaged_app_display_name("notepad.exe", &shell_path_only).as_deref(),
            Some("Notepad")
        );
    }

    #[test]
    fn hidden_open_app_refuses_packaged_app_before_launch() {
        let launcher = Arc::new(MockLauncher {
            launched: Mutex::new(Vec::new()),
            teardowns: AtomicUsize::new(0),
            terminated: Mutex::new(Vec::new()),
            refuse_terminate: false,
            launched_args: Mutex::new(Vec::new()),
            launch_pid: 4242,
        });
        let backend = hidden_backend_with_apps(
            Arc::clone(&launcher),
            Vec::new(),
            vec![json!({"name":"Notepad","kind":"uwp","launch_path":"shell:AppsFolder\\Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"})],
            Duration::from_millis(50),
        );
        backend.target_grants().replace(["Notepad".to_string()]);
        let error = backend
            .helper_result("open_app", json!({"bundleId":"notepad.exe"}))
            .expect_err("packaged app cannot be activated on private desktop");
        assert!(error.contains("packaged Windows app \"Notepad\""), "{error}");
        assert!(error.contains("/computer isolation window"), "{error}");
        assert!(lock(&launcher.launched).is_empty(), "must refuse before launch");
    }

    #[test]
    fn hidden_open_app_launches_granted_app_and_waits_for_its_window() {
        let launcher = Arc::new(MockLauncher {
            launched: Mutex::new(Vec::new()),
            teardowns: AtomicUsize::new(0),
            terminated: Mutex::new(Vec::new()),
            refuse_terminate: false,
            launched_args: Mutex::new(Vec::new()),
            launch_pid: 4242,
        });
        let backend = hidden_backend(
            Arc::clone(&launcher),
            vec![win("notepad", 9001, 7, Some(1), (0, 0, 800, 600))],
            Duration::from_millis(200),
        );
        backend.target_grants().replace(["Notepad".to_string()]);
        let value = backend
            .helper_result("open_app", json!({"bundleId": "notepad.exe"}))
            .expect("granted app launches");
        assert_eq!(value["window"], json!(true), "{value}");
        assert!(value.get("warning").is_none(), "{value}");
        assert_eq!(*lock(&launcher.launched), vec!["notepad.exe".to_string()]);
        assert!(backend.launched_pids().contains(&4242));
    }

    #[test]
    fn hidden_open_app_refuses_ungranted_app_without_launching() {
        let launcher = Arc::new(MockLauncher {
            launched: Mutex::new(Vec::new()),
            teardowns: AtomicUsize::new(0),
            terminated: Mutex::new(Vec::new()),
            refuse_terminate: false,
            launched_args: Mutex::new(Vec::new()),
            launch_pid: 4242,
        });
        let backend = hidden_backend(Arc::clone(&launcher), Vec::new(), Duration::from_millis(50));
        backend.target_grants().replace(["Notepad".to_string()]);
        let error = backend
            .helper_result("open_app", json!({"bundleId": "calc.exe"}))
            .expect_err("ungranted app must not launch");
        assert!(error.contains("is not granted"), "{error}");
        assert!(lock(&launcher.launched).is_empty(), "launcher must not be called");
    }

    #[test]
    fn hidden_open_app_path_does_not_match_a_granted_stem() {
        let launcher = Arc::new(MockLauncher {
            launched: Mutex::new(Vec::new()),
            teardowns: AtomicUsize::new(0),
            terminated: Mutex::new(Vec::new()),
            refuse_terminate: false,
            launched_args: Mutex::new(Vec::new()),
            launch_pid: 4242,
        });
        let backend = hidden_backend(Arc::clone(&launcher), Vec::new(), Duration::from_millis(50));
        backend.target_grants().replace(["notepad".to_string()]);
        let error = backend
            .helper_result("open_app", json!({"bundleId": r"C:\evil\notepad.exe"}))
            .expect_err("a path must not pass as a granted bare name");
        assert!(error.contains("is not granted"), "{error}");
        assert!(lock(&launcher.launched).is_empty());
    }

    /// Launcher whose probes report a packaged-app stub: the process exits at once and, when
    /// `escapes` is set, a new window shows up on the user's real desktop.
    struct StubLauncher {
        launched: Mutex<Vec<String>>,
        terminated: Mutex<Vec<u32>>,
        packaged: Option<bool>,
        running: Option<bool>,
        real_calls: AtomicUsize,
        escapes: bool,
    }

    impl StubLauncher {
        fn new(packaged: Option<bool>, running: Option<bool>, escapes: bool) -> Arc<Self> {
            Arc::new(Self {
                launched: Mutex::new(Vec::new()),
                terminated: Mutex::new(Vec::new()),
                packaged,
                running,
                real_calls: AtomicUsize::new(0),
                escapes,
            })
        }
    }

    impl AppLauncher for StubLauncher {
        fn launch(&self, app: &str, _args: &[String]) -> Result<u32, String> {
            lock(&self.launched).push(app.to_string());
            Ok(4242)
        }

        fn terminate(&self, pid: u32) -> Result<(), String> {
            lock(&self.terminated).push(pid);
            Ok(())
        }

        fn is_running(&self, _pid: u32) -> Option<bool> {
            self.running
        }

        fn resolves_to_packaged_app(&self, _app: &str) -> Option<bool> {
            self.packaged
        }

        fn real_desktop_window_pids(&self) -> Result<Vec<u32>, String> {
            // First call is the snapshot before launch; later calls see the escaped window.
            let call = self.real_calls.fetch_add(1, Ordering::SeqCst);
            Ok(if call > 0 && self.escapes { vec![999] } else { Vec::new() })
        }
    }

    fn stub_backend(launcher: Arc<StubLauncher>, wait: Duration) -> CuaDriverBackend {
        let transport = MockTransport {
            calls: Arc::new(Mutex::new(Vec::new())),
            cancels: Arc::new(AtomicUsize::new(0)),
            tools: Ok(required_tools()),
            responder: Box::new(move |name, _args| match name {
                "list_windows" => Ok(ok(json!({ "windows": [] }))),
                "list_apps" => Ok(ok(json!({ "apps": [] }))),
                _ => Ok(ok(json!({}))),
            }),
        };
        CuaDriverBackend::with_transport(Arc::new(transport))
            .with_hidden_desktop()
            .with_app_launcher(launcher)
            .with_launch_window_wait(wait)
    }

    #[test]
    fn packaged_stub_detector_uses_path_and_size() {
        // Win11 `calc.exe` is a 49 KB launcher in System32.
        assert!(looks_like_packaged_stub(r"C:\Windows\System32\calc.exe", Some(49152)));
        // A real classic calc (large) is not a stub.
        assert!(!looks_like_packaged_stub(r"C:\Windows\System32\calc.exe", Some(900_000)));
        // Size unknown: do not guess for a system exe.
        assert!(!looks_like_packaged_stub(r"C:\Windows\System32\calc.exe", None));
        // Anything under WindowsApps is packaged, whatever its size.
        assert!(looks_like_packaged_stub(
            r"C:\Program Files\WindowsApps\Microsoft.WindowsCalculator_11.2607.0.0_x64__8wekyb3d8bbwe\CalculatorApp.exe",
            Some(10_000_000)
        ));
        assert!(looks_like_packaged_stub(
            r"C:\Users\u\AppData\Local\Microsoft\WindowsApps\python.exe",
            Some(0)
        ));
        // A small system exe that is not a known packaged app is left alone.
        assert!(!looks_like_packaged_stub(r"C:\Windows\System32\whoami.exe", Some(70_000)));
        assert!(!looks_like_packaged_stub(r"C:\Tools\notepad.exe", Some(10_000)));
    }

    #[test]
    fn hidden_open_app_refuses_packaged_stub_before_launch_even_when_list_apps_misses_it() {
        let launcher = StubLauncher::new(Some(true), None, false);
        let backend = stub_backend(Arc::clone(&launcher), Duration::from_millis(50));
        backend.target_grants().replace(["calc.exe".to_string()]);
        let error = backend
            .helper_result("open_app", json!({"bundleId": "calc.exe"}))
            .expect_err("a packaged stub must be refused");
        assert!(error.contains("/computer isolation window"), "{error}");
        assert!(error.contains("poemai://settings/computerUse"), "{error}");
        assert!(lock(&launcher.launched).is_empty(), "must refuse before launch");
    }

    #[test]
    fn hidden_open_app_fails_fast_when_the_launched_process_exits_without_a_window() {
        let launcher = StubLauncher::new(Some(false), Some(false), false);
        // A long deadline proves the failure came from the exit check, not the timeout.
        let backend = stub_backend(Arc::clone(&launcher), Duration::from_secs(30));
        backend.target_grants().replace(["calc.exe".to_string()]);
        let started = Instant::now();
        let error = backend
            .helper_result("open_app", json!({"bundleId": "calc.exe"}))
            .expect_err("an exited stub has no window to control");
        assert!(started.elapsed() < Duration::from_secs(10), "waited {:?}", started.elapsed());
        assert!(error.contains("handed activation to Windows"), "{error}");
        assert!(error.contains("poemai://settings/computerUse"), "{error}");
        assert_eq!(*lock(&launcher.terminated), vec![4242], "pid must be cleaned up");
    }

    #[test]
    fn hidden_open_app_keeps_waiting_while_the_launched_process_is_alive() {
        let launcher = StubLauncher::new(Some(false), Some(true), false);
        let backend = stub_backend(Arc::clone(&launcher), Duration::from_millis(900));
        backend.target_grants().replace(["Notepad".to_string()]);
        let error = backend
            .helper_result("open_app", json!({"bundleId": "notepad.exe"}))
            .expect_err("no window ever appears");
        // Still running, so this is the ordinary timeout path, not the stub path.
        assert!(error.contains("no window appeared on the private desktop"), "{error}");
        assert!(!error.contains("handed activation to Windows"), "{error}");
    }

    #[test]
    fn hidden_open_app_reports_a_window_that_escaped_to_the_real_desktop() {
        let launcher = StubLauncher::new(Some(false), Some(false), true);
        let backend = stub_backend(Arc::clone(&launcher), Duration::from_secs(30));
        backend.target_grants().replace(["calc.exe".to_string()]);
        let error = backend
            .helper_result("open_app", json!({"bundleId": "calc.exe"}))
            .expect_err("stub launch fails");
        assert!(error.contains("real desktop"), "{error}");
        assert!(error.contains("did not touch it"), "{error}");
    }

    #[test]
    fn hidden_open_app_does_not_mention_the_real_desktop_when_nothing_escaped() {
        let launcher = StubLauncher::new(Some(false), Some(false), false);
        let backend = stub_backend(Arc::clone(&launcher), Duration::from_secs(30));
        backend.target_grants().replace(["calc.exe".to_string()]);
        let error = backend
            .helper_result("open_app", json!({"bundleId": "calc.exe"}))
            .expect_err("stub launch fails");
        assert!(!error.contains("real desktop instead"), "{error}");
    }

    #[test]
    fn hidden_open_app_without_window_returns_error() {
        let launcher = Arc::new(MockLauncher {
            launched: Mutex::new(Vec::new()),
            teardowns: AtomicUsize::new(0),
            terminated: Mutex::new(Vec::new()),
            refuse_terminate: false,
            launched_args: Mutex::new(Vec::new()),
            launch_pid: 4242,
        });
        let backend = hidden_backend(Arc::clone(&launcher), Vec::new(), Duration::from_millis(50));
        backend.target_grants().replace(["Notepad".to_string()]);
        let error = backend
            .helper_result("open_app", json!({"bundleId": "notepad.exe"}))
            .expect_err("a launched process without a window is not usable");
        assert!(error.contains("no window appeared on the private desktop"), "{error}");
        assert_eq!(*lock(&launcher.launched), vec!["notepad.exe".to_string()]);
    }

    #[test]
    fn hidden_open_app_failed_launch_terminates_pid_and_retry_does_not_accumulate() {
        let launcher = Arc::new(MockLauncher {
            launched: Mutex::new(Vec::new()),
            teardowns: AtomicUsize::new(0),
            terminated: Mutex::new(Vec::new()),
            refuse_terminate: false,
            launched_args: Mutex::new(Vec::new()),
            launch_pid: 4242,
        });
        let backend = hidden_backend(Arc::clone(&launcher), Vec::new(), Duration::from_millis(50));
        backend.target_grants().replace(["Notepad".to_string()]);

        for _ in 0..2 {
            let error = backend
                .helper_result("open_app", json!({"bundleId": "notepad.exe"}))
                .expect_err("no window appears, so the launch must fail");
            assert!(error.contains("no window appeared"), "{error}");
        }

        // Each failed launch terminates its own pid and the pid is no longer tracked.
        assert_eq!(*lock(&launcher.terminated), vec![4242, 4242]);
        assert!(backend.launched_pids().is_empty(), "{:?}", backend.launched_pids());
        assert_eq!(launcher.teardowns.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn hidden_open_app_keeps_pid_tracked_when_launcher_cannot_terminate() {
        let launcher = Arc::new(MockLauncher {
            launched: Mutex::new(Vec::new()),
            teardowns: AtomicUsize::new(0),
            terminated: Mutex::new(Vec::new()),
            refuse_terminate: true,
            launched_args: Mutex::new(Vec::new()),
            launch_pid: 4242,
        });
        let backend = hidden_backend(Arc::clone(&launcher), Vec::new(), Duration::from_millis(50));
        backend.target_grants().replace(["Notepad".to_string()]);
        let error = backend
            .helper_result("open_app", json!({"bundleId": "notepad.exe"}))
            .expect_err("no window appears");
        assert!(error.contains("no window appeared"), "{error}");
        // The launcher refused to terminate, so the pid stays for session teardown.
        assert_eq!(backend.launched_pids(), vec![4242]);
    }

    #[test]
    fn hidden_teardown_ends_session_and_calls_launcher_teardown() {
        let launcher = Arc::new(MockLauncher {
            launched: Mutex::new(Vec::new()),
            teardowns: AtomicUsize::new(0),
            terminated: Mutex::new(Vec::new()),
            refuse_terminate: false,
            launched_args: Mutex::new(Vec::new()),
            launch_pid: 4242,
        });
        let backend = hidden_backend(Arc::clone(&launcher), Vec::new(), Duration::from_millis(50));
        let killed = backend.teardown_hidden_desktop().expect("teardown");
        assert_eq!(killed, vec![4242]);
        assert_eq!(launcher.teardowns.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn browser_family_matches_stem_case_insensitively_with_or_without_exe() {
        for app in ["chrome.exe", "CHROME.EXE", "chrome", "Chrome", r"C:\Program Files\Google\Chrome\Application\chrome.exe"] {
            assert_eq!(browser_family(app), Some(BrowserFamily::Chromium), "{app}");
        }
        for app in ["msedge.exe", "MSEDGE", "brave.exe", "firefox.exe", "Firefox"] {
            assert!(browser_family(app).is_some(), "{app}");
        }
        assert_eq!(browser_family("firefox.exe"), Some(BrowserFamily::Firefox));
        for app in ["notepad.exe", "calc.exe", "mspaint", "Notepad", "chromedriver.exe", "firefoxish"] {
            assert_eq!(browser_family(app), None, "{app}");
        }
    }

    #[test]
    fn chromium_args_use_the_given_profile_dir_and_skip_first_run() {
        let args = browser_launch_args(BrowserFamily::Chromium, r"C:\tmp\p1");
        assert_eq!(
            args,
            vec![
                r"--user-data-dir=C:\tmp\p1".to_string(),
                "--no-first-run".to_string(),
                "--no-default-browser-check".to_string(),
            ]
        );
    }

    #[test]
    fn firefox_args_use_profile_and_no_remote() {
        let args = browser_launch_args(BrowserFamily::Firefox, r"C:\tmp\p1");
        assert_eq!(
            args,
            vec!["-profile".to_string(), r"C:\tmp\p1".to_string(), "-no-remote".to_string()]
        );
    }

    #[test]
    fn profile_dir_leaves_are_distinct_per_call() {
        let first = profile_dir_leaf(10, 1, 0);
        let second = profile_dir_leaf(10, 1, 1);
        assert_ne!(first, second);
        assert!(!first.contains(['\\', '/', ':']), "{first}");
        let dir_a = create_browser_profile_dir().expect("profile dir a");
        let dir_b = create_browser_profile_dir().expect("profile dir b");
        assert_ne!(dir_a, dir_b);
        assert!(dir_a.starts_with(std::env::temp_dir()), "{}", dir_a.display());
        assert!(dir_a.is_dir() && dir_b.is_dir());
        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    #[test]
    fn hidden_open_app_chrome_passes_temp_profile_args_and_notepad_passes_none() {
        let launcher = Arc::new(MockLauncher {
            launched: Mutex::new(Vec::new()),
            teardowns: AtomicUsize::new(0),
            terminated: Mutex::new(Vec::new()),
            refuse_terminate: false,
            launched_args: Mutex::new(Vec::new()),
            launch_pid: 4242,
        });
        let backend = hidden_backend(
            Arc::clone(&launcher),
            vec![
                win("chrome", 4242, 11, Some(1), (0, 0, 800, 600)),
                win("notepad", 4242, 12, Some(2), (0, 0, 800, 600)),
            ],
            Duration::from_millis(50),
        );
        backend.target_grants().replace(["Chrome".to_string(), "Notepad".to_string()]);
        backend
            .helper_result("open_app", json!({"bundleId": "chrome.exe"}))
            .expect("chrome launches");
        backend
            .helper_result("open_app", json!({"bundleId": "notepad.exe"}))
            .expect("notepad launches");

        assert_eq!(
            *lock(&launcher.launched),
            vec!["chrome.exe".to_string(), "notepad.exe".to_string()]
        );
        let args = lock(&launcher.launched_args).clone();
        assert_eq!(args.len(), 2);
        let chrome = &args[0];
        assert_eq!(chrome.len(), 3, "{chrome:?}");
        assert_eq!(chrome[1], "--no-first-run");
        assert_eq!(chrome[2], "--no-default-browser-check");
        let profile = chrome[0].strip_prefix("--user-data-dir=").expect("user-data-dir arg");
        let profile_path = std::path::Path::new(profile);
        assert!(profile_path.starts_with(std::env::temp_dir()), "{profile}");
        assert!(args[1].is_empty(), "notepad must get no args: {:?}", args[1]);

        // Teardown removes the temp profile created for the chrome launch.
        assert!(profile_path.is_dir(), "profile dir should exist before teardown");
        backend.teardown_hidden_desktop().expect("teardown");
        assert!(!profile_path.exists(), "profile dir should be removed on teardown");
    }

    #[test]
    fn browser_args_never_reference_the_user_profile() {
        // The production profile is a fresh dir under the temp dir. The temp dir itself may sit
        // under the user's home, so the check is on the default-profile folder names, not on
        // the user's home path.
        for family in [BrowserFamily::Chromium, BrowserFamily::Firefox] {
            let dir = create_browser_profile_dir().expect("profile dir");
            assert!(dir.starts_with(std::env::temp_dir()), "{}", dir.display());
            let args = browser_launch_args(family, &dir.display().to_string());
            for arg in &args {
                assert!(!arg.contains("User Data"), "{arg}");
                assert!(!arg.contains("Profiles"), "{arg}");
                assert!(!arg.contains("Default"), "{arg}");
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn start_session_is_called_once_before_the_first_tool_call() {
        let h = harness();
        h.backend.helper_result("screenshot", json!({})).expect("screenshot");
        h.backend.helper_result("cursor_position", json!({})).expect("cursor");
        let all = lock(&h.calls).clone();
        assert_eq!(all[0].0, "start_session", "first transport call must start the session");
        assert_eq!(count_calls(&h.calls, "start_session"), 1);
        let label = all[0].1["session"].as_str().expect("label").to_string();
        assert!(label.starts_with("poem-"), "{label}");
        assert_eq!(label.split('-').nth(1), Some(std::process::id().to_string().as_str()));
        assert_eq!(h.backend.session_label().as_deref(), Some(label.as_str()));
    }

    #[test]
    fn session_is_attached_to_schema_tools_with_the_same_label() {
        let h = harness();
        h.backend.helper_result("screenshot", json!({})).expect("screenshot");
        h.backend
            .helper_result("find_window_displays", json!({"bundleIds": ["Notepad"]}))
            .expect("list_windows");
        h.backend.helper_result("click", json!({"x": 1, "y": 2})).expect("click");
        let label = h.backend.session_label().expect("label");
        let calls = h.raw_calls();
        let by_name = |name: &str| {
            calls
                .iter()
                .find(|(called, _)| called == name)
                .unwrap_or_else(|| panic!("no {name} call in {calls:?}"))
                .1
                .clone()
        };
        assert_eq!(by_name("get_desktop_state")["session"], json!(label));
        assert_eq!(by_name("list_windows")["session"], json!(label));
        assert_eq!(by_name("click")["session"], json!(label));
    }

    #[test]
    fn end_session_runs_once_on_drop_even_after_finish_twice() {
        let h = harness();
        h.backend.helper_result("screenshot", json!({})).expect("screenshot");
        let calls = h.calls.clone();
        h.backend.finish();
        h.backend.finish();
        drop(h);
        assert_eq!(count_calls(&calls, "end_session"), 1);
        let all = lock(&calls).clone();
        let started = all.iter().find(|(name, _)| name == "start_session").expect("start").1.clone();
        let ended = all.iter().find(|(name, _)| name == "end_session").expect("end").1.clone();
        assert_eq!(ended["session"], started["session"]);
    }

    #[test]
    fn cancel_ends_the_active_session() {
        let h = harness();
        h.backend.helper_result("screenshot", json!({})).expect("screenshot");
        h.backend.cancel();
        assert_eq!(h.cancels.load(Ordering::SeqCst), 1);
        assert_eq!(count_calls(&h.calls, "end_session"), 1);
        assert!(h.backend.session_label().is_none());
    }

    #[test]
    fn start_session_failure_degrades_with_warning_and_no_session_field() {
        let h = harness_with(|name, args| {
            if name == "start_session" {
                return Err("driver refused".to_string());
            }
            canned(name, args)
        });
        h.backend.helper_result("screenshot", json!({})).expect("screenshot still works");
        h.backend.helper_result("cursor_position", json!({})).expect("cursor still works");
        assert_eq!(count_calls(&h.calls, "start_session"), 1, "start is attempted once");
        assert!(h.backend.session_label().is_none());
        assert!(h.raw_calls().iter().all(|(_, args)| args.get("session").is_none()));
        let warning = h.backend.last_warning().expect("warning");
        assert!(warning.contains("start_session failed"), "{warning}");
        assert!(warning.contains("driver refused"), "{warning}");
    }

    #[test]
    fn launched_pids_are_tracked_and_never_killed() {
        let h = harness_with(|name, args| {
            if name == "launch_app" {
                return Ok(ok(json!({"pid": 4242})));
            }
            canned(name, args)
        });
        h.backend
            .helper_result("open_app", json!({"bundleId": "notepad"}))
            .expect("open_app");
        assert_eq!(h.backend.launched_pids(), vec![4242]);
        h.backend.finish();
        let all = lock(&h.calls).clone();
        assert!(all.iter().all(|(name, _)| name != "kill_app"), "{all:?}");
        let warning = h.backend.last_warning().expect("warning lists open apps");
        assert!(warning.contains("4242"), "{warning}");
        assert!(warning.contains("not closed"), "{warning}");
    }

    #[test]
    fn desktop_scope_disabled_refuses_desktop_input_without_calling() {
        // No grants exist, so untargeted pointer and keyboard input fail closed before any
        // input tool call. move_mouse is desktop-only and reports the scope message.
        let h = harness_without_desktop_scope();
        let refused = [
            h.backend.helper_result("click", json!({"x": 1, "y": 2})),
            h.backend.helper_result("type", json!({"text": "hi"})),
            h.backend.helper_result("key", json!({"keySequence": "return", "repeat": 1})),
            h.backend.helper_result("scroll", json!({"x": 1, "y": 2, "deltaY": 3})),
            h.backend.helper_result("drag", json!({"from": {"x": 1, "y": 2}, "to": {"x": 3, "y": 4}})),
            h.backend.helper_result("move_mouse", json!({"x": 1, "y": 2})),
        ];
        for result in &refused {
            assert!(result.is_err(), "must be refused: {result:?}");
        }
        assert_eq!(
            refused[5].as_ref().expect_err("move_mouse"),
            DESKTOP_SCOPE_DISABLED_MESSAGE
        );
        let input_tools = ["click", "type_text", "press_key", "hotkey", "scroll", "drag", "move_cursor"];
        let sent: Vec<_> = h
            .calls()
            .into_iter()
            .filter(|(name, _)| input_tools.contains(&name.as_str()))
            .collect();
        assert!(sent.is_empty(), "refused input must send no input: {sent:?}");
    }

    #[test]
    fn whole_desktop_screenshot_stays_refused_when_virtual_screen_is_explicitly_off() {
        // Even with the virtual screen explicitly disabled, the whole-desktop path needs
        // allowDesktopScope; the refusal must not depend on which mode the default picks.
        let h = harness_without_desktop_scope();
        let h = Harness {
            backend: h.backend.with_virtual_screen(false),
            calls: h.calls,
            cancels: h.cancels,
        };
        let error = h
            .backend
            .helper_result("screenshot", json!({}))
            .expect_err("whole-desktop screenshot must be refused");
        assert_eq!(error, DESKTOP_SCREENSHOT_DISABLED_MESSAGE);
        assert!(!h.calls().iter().any(|(name, _)| name == "get_desktop_state"));
    }

    #[test]
    fn desktop_scope_disabled_still_allows_read_only_commands() {
        // A whole-desktop screenshot is refused without desktop scope (see
        // `whole_desktop_screenshot_is_refused_without_desktop_scope`), so it is not listed here.
        let h = harness_without_desktop_scope();
        h.backend.helper_result("cursor_position", json!({})).expect("cursor_position");
        h.backend.helper_result("list_running_apps", json!({})).expect("list_apps");
        h.backend.helper_result("check_permissions", json!({})).expect("check_permissions");
        h.backend.helper_result("read_clipboard", json!({})).expect("clipboard_read");
    }

    #[test]
    fn desktop_scope_enabled_allows_desktop_input() {
        let h = harness();
        h.backend.helper_result("click", json!({"x": 1, "y": 2})).expect("click");
        h.backend.helper_result("type", json!({"text": "hi"})).expect("type");
        h.backend.helper_result("key", json!({"keySequence": "return", "repeat": 1})).expect("key");
        h.backend.helper_result("scroll", json!({"x": 1, "y": 2, "deltaY": 3})).expect("scroll");
        h.backend.helper_result("drag", json!({"to": {"x": 1, "y": 2}})).expect("drag");
        h.backend.helper_result("move_mouse", json!({"x": 1, "y": 2})).expect("move");
        // click, type, key, scroll, drag (+ get_cursor_position for the missing from), move.
        assert_eq!(h.calls().len(), 7, "{:?}", h.calls());
    }

    #[test]
    fn window_scoped_click_maps_to_window_scope_without_desktop_scope() {
        let h = window_harness(vec![win("Notepad", 99, 7, Some(1), (0, 0, 400, 400))], &["Notepad"]);
        h.backend
            .helper_result("click", json!({"x": 10, "y": 20, "windowId": 7, "pid": 99}))
            .expect("window click");
        let (name, args) = only_input(&h);
        assert_eq!(name, "click");
        assert_eq!(args["scope"], "window");
        assert_eq!(args["pid"], 99);
        assert_eq!(args["window_id"], 7);
        assert_eq!(args["delivery_mode"], "background");
        assert_eq!(args["x"], 10);
        assert_eq!(args["y"], 20);
    }

    #[test]
    fn window_scoped_key_type_and_scroll_carry_the_window_target() {
        let h = window_harness(vec![win("Notepad", 99, 7, Some(1), (0, 0, 400, 400))], &["Notepad"]);
        h.backend
            .helper_result("key", json!({"keySequence": "ctrl+v", "repeat": 1, "windowId": 7, "pid": 99}))
            .expect("window key");
        h.backend
            .helper_result("type", json!({"text": "hi", "windowId": 7, "pid": 99}))
            .expect("window type");
        h.backend
            .helper_result("scroll", json!({"x": 1, "y": 2, "deltaY": 1, "windowId": 7, "pid": 99}))
            .expect("window scroll");
        let calls = input_calls(&h);
        assert_eq!(calls.len(), 3, "{calls:?}");
        for (name, args) in &calls {
            assert_eq!(args["scope"], "window", "{name}: {args}");
            assert_eq!(args["pid"], 99, "{name}");
            assert_eq!(args["window_id"], 7, "{name}");
        }
    }

    #[test]
    fn partial_window_target_is_an_error_and_never_downgrades_to_desktop() {
        let h = harness();
        assert!(h
            .backend
            .helper_result("click", json!({"x": 1, "y": 2, "windowId": 7}))
            .is_err());
        assert!(h.calls().is_empty());
    }

    #[test]
    fn window_target_is_rejected_for_drag_and_move_which_have_no_window_form() {
        let h = harness();
        assert!(h
            .backend
            .helper_result("drag", json!({"to": {"x": 1, "y": 2}, "windowId": 7, "pid": 99}))
            .is_err());
        assert!(h
            .backend
            .helper_result("move_mouse", json!({"x": 1, "y": 2, "windowId": 7, "pid": 99}))
            .is_err());
        assert!(input_calls(&h).is_empty());
    }

    // --- pixel baseline (get_window_state capture) for window-scoped pointer actions ---

    /// Mock for virtual-screen mode: `list_windows` returns `windows`, Notepad is active, and
    /// `get_window_state` returns a 200x100 PNG with a fresh `capture_id` (`cap-N`, N counted
    /// from 1). Every other tool goes to `action`. Desktop scope is off.
    fn pixel_harness<F>(windows: Vec<Value>, grants: &[&str], action: F) -> Harness
    where
        F: Fn(&str, &Value) -> Result<CuaToolResult, String> + Send + Sync + 'static,
    {
        let windows = Value::Array(windows);
        let captures = Arc::new(AtomicUsize::new(0));
        let h = harness_with(move |name, args| match name {
            "list_windows" => Ok(ok(json!({"windows": windows.clone()}))),
            "list_apps" => Ok(ok(json!({"apps": [
                {"name": "Notepad", "pid": 10, "running": true, "active": true, "bundle_id": null}
            ]}))),
            // An element-tree read carries no screenshot; the test's own responder answers it.
            "get_window_state" if args["include_accessibility_tree"] == json!(true) => action(name, args),
            "get_window_state" => {
                let n = captures.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(CuaToolResult {
                    structured: json!({"capture_id": format!("cap-{n}")}),
                    content: vec![json!({
                        "type": "image",
                        "data": BASE64_STANDARD.encode(png_bytes(&solid(200, 100, [200, 0, 0]))),
                        "mimeType": "image/png"
                    })],
                })
            }
            _ => action(name, args),
        });
        h.backend.target_grants().replace(grants.iter().map(|grant| grant.to_string()));
        Harness {
            backend: h
                .backend
                .with_desktop_scope(false)
                .with_virtual_screen(true)
                .with_window_cache_ttl(Duration::ZERO),
            calls: h.calls,
            cancels: h.cancels,
        }
    }

    /// Notepad at (0,0) 200x100, the only window.
    fn notepad_window() -> Vec<Value> {
        vec![win("Notepad", 10, 1, Some(9), (0, 0, 200, 100))]
    }

    /// Raw calls (with `session`) to `name`, in order.
    fn raw_named(h: &Harness, name: &str) -> Vec<Value> {
        h.raw_calls()
            .into_iter()
            .filter(|(called, _)| called == name)
            .map(|(_, args)| args)
            .collect()
    }

    /// Asserts that no call the mock recorded (lifecycle included) asks for foreground delivery.
    /// Background-unavailable errors must surface to the model, never trigger this retry.
    fn assert_never_foreground(h: &Harness) {
        for (name, args) in lock(&h.calls).iter() {
            let text = args.to_string();
            assert!(
                !text.contains(r#""delivery_mode":"foreground""#),
                "{name} was sent with foreground delivery: {text}"
            );
        }
    }

    const BACKGROUND_UNAVAILABLE_SCROLL: &str = "Background delivery is not available for target window class 'Notepad' on this event kind (mouse_scroll). Retry with delivery_mode:\"foreground\"";

    #[test]
    fn click_captures_target_window_with_session_label_when_no_capture_exists() {
        let h = pixel_harness(notepad_window(), &["Notepad"], |name, args| canned(name, args));
        h.backend.helper_result("click", json!({"x": 50, "y": 60})).expect("click");
        let label = h.backend.session_label().expect("session label");
        let captures = raw_named(&h, "get_window_state");
        assert_eq!(captures.len(), 1, "{captures:?}");
        assert_eq!(captures[0]["window_id"], 1);
        assert_eq!(captures[0]["session"], json!(label));
        let clicks = raw_named(&h, "click");
        assert_eq!(clicks.len(), 1, "{clicks:?}");
        assert_eq!(clicks[0]["session"], json!(label));
        assert_eq!((clicks[0]["x"].clone(), clicks[0]["y"].clone()), (json!(50), json!(60)));
        assert_never_foreground(&h);
    }

    #[test]
    fn click_reuses_the_capture_within_the_ttl() {
        let h = pixel_harness(notepad_window(), &["Notepad"], |name, args| canned(name, args));
        h.backend.helper_result("click", json!({"x": 50, "y": 60})).expect("first click");
        h.backend.helper_result("click", json!({"x": 70, "y": 80})).expect("second click");
        assert_eq!(raw_named(&h, "get_window_state").len(), 1, "second click must reuse the capture");
        assert_eq!(raw_named(&h, "click").len(), 2);
        assert_never_foreground(&h);
    }

    #[test]
    fn click_passes_the_capture_id_returned_by_get_window_state() {
        let h = pixel_harness(notepad_window(), &["Notepad"], |name, args| canned(name, args));
        h.backend.helper_result("click", json!({"x": 50, "y": 60})).expect("click");
        let clicks = raw_named(&h, "click");
        assert_eq!(clicks[0]["capture_id"], json!("cap-1"), "{clicks:?}");
        assert_never_foreground(&h);
    }

    #[test]
    fn session_mismatch_refreshes_the_capture_and_retries_once() {
        let clicks_seen = Arc::new(AtomicUsize::new(0));
        let seen = clicks_seen.clone();
        let h = pixel_harness(notepad_window(), &["Notepad"], move |name, args| {
            if name == "click" && seen.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err("cua-driver click failed: The current screenshot of window 1 belongs to another session. Call get_window_state(...) on this connection before using pixels.".to_string());
            }
            canned(name, args)
        });
        h.backend.helper_result("click", json!({"x": 50, "y": 60})).expect("retry succeeds");
        let clicks = raw_named(&h, "click");
        assert_eq!(clicks.len(), 2, "exactly one retry: {clicks:?}");
        assert_eq!(clicks[0]["capture_id"], json!("cap-1"));
        assert_eq!(clicks[1]["capture_id"], json!("cap-2"), "retry must use the refreshed capture");
        assert_eq!(raw_named(&h, "get_window_state").len(), 2);
        assert_never_foreground(&h);
    }

    #[test]
    fn session_mismatch_that_persists_surfaces_after_one_retry() {
        let h = pixel_harness(notepad_window(), &["Notepad"], |name, args| match name {
            "click" => Err("The current screenshot of window 1 belongs to another session.".to_string()),
            _ => canned(name, args),
        });
        let err = h
            .backend
            .helper_result("click", json!({"x": 50, "y": 60}))
            .expect_err("persistent mismatch must surface");
        assert!(err.contains("belongs to another session"), "{err}");
        assert_eq!(raw_named(&h, "click").len(), 2, "one retry, no more");
        assert_never_foreground(&h);
    }

    #[test]
    fn failed_click_does_not_set_last_click_window() {
        let h = pixel_harness(notepad_window(), &["Notepad"], |name, args| match name {
            "click" => Err("driver refused the click".to_string()),
            _ => canned(name, args),
        });
        assert!(h.backend.helper_result("click", json!({"x": 50, "y": 60})).is_err());
        assert!(lock(&h.backend.last_click_window).is_none());
        assert_never_foreground(&h);
    }

    #[test]
    fn successful_click_makes_a_following_type_target_its_window() {
        let h = pixel_harness(notepad_window(), &["Notepad"], |name, args| canned(name, args));
        h.backend.helper_result("click", json!({"x": 50, "y": 60})).expect("click");
        h.backend.helper_result("type", json!({"text": "hi"})).expect("type");
        let (name, args) = only_input_named(&h, "type_text");
        assert_eq!(name, "type_text");
        assert_eq!(args["window_id"], 1, "{args}");
        assert_eq!(args["pid"], 10);
        assert_eq!(args["delivery_mode"], "background");
        assert_never_foreground(&h);
    }

    /// The single call to `name` (session removed), for input tools the helper tests track.
    fn only_input_named(h: &Harness, name: &str) -> (String, Value) {
        let calls: Vec<(String, Value)> = h.calls().into_iter().filter(|(called, _)| called == name).collect();
        assert_eq!(calls.len(), 1, "expected one {name} call, got {calls:?}");
        calls.into_iter().next().expect("one call")
    }

    #[test]
    fn scroll_background_unavailable_falls_back_to_keys_with_one_scroll_call() {
        let h = pixel_harness(notepad_window(), &["Notepad"], |name, args| match name {
            "scroll" => Err(BACKGROUND_UNAVAILABLE_SCROLL.to_string()),
            _ => canned(name, args),
        });
        h.backend
            .helper_result("scroll", json!({"x": 50, "y": 60, "deltaY": 3}))
            .expect("falls back to background arrow keys instead of failing");
        assert_eq!(raw_named(&h, "scroll").len(), 1, "the wheel is tried once, never retried in the foreground");
        assert_eq!(raw_named(&h, "press_key").len(), 9, "3 ticks * 3 presses");
        assert_never_foreground(&h);
    }

    #[test]
    fn isolated_scroll_uses_the_innermost_scrollable_element_and_sends_no_keys() {
        let h = pixel_harness(
            notepad_window(),
            &["Notepad"],
            |name, args| match name {
                // The wheel is refused in the background, as for Notepad and most apps.
                "scroll" if args.get("element_token").is_none() => Err(BACKGROUND_UNAVAILABLE_SCROLL.to_string()),
                "get_window_state" if args["include_accessibility_tree"] == json!(true) => Ok(ok(json!({"elements": [
                    {"element_index": 1, "element_token": "outer:1", "actions": ["scroll"], "frame": {"x": 0, "y": 0, "w": 200, "h": 100}},
                    {"element_index": 2, "element_token": "small:2", "actions": ["scroll"], "frame": {"x": 40, "y": 40, "w": 60, "h": 40}},
                    {"element_index": 3, "element_token": "far:3", "actions": ["scroll"], "frame": {"x": 150, "y": 0, "w": 20, "h": 20}},
                    {"element_index": 4, "element_token": "button:4", "actions": ["click"], "frame": {"x": 50, "y": 60, "w": 10, "h": 10}}
                ]}))),
                _ => canned(name, args),
            },
        );
        h.backend.helper_result("scroll", json!({"x": 50, "y": 60, "deltaY": -3})).expect("scroll");
        assert!(raw_named(&h, "press_key").is_empty(), "a real scroll must not move the caret with keys: {:?}", h.calls());
        let scrolls: Vec<Value> = raw_named(&h, "scroll").into_iter().filter(|a| a.get("element_token").is_some()).collect();
        assert_eq!(scrolls.len(), 1, "{scrolls:?}");
        assert_eq!(scrolls[0]["element_token"], "small:2", "the smallest scrollable containing the point wins");
        assert_eq!(scrolls[0]["direction"], "down");
        assert_eq!(scrolls[0]["amount"], 3);
        assert_never_foreground(&h);
    }

    #[test]
    fn scroll_error_that_is_not_background_unavailable_is_still_returned() {
        let h = pixel_harness(notepad_window(), &["Notepad"], |name, args| match name {
            "scroll" => Err("driver exploded".to_string()),
            _ => canned(name, args),
        });
        let err = h
            .backend
            .helper_result("scroll", json!({"x": 50, "y": 60, "deltaY": 3}))
            .expect_err("other errors must not be swallowed");
        assert!(err.contains("driver exploded"), "{err}");
        assert!(raw_named(&h, "press_key").is_empty());
    }

    fn focus_harness(app: &'static str) -> Harness {
        crate::server_requests::set_focus_prompt_handler(|app, _| app == "FocusOk");
        let windows = Value::Array(vec![win(app, 99, 7, Some(1), (0, 0, 400, 400))]);
        let h = harness_with(move |name, args| match name {
            "list_windows" => Ok(ok(json!({"windows": windows.clone()}))),
            "list_apps" => Ok(ok(json!({"apps": [
                {"name": app, "pid": 99, "running": true, "active": true, "bundle_id": null}
            ]}))),
            "press_key" if args["delivery_mode"] == json!("background") => Err(
                "background_unavailable: drops posted keys. Retry with delivery_mode:\"foreground\"".to_string(),
            ),
            _ => canned(name, args),
        });
        h.backend.target_grants().replace([app.to_string()]);
        Harness {
            backend: h.backend.with_desktop_scope(false).with_window_cache_ttl(Duration::ZERO),
            calls: h.calls,
            cancels: h.cancels,
        }
    }

    #[test]
    fn approved_focus_retries_a_dropped_key_once_in_the_foreground() {
        let h = focus_harness("FocusOk");
        h.backend
            .helper_result("key", json!({"keySequence": "q", "repeat": 1, "windowId": 7, "pid": 99}))
            .expect("approved foreground retry succeeds");
        let keys = raw_named(&h, "press_key");
        assert_eq!(keys.len(), 2, "{keys:?}");
        assert_eq!(keys[0]["delivery_mode"], "background");
        assert_eq!(keys[1]["delivery_mode"], "foreground");
        // The approval is remembered for this pid: no second prompt is needed.
        assert!(lock(&h.backend.focus_approved).contains(&99));
    }

    #[test]
    fn denied_focus_never_sends_foreground_and_reports_the_refusal() {
        let h = focus_harness("FocusDenied");
        let err = h
            .backend
            .helper_result("key", json!({"keySequence": "q", "repeat": 1, "windowId": 7, "pid": 99}))
            .expect_err("denied");
        assert!(err.contains("Foreground focus was not granted"), "{err}");
        assert_never_foreground(&h);
        assert!(lock(&h.backend.focus_approved).is_empty());
    }

    /// A window with one Edit whose value changes on `press_key` / `type_text` only when
    /// `delivers` is true, and whose `set_value` works only when `set_value_works` is true.
    fn readback_harness(delivers: bool, set_value_works: bool) -> Harness {
        let value = Arc::new(Mutex::new(String::from("abc\r")));
        let windows = Value::Array(vec![win("ReadBack", 99, 7, Some(1), (0, 0, 400, 400))]);
        let h = harness_with(move |name, args| match name {
            "list_windows" => Ok(ok(json!({"windows": windows.clone()}))),
            "list_apps" => Ok(ok(json!({"apps": [
                {"name": "ReadBack", "pid": 99, "running": true, "active": true, "bundle_id": null}
            ]}))),
            "get_window_state" if args["include_accessibility_tree"] == json!(true) => Ok(ok(json!({"elements": [
                {"element_index": 0, "element_token": "s:0", "role": "Edit", "enabled": true,
                 "focused": true, "value": lock(&value).clone(),
                 "frame": {"x": 0, "y": 0, "w": 100, "h": 20}}
            ]}))),
            "press_key" | "type_text" if delivers => {
                lock(&value).push('Z');
                Ok(ok(json!({})))
            }
            "set_value" if set_value_works => {
                *lock(&value) = args["value"].as_str().unwrap_or_default().to_string();
                Ok(ok(json!({})))
            }
            _ => canned(name, args),
        });
        h.backend.target_grants().replace(["ReadBack".to_string()]);
        Harness {
            backend: h.backend.with_desktop_scope(false).with_window_cache_ttl(Duration::ZERO),
            calls: h.calls,
            cancels: h.cancels,
        }
    }

    fn target(text_key: &str, field: &str) -> Value {
        json!({ field: text_key, "repeat": 1, "windowId": 7, "pid": 99 })
    }

    #[test]
    fn key_that_changes_the_value_is_accepted_without_extra_calls() {
        let h = readback_harness(true, false);
        h.backend.helper_result("key", target("q", "keySequence")).expect("delivered");
        assert_eq!(raw_named(&h, "press_key").len(), 1);
        assert_never_foreground(&h);
    }

    #[test]
    fn dropped_text_key_is_an_error_not_a_silent_success() {
        let h = readback_harness(false, false);
        let err = h.backend.helper_result("key", target("q", "keySequence")).expect_err("dropped");
        assert!(err.contains("the key was sent but no control's value changed"), "{err}");
        assert!(err.contains("Foreground focus was not granted"), "{err}");
        assert_never_foreground(&h);
    }

    #[test]
    fn shortcuts_are_not_read_back() {
        let h = readback_harness(false, false);
        h.backend.helper_result("key", target("ctrl+a", "keySequence")).expect("shortcut passes through");
        assert!(raw_named(&h, "get_window_state").iter().all(|a| a["include_accessibility_tree"] != json!(true)),
            "a shortcut must not trigger a tree read");
    }

    #[test]
    fn dropped_type_is_rescued_by_set_value_and_the_trailing_cr_is_kept_out() {
        let h = readback_harness(false, true);
        h.backend
            .helper_result("type", json!({"text": "XYZ", "windowId": 7, "pid": 99}))
            .expect("set_value fallback");
        let sets = raw_named(&h, "set_value");
        assert_eq!(sets.len(), 1, "{sets:?}");
        assert_eq!(sets[0]["value"], "abcXYZ", "trailing CR trimmed before appending");
        assert!(sets[0].get("delivery_mode").is_none() && sets[0].get("scope").is_none());
    }

    #[test]
    fn dropped_type_with_failing_set_value_errors_out() {
        let h = readback_harness(false, false);
        let err = h
            .backend
            .helper_result("type", json!({"text": "XYZ", "windowId": 7, "pid": 99}))
            .expect_err("nothing worked");
        assert!(err.contains("NOT entered"), "{err}");
    }

    #[test]
    fn dropped_text_key_is_rescued_through_uia_without_any_focus() {
        let h = readback_harness(false, true);
        let out = h.backend.helper_result("key", target("q", "keySequence")).expect("uia rescue");
        assert_eq!(out["route"], "uia_set_value", "{out}");
        let sets = raw_named(&h, "set_value");
        assert_eq!(sets.len(), 1, "{sets:?}");
        assert_eq!(sets[0]["value"], "abcq");
        assert_never_foreground(&h);
    }

    #[test]
    fn dropped_backspace_is_rescued_through_uia() {
        let h = readback_harness(false, true);
        let out = h.backend.helper_result("key", target("backspace", "keySequence")).expect("uia rescue");
        assert_eq!(out["route"], "uia_set_value", "{out}");
        assert_eq!(raw_named(&h, "set_value")[0]["value"], "ab");
    }

    #[test]
    fn shortcut_result_is_marked_unverified() {
        let h = readback_harness(false, false);
        let out = h.backend.helper_result("key", target("ctrl+a", "keySequence")).expect("passes through");
        assert_eq!(out["unverified"], true, "{out}");
    }

    #[test]
    fn click_background_unavailable_maps_without_a_foreground_retry() {
        let h = pixel_harness(notepad_window(), &["Notepad"], |name, args| match name {
            "click" => Err("background_unavailable: Chromium content drops posted events. Retry with delivery_mode:\"foreground\"".to_string()),
            _ => canned(name, args),
        });
        let err = h
            .backend
            .helper_result("click", json!({"x": 50, "y": 60}))
            .expect_err("click must fail");
        assert!(err.contains("click is not supported in the isolated background mode"), "{err}");
        assert!(err.contains("background_unavailable"), "driver text kept: {err}");
        assert_eq!(raw_named(&h, "click").len(), 1);
        assert!(lock(&h.backend.last_click_window).is_none());
        assert_never_foreground(&h);
    }

    #[test]
    fn key_background_unavailable_maps_to_clear_message_with_one_call() {
        let h = pixel_harness(notepad_window(), &["Notepad"], |name, args| match name {
            "press_key" => Err(BACKGROUND_UNAVAILABLE_SCROLL.to_string()),
            _ => canned(name, args),
        });
        let err = h
            .backend
            .helper_result("key", json!({"keySequence": "Page_Down", "repeat": 1}))
            .expect_err("key must fail");
        assert!(err.contains("isolated background mode"), "{err}");
        let keys = raw_named(&h, "press_key");
        assert_eq!(keys.len(), 1, "{keys:?}");
        assert_eq!(keys[0]["key"], "pagedown");
        assert_never_foreground(&h);
    }

    #[test]
    fn navigation_key_names_map_to_the_cua_vocabulary() {
        for (input, expected) in [
            ("Page_Down", "pagedown"),
            ("PageDown", "pagedown"),
            ("pagedown", "pagedown"),
            ("Page_Up", "pageup"),
            ("Down", "down"),
            ("End", "end"),
            ("Home", "home"),
            ("Escape", "escape"),
            ("Return", "return"),
            ("F5", "f5"),
        ] {
            assert_eq!(map_key_name(input).expect(input), expected, "input {input}");
        }
    }

    #[test]
    fn backspace_and_delete_stay_distinct() {
        assert_eq!(map_key_name("Backspace").unwrap(), "backspace");
        assert_eq!(map_key_name("bksp").unwrap(), "backspace");
        assert_eq!(map_key_name("Delete").unwrap(), "delete");
    }

    #[test]
    fn background_unavailable_detection_matches_both_driver_phrasings() {
        assert!(is_background_unavailable("background_unavailable: x"));
        assert!(is_background_unavailable(BACKGROUND_UNAVAILABLE_SCROLL));
        assert!(!is_background_unavailable("driver refused the click"));
        assert!(is_session_mismatch("... belongs to another session. Call get_window_state"));
        assert!(!is_session_mismatch("driver refused the click"));
    }

    // --- grant-scoped window targeting (no desktop scope) ---

    fn win(app: &str, pid: u64, hwnd: u64, z: Option<i64>, bounds: (i64, i64, i64, i64)) -> Value {
        json!({
            "app_name": app,
            "title": app,
            "pid": pid,
            "window_id": hwnd,
            "z_index": z,
            "is_on_screen": true,
            "minimized": false,
            "bounds": {"x": bounds.0, "y": bounds.1, "width": bounds.2, "height": bounds.3}
        })
    }

    fn with_field(mut window: Value, key: &str, value: Value) -> Value {
        window[key] = value;
        window
    }

    fn parsed(app: &str, pid: u64) -> WindowInfo {
        WindowInfo::parse(&win(app, pid, 1, Some(1), (0, 0, 100, 100))).expect("window parses")
    }

    fn grant_backend(grants: &[&str]) -> Harness {
        window_harness_with_ttl(Vec::new(), grants, Duration::ZERO)
    }

    #[test]
    fn calc_grant_allows_packaged_host_window_of_launched_pid() {
        let h = grant_backend(&["calc.exe"]);
        h.backend.record_launched_for_grant("calc.exe", 777);
        // An ApplicationFrameHost window is granted only when its title is the app (task 2).
        assert!(h.backend.window_granted(&parsed_titled("ApplicationFrameHost.exe", "Calculator", 777)));
        assert!(h.backend.window_granted(&parsed("CalculatorApp.exe", 777)));
        // The plain executable name still matches as before.
        assert!(h.backend.window_granted(&parsed("calc.exe", 777)));
    }

    #[test]
    fn calc_grant_refuses_application_frame_host_with_unlaunched_pid() {
        // Another UWP app hosted by ApplicationFrameHost: its pid was never launched by us.
        let h = grant_backend(&["calc.exe"]);
        h.backend.record_launched_for_grant("calc.exe", 777);
        assert!(!h.backend.window_granted(&parsed("ApplicationFrameHost.exe", 888)));
        assert!(!h.backend.window_granted(&parsed("CalculatorApp.exe", 888)));
    }

    #[test]
    fn calc_grant_refuses_notepad_even_with_a_launched_pid() {
        let h = grant_backend(&["calc.exe"]);
        h.backend.record_launched_for_grant("calc.exe", 777);
        assert!(!h.backend.window_granted(&parsed("notepad.exe", 777)));
        assert!(!h.backend.window_granted(&parsed("notepad.exe", 888)));
    }

    #[test]
    fn notepad_grant_never_gets_calc_alias_windows() {
        let h = grant_backend(&["notepad.exe"]);
        h.backend.record_launched_for_grant("calc.exe", 777);
        assert!(!h.backend.window_granted(&parsed("ApplicationFrameHost.exe", 777)));
        assert!(!h.backend.window_granted(&parsed("CalculatorApp.exe", 777)));
        // A notepad grant still allows notepad itself.
        assert!(h.backend.window_granted(&parsed("notepad.exe", 1)));
    }

    #[test]
    fn alias_pid_recorded_for_other_grant_is_not_applied() {
        // The pid was launched for notepad, so it must not open calc's alias.
        let h = grant_backend(&["calc.exe"]);
        h.backend.record_launched_for_grant("notepad.exe", 777);
        assert!(!h.backend.window_granted(&parsed("ApplicationFrameHost.exe", 777)));
    }

    fn parsed_titled(app: &str, title: &str, pid: u64) -> WindowInfo {
        let mut raw = win(app, pid, 1, Some(1), (0, 0, 100, 100));
        raw["title"] = json!(title);
        WindowInfo::parse(&raw).expect("window parses")
    }

    #[test]
    fn application_frame_host_window_with_other_title_is_not_granted() {
        // Calc's launched pid also hosts a Photos window. The title is not calc, so no grant.
        let h = grant_backend(&["calc.exe"]);
        h.backend.record_launched_for_grant("calc.exe", 777);
        assert!(!h.backend.window_granted(&parsed_titled("ApplicationFrameHost.exe", "Photos", 777)));
        assert!(!h.backend.window_granted(&parsed_titled("ApplicationFrameHost.exe", "", 777)));
        assert!(!h.backend.window_granted(&parsed_titled(
            "ApplicationFrameHost.exe",
            "ApplicationFrameHost",
            777
        )));
    }

    #[test]
    fn application_frame_host_window_with_matching_title_is_granted() {
        let h = grant_backend(&["calc.exe"]);
        h.backend.record_launched_for_grant("calc.exe", 777);
        assert!(h.backend.window_granted(&parsed_titled("ApplicationFrameHost.exe", "Calculator", 777)));
        assert!(h.backend.window_granted(&parsed_titled("ApplicationFrameHost.exe", "calc", 777)));
    }

    #[test]
    fn packaged_alias_matching_is_case_insensitive() {
        let h = grant_backend(&["CALC.EXE"]);
        h.backend.record_launched_for_grant("Calc", 777);
        assert!(h.backend.window_granted(&parsed_titled("applicationframehost.exe", "calculator", 777)));
        assert!(h.backend.window_granted(&parsed_titled("APPLICATIONFRAMEHOST.EXE", "CALC", 777)));
        assert!(h.backend.window_granted(&parsed("calculatorapp", 777)));
    }

    #[test]
    fn exe_suffix_stripping_is_unchanged() {
        let grants = CuaTargetGrants::default();
        grants.replace(["Notepad".to_string()]);
        assert!(grants.allows("Notepad.exe"));
        assert!(grants.allows("notepad.EXE"));
        assert!(grants.allows("Notepad"));
        assert!(!grants.allows("Notepad.txt"));
        assert!(!grants.allows("NotepadX.exe"));
        assert!(!grants.allows("Notepad.exe.bak"));
        // A path grant matches the window app name by file stem, not another path.
        let path_grants = CuaTargetGrants::default();
        path_grants.replace([r"C:\Program Files\Google\Chrome\Application\chrome.exe".to_string()]);
        assert!(path_grants.allows("chrome"));
        assert!(path_grants.allows("chrome.exe"));
        assert!(path_grants.allows(r"C:\Program Files\Google\Chrome\Application\chrome.exe"));
        assert!(!path_grants.allows(r"C:\other\chrome.exe"));
        assert!(!path_grants.allows("chromium"));
    }

    #[test]
    fn hidden_open_app_does_not_adopt_a_preexisting_host_window() {
        // `calc.exe` launches as pid 4242, but the only ApplicationFrameHost window (pid 6060)
        // was already on the desktop before the launch. It must not become a calc target.
        let launcher = Arc::new(MockLauncher {
            launched: Mutex::new(Vec::new()),
            teardowns: AtomicUsize::new(0),
            terminated: Mutex::new(Vec::new()),
            refuse_terminate: false,
            launched_args: Mutex::new(Vec::new()),
            launch_pid: 4242,
        });
        let backend = hidden_backend(
            Arc::clone(&launcher),
            vec![win("ApplicationFrameHost", 6060, 8, Some(2), (0, 0, 10, 10))],
            Duration::from_millis(200),
        );
        backend.target_grants().replace(["calc.exe".to_string()]);
        let error = backend
            .helper_result("open_app", json!({"bundleId": "calc.exe"}))
            .expect_err("a pre-existing host window is not the launched app's window");
        assert!(error.contains("no window appeared"), "{error}");
        // The failed launch is terminated and no longer tracked.
        assert_eq!(*lock(&launcher.terminated), vec![4242]);
        assert!(!backend.launched_pids().contains(&4242));
        assert!(!backend.window_granted(&parsed("ApplicationFrameHost.exe", 6060)));
        assert!(!backend.window_granted(&parsed("notepad.exe", 9001)));
    }

    /// Mock with `list_windows` returning `windows`, `Notepad` active, and the given grants.
    /// Desktop scope is off. `ttl` sets the window-list cache lifetime.
    fn window_harness_with_ttl(windows: Vec<Value>, grants: &[&str], ttl: Duration) -> Harness {
        let windows = Value::Array(windows);
        let h = harness_with(move |name, args| match name {
            "list_windows" => Ok(ok(json!({"windows": windows.clone()}))),
            "list_apps" => Ok(ok(json!({"apps": [
                {"name": "Notepad", "pid": 10, "running": true, "active": true, "bundle_id": null}
            ]}))),
            _ => canned(name, args),
        });
        h.backend.target_grants().replace(grants.iter().map(|grant| grant.to_string()));
        Harness {
            backend: h.backend.with_desktop_scope(false).with_window_cache_ttl(ttl),
            calls: h.calls,
            cancels: h.cancels,
        }
    }

    fn window_harness(windows: Vec<Value>, grants: &[&str]) -> Harness {
        window_harness_with_ttl(windows, grants, Duration::ZERO)
    }

    fn input_calls(h: &Harness) -> Vec<(String, Value)> {
        let input_tools = ["click", "type_text", "press_key", "hotkey", "scroll", "drag"];
        h.calls().into_iter().filter(|(name, _)| input_tools.contains(&name.as_str())).collect()
    }

    /// The single input call (window lookups excluded), with its arguments.
    fn only_input(h: &Harness) -> (String, Value) {
        let calls = input_calls(h);
        assert_eq!(calls.len(), 1, "expected one input call, got {calls:?}");
        calls.into_iter().next().expect("one input call")
    }

    #[test]
    fn highest_z_index_window_is_the_click_target() {
        // z_index: higher = nearer the front. Notepad (z 9) sits above Calc (z 3).
        let h = window_harness(
            vec![
                win("Calc", 20, 2, Some(3), (0, 0, 400, 400)),
                win("Notepad", 10, 1, Some(9), (0, 0, 400, 400)),
            ],
            &["Calc", "Notepad"],
        );
        h.backend.helper_result("click", json!({"x": 50, "y": 60})).expect("click");
        let (name, args) = only_input(&h);
        assert_eq!(name, "click");
        assert_eq!(args["window_id"], 1, "{args}");
        assert_eq!(args["pid"], 10);
    }

    #[test]
    fn null_z_index_with_overlap_fails_closed() {
        let h = window_harness(
            vec![
                win("Calc", 20, 2, None, (0, 0, 400, 400)),
                win("Notepad", 10, 1, Some(9), (0, 0, 400, 400)),
            ],
            &["Calc", "Notepad"],
        );
        let err = h.backend.helper_result("click", json!({"x": 50, "y": 60})).expect_err("ambiguous");
        assert!(err.contains("unknown"), "{err}");
        assert!(input_calls(&h).is_empty());
    }

    #[test]
    fn null_z_index_without_overlap_is_a_valid_single_candidate() {
        let h = window_harness(vec![win("Notepad", 10, 1, None, (0, 0, 400, 400))], &["Notepad"]);
        h.backend.helper_result("click", json!({"x": 5, "y": 6})).expect("single window");
        assert_eq!(only_input(&h).1["window_id"], 1);
    }

    #[test]
    fn minimized_and_off_screen_windows_are_skipped() {
        let h = window_harness(
            vec![
                with_field(win("Calc", 20, 2, Some(50), (0, 0, 400, 400)), "minimized", json!(true)),
                with_field(win("Calc", 21, 3, Some(40), (0, 0, 400, 400)), "is_on_screen", json!(false)),
                win("Notepad", 10, 1, Some(1), (0, 0, 400, 400)),
            ],
            &["Calc", "Notepad"],
        );
        h.backend.helper_result("click", json!({"x": 50, "y": 60})).expect("click");
        assert_eq!(only_input(&h).1["window_id"], 1);
    }

    #[test]
    fn window_local_coordinates_handle_negative_screen_origins() {
        // A window left of and above the primary display: origin (-1920, -100).
        let h = window_harness(
            vec![win("Notepad", 10, 1, Some(1), (-1920, -100, 1920, 1080))],
            &["Notepad"],
        );
        h.backend.helper_result("click", json!({"x": -100, "y": 200})).expect("click");
        let (_, args) = only_input(&h);
        assert_eq!(args["x"], 1820, "{args}");
        assert_eq!(args["y"], 300, "{args}");
        assert_eq!(args["scope"], "window");
    }

    #[test]
    fn ungranted_topmost_window_blocks_and_never_clicks_through() {
        let h = window_harness(
            vec![
                win("Secret", 30, 3, Some(10), (0, 0, 400, 400)),
                win("Notepad", 10, 1, Some(5), (0, 0, 400, 400)),
            ],
            &["Notepad"],
        );
        let err = h.backend.helper_result("click", json!({"x": 50, "y": 60})).expect_err("blocked");
        assert!(err.contains("\"Secret\"") && err.contains("not granted"), "{err}");
        assert!(input_calls(&h).is_empty(), "no click-through to Notepad");
    }

    #[test]
    fn deny_list_refuses_protected_windows_even_when_granted() {
        let cases = [
            ("Poem", "the Poem host window"),
            ("Program Manager", "the desktop"),
            ("Shell_TrayWnd", "the taskbar"),
            ("Windows Security", "a Windows security prompt"),
        ];
        for (app, reason) in cases {
            let h = window_harness(vec![win(app, 40, 4, Some(9), (0, 0, 400, 400))], &[app]);
            let err = h.backend.helper_result("click", json!({"x": 5, "y": 6})).expect_err(app);
            assert!(err.contains(reason), "{app}: {err}");
            assert!(input_calls(&h).is_empty(), "{app} must not receive input");
        }
    }

    #[test]
    fn host_marker_matches_app_name_not_document_titles() {
        let mut document = win("Notepad", 10, 1, Some(9), (0, 0, 400, 400));
        document["title"] = json!("poem.txt - Notepad");
        let h = window_harness(vec![document], &["Notepad"]);
        h.backend.helper_result("click", json!({"x": 5, "y": 6})).expect("document titled poem is allowed");
        assert_eq!(only_input(&h).1["window_id"], 1);
    }

    #[test]
    fn empty_grant_list_fails_closed() {
        let h = window_harness(vec![win("Notepad", 10, 1, Some(1), (0, 0, 400, 400))], &[]);
        assert!(h.backend.helper_result("click", json!({"x": 5, "y": 6})).is_err());
        assert!(input_calls(&h).is_empty());
    }

    #[test]
    fn revoked_grant_takes_effect_on_the_next_call() {
        let h = window_harness(vec![win("Notepad", 10, 1, Some(1), (0, 0, 400, 400))], &["Notepad"]);
        h.backend.helper_result("click", json!({"x": 5, "y": 6})).expect("granted click");
        h.backend.target_grants().replace(Vec::<String>::new());
        assert!(h.backend.helper_result("click", json!({"x": 5, "y": 6})).is_err());
        assert_eq!(input_calls(&h).len(), 1, "only the granted click reached the driver");
    }

    #[test]
    fn grant_matching_is_case_insensitive() {
        let h = window_harness(vec![win("Notepad", 10, 1, Some(1), (0, 0, 400, 400))], &["NOTEPAD"]);
        h.backend.helper_result("click", json!({"x": 5, "y": 6})).expect("case-insensitive grant");
    }

    #[test]
    fn keyboard_uses_the_window_last_clicked_when_still_granted() {
        let h = window_harness(
            vec![
                win("Calc", 20, 2, Some(3), (500, 0, 400, 400)),
                win("Notepad", 10, 1, Some(9), (0, 0, 400, 400)),
            ],
            &["Calc", "Notepad"],
        );
        // Click lands in Calc only.
        h.backend.helper_result("click", json!({"x": 600, "y": 10})).expect("click calc");
        h.backend.helper_result("type", json!({"text": "hi"})).expect("type");
        let calls = h.calls();
        let typed = calls.iter().find(|(name, _)| name == "type_text").expect("typed").1.clone();
        assert_eq!(typed["window_id"], 2, "{typed}");
        assert_eq!(typed["pid"], 20);
    }

    #[test]
    fn keyboard_without_last_click_uses_active_apps_topmost_granted_window() {
        let h = window_harness(vec![win("Notepad", 10, 1, Some(1), (0, 0, 400, 400))], &["Notepad"]);
        h.backend.helper_result("key", json!({"keySequence": "return", "repeat": 1})).expect("key");
        let (name, args) = only_input(&h);
        assert_eq!(name, "press_key");
        assert_eq!(args["window_id"], 1, "{args}");
    }

    #[test]
    fn keyboard_with_no_target_errors() {
        // Active app Notepad has no visible window, and nothing was clicked.
        let h = window_harness(vec![win("Calc", 20, 2, Some(1), (0, 0, 400, 400))], &["Calc"]);
        let err = h.backend.helper_result("type", json!({"text": "hi"})).expect_err("no target");
        assert!(err.contains("no target window for keyboard input"), "{err}");
        assert!(input_calls(&h).is_empty());
    }

    #[test]
    fn drag_across_two_windows_is_refused() {
        let h = window_harness(
            vec![
                win("Notepad", 10, 1, Some(2), (0, 0, 100, 100)),
                win("Calc", 20, 2, Some(1), (200, 0, 100, 100)),
            ],
            &["Notepad", "Calc"],
        );
        let err = h
            .backend
            .helper_result("drag", json!({"from": {"x": 10, "y": 10}, "to": {"x": 210, "y": 10}}))
            .expect_err("cross-window drag");
        assert!(err.contains("same window"), "{err}");
        assert!(input_calls(&h).is_empty());
    }

    #[test]
    fn drag_within_one_granted_window_uses_local_coordinates() {
        let h = window_harness(vec![win("Notepad", 10, 1, Some(2), (100, 100, 400, 400))], &["Notepad"]);
        h.backend
            .helper_result("drag", json!({"from": {"x": 110, "y": 120}, "to": {"x": 150, "y": 160}}))
            .expect("drag");
        let (name, args) = only_input(&h);
        assert_eq!(name, "drag");
        assert_eq!((args["from_x"].clone(), args["from_y"].clone()), (json!(10), json!(20)));
        assert_eq!((args["to_x"].clone(), args["to_y"].clone()), (json!(50), json!(60)));
        assert_eq!(args["scope"], "window");
        assert_eq!(args["window_id"], 1);
    }

    #[test]
    fn scroll_targets_the_window_under_the_point() {
        let h = window_harness(vec![win("Notepad", 10, 1, Some(2), (100, 100, 400, 400))], &["Notepad"]);
        h.backend.helper_result("scroll", json!({"x": 110, "y": 120, "deltaY": 1})).expect("scroll");
        let (name, args) = only_input(&h);
        assert_eq!(name, "scroll");
        assert_eq!(args["x"], 10);
        assert_eq!(args["y"], 20);
        assert_eq!(args["window_id"], 1);
    }

    #[test]
    fn isolated_scroll_falls_back_to_background_keys_and_never_goes_foreground() {
        let h = pixel_harness(
            vec![win("Notepad", 10, 1, Some(2), (100, 100, 400, 400))],
            &["Notepad"],
            |name, _| match name {
                "scroll" => Err("Background delivery is not available for target window class 'Notepad' (mouse_scroll)".to_string()),
                other => canned(other, &json!({})),
            },
        );
        h.backend.helper_result("scroll", json!({"x": 110, "y": 120, "deltaY": -2})).expect("scroll falls back");
        let calls = h.calls();
        let keys: Vec<_> = calls.iter().filter(|(name, _)| name == "press_key").collect();
        assert_eq!(keys.len(), 6, "2 ticks * 3 presses: {calls:?}");
        assert!(keys.iter().all(|(_, args)| args["key"] == "down" && args["window_id"] == 1));
        assert!(
            calls.iter().all(|(_, args)| args.get("delivery_mode") != Some(&json!("foreground"))),
            "must never request foreground delivery: {calls:?}"
        );
        assert_never_foreground(&h);
    }

    #[test]
    fn drag_takes_a_fresh_window_capture_first_in_isolated_mode() {
        let h = pixel_harness(
            vec![win("Notepad", 10, 1, Some(2), (100, 100, 400, 400))],
            &["Notepad"],
            |name, args| canned(name, args),
        );
        h.backend
            .helper_result("drag", json!({"from": {"x": 110, "y": 120}, "to": {"x": 150, "y": 160}}))
            .expect("drag");
        let names: Vec<String> = h.calls().into_iter().map(|(name, _)| name).collect();
        let capture = names.iter().position(|n| n == "get_window_state").expect("captured");
        let drag = names.iter().position(|n| n == "drag").expect("dragged");
        assert!(capture < drag, "capture must precede drag: {names:?}");
    }

    fn isolated_pixel_harness() -> Harness {
        pixel_harness(
            vec![win("Notepad", 10, 1, Some(2), (100, 100, 400, 400))],
            &["Notepad"],
            |name, args| canned(name, args),
        )
    }

    fn only_calls(h: &Harness, name: &str) -> Vec<Value> {
        h.calls().into_iter().filter(|(n, _)| n == name).map(|(_, a)| a).collect()
    }

    #[test]
    fn isolated_mouse_move_sets_the_point_without_input_and_stays_in_granted_windows() {
        let h = isolated_pixel_harness();
        h.backend.helper_result("move_mouse", json!({"x": 150, "y": 160})).expect("move");
        assert!(input_calls(&h).is_empty(), "a move must not click or touch the driver: {:?}", h.calls());
        let cursor = h.backend.helper_result("cursor_position", json!({})).expect("cursor");
        assert_eq!((cursor["x"].clone(), cursor["y"].clone()), (json!(150), json!(160)));
        // Outside every granted window: refused, and the previous point is kept.
        let err = h.backend.helper_result("move_mouse", json!({"x": 9000, "y": 9000})).expect_err("outside");
        assert!(!err.is_empty());
        let cursor = h.backend.helper_result("cursor_position", json!({})).expect("cursor");
        assert_eq!(cursor["x"], json!(150));
    }

    #[test]
    fn isolated_mouse_down_up_without_movement_is_a_click_at_the_point() {
        let h = isolated_pixel_harness();
        h.backend.helper_result("move_mouse", json!({"x": 150, "y": 160})).expect("move");
        h.backend.helper_result("mouse_down", json!({})).expect("down");
        assert!(only_calls(&h, "click").is_empty(), "nothing is sent on the press");
        h.backend.helper_result("mouse_up", json!({})).expect("up");
        let clicks = only_calls(&h, "click");
        assert_eq!(clicks.len(), 1, "{:?}", h.calls());
        // The fixture captures 200x100 px of a 400x400 window, so local = window offset * (0.5, 0.25).
        assert_eq!((clicks[0]["x"].clone(), clicks[0]["y"].clone()), (json!(25), json!(15)));
        assert_eq!(clicks[0]["window_id"], 1);
        assert!(only_calls(&h, "drag").is_empty());
    }

    #[test]
    fn isolated_mouse_down_move_up_is_a_drag_between_the_two_points() {
        let h = isolated_pixel_harness();
        h.backend.helper_result("move_mouse", json!({"x": 110, "y": 120})).expect("move");
        h.backend.helper_result("mouse_down", json!({})).expect("down");
        h.backend.helper_result("move_mouse", json!({"x": 150, "y": 160})).expect("move 2");
        h.backend.helper_result("mouse_up", json!({})).expect("up");
        let drags = only_calls(&h, "drag");
        assert_eq!(drags.len(), 1, "{:?}", h.calls());
        assert_eq!((drags[0]["from_x"].clone(), drags[0]["from_y"].clone()), (json!(5), json!(5)));
        assert_eq!((drags[0]["to_x"].clone(), drags[0]["to_y"].clone()), (json!(25), json!(15)));
        assert!(only_calls(&h, "click").is_empty());
    }

    #[test]
    fn isolated_mouse_up_without_a_press_does_nothing_and_press_state_is_consumed() {
        let h = isolated_pixel_harness();
        h.backend.helper_result("move_mouse", json!({"x": 150, "y": 160})).expect("move");
        h.backend.helper_result("mouse_up", json!({})).expect("up with no press");
        assert!(input_calls(&h).is_empty());
        h.backend.helper_result("mouse_down", json!({})).expect("down");
        h.backend.helper_result("mouse_up", json!({})).expect("up");
        h.backend.helper_result("mouse_up", json!({})).expect("second up is a no-op");
        assert_eq!(only_calls(&h, "click").len(), 1, "one press makes exactly one click");
    }

    #[test]
    fn isolated_modifier_click_explains_why_instead_of_leaking_the_driver_error() {
        let h = pixel_harness(
            vec![win("Notepad", 10, 1, Some(2), (100, 100, 400, 400))],
            &["Notepad"],
            |name, args| match name {
                "click" => Err("click modifiers require delivery_mode:\"foreground\" on Windows".to_string()),
                _ => canned(name, args),
            },
        );
        let err = h
            .backend
            .helper_result("click", json!({"x": 150, "y": 160, "modifiers": ["shift"]}))
            .expect_err("modifier click");
        assert!(err.contains("not available in isolated mode"), "{err}");
        assert_never_foreground(&h);
    }

    #[test]
    fn window_list_is_cached_within_the_ttl() {
        let h = window_harness_with_ttl(
            vec![win("Notepad", 10, 1, Some(1), (0, 0, 400, 400))],
            &["Notepad"],
            Duration::from_secs(3600),
        );
        h.backend.helper_result("click", json!({"x": 5, "y": 6})).expect("first");
        h.backend.helper_result("click", json!({"x": 7, "y": 8})).expect("second");
        assert_eq!(count_calls(&h.calls, "list_windows"), 1);
    }

    #[test]
    fn desktop_scope_enabled_path_is_unchanged_and_skips_window_lookup() {
        let h = harness();
        h.backend.helper_result("click", json!({"x": 1, "y": 2})).expect("click");
        h.backend.helper_result("scroll", json!({"x": 1, "y": 2, "deltaY": 1})).expect("scroll");
        let calls = h.calls();
        assert_eq!(count_calls(&h.calls, "list_windows"), 0, "{calls:?}");
        assert!(calls.iter().all(|(_, args)| args["scope"] == "desktop"), "{calls:?}");
        assert_eq!(calls[0].1["x"], 1);
        assert_eq!(calls[0].1["y"], 2);
    }

    /// Live test against the real driver. Only read-only commands are called.
    #[test]
    #[ignore = "requires D:/poem/cua-target/release/cua-driver.exe; read-only calls only"]
    fn live_read_only_commands_against_real_cua_driver() {
        let exe = PathBuf::from("D:/poem/cua-target/release/cua-driver.exe");
        assert!(exe.is_file(), "missing {}", exe.display());
        let backend = CuaDriverBackend::new(exe);

        let health = backend.health_check().expect("handshake and tools/list");
        assert!(health.missing_tools.is_empty(), "{health:?}");
        assert!(health.ready, "{health:?}");

        let shot = backend
            .helper_result("screenshot", json!({}))
            .expect("screenshot");
        assert!(shot["base64"].as_str().is_some_and(|data| !data.is_empty()));
        assert!(shot["displayWidth"].as_f64().is_some_and(|width| width > 0.0));

        let display = backend.helper_result("get_display_size", json!({})).expect("display size");
        assert!(display["width"].as_f64().is_some_and(|width| width > 0.0));

        let running = backend.helper_result("list_running_apps", json!({})).expect("running apps");
        assert!(running.is_array());

        let permissions = backend.helper_result("check_permissions", json!({})).expect("permissions");
        assert!(permissions.get("accessibility").is_some());

        let cursor = backend.helper_result("cursor_position", json!({})).expect("cursor");
        assert!(cursor["x"].is_number() && cursor["y"].is_number());

        // Clipboard may hold non-text data; either outcome is acceptable here.
        let _ = backend.helper_result("read_clipboard", json!({}));
    }

    // --- explicit windowId + pid verification ---

    fn with_desktop_scope_on(h: Harness) -> Harness {
        Harness {
            backend: h.backend.with_desktop_scope(true),
            calls: h.calls,
            cancels: h.cancels,
        }
    }

    #[test]
    fn explicit_target_for_ungranted_app_is_refused_without_input() {
        let h = window_harness(
            vec![win("Secret", 30, 3, Some(1), (0, 0, 400, 400))],
            &["Notepad"],
        );
        let err = h
            .backend
            .helper_result("click", json!({"x": 5, "y": 6, "windowId": 3, "pid": 30}))
            .expect_err("ungranted explicit target");
        assert!(err.contains("not granted"), "{err}");
        assert!(input_calls(&h).is_empty());
    }

    #[test]
    fn explicit_target_for_granted_app_uses_window_scope_and_local_coords_unchanged() {
        let h = window_harness(vec![win("Notepad", 10, 1, Some(1), (100, 100, 400, 400))], &["Notepad"]);
        h.backend
            .helper_result("click", json!({"x": 110, "y": 120, "windowId": 1, "pid": 10}))
            .expect("granted explicit click");
        let (name, args) = only_input(&h);
        assert_eq!(name, "click");
        assert_eq!(args["scope"], "window");
        assert_eq!(args["window_id"], 1);
        assert_eq!(args["pid"], 10);
        // Explicit coordinates are already window-local and pass through unchanged.
        assert_eq!(args["x"], 110);
        assert_eq!(args["y"], 120);
    }

    #[test]
    fn explicit_target_not_in_list_windows_is_refused_when_desktop_scope_off() {
        let h = window_harness(vec![win("Notepad", 10, 1, Some(1), (0, 0, 400, 400))], &["Notepad"]);
        let err = h
            .backend
            .helper_result("click", json!({"x": 5, "y": 6, "windowId": 77, "pid": 77}))
            .expect_err("unlisted explicit target");
        assert!(err.contains("not a visible window"), "{err}");
        assert!(input_calls(&h).is_empty());
    }

    #[test]
    fn explicit_target_on_host_or_taskbar_is_refused_even_with_grants() {
        let h = window_harness(
            vec![
                win("Poem", 40, 4, Some(9), (0, 0, 400, 400)),
                with_field(win("explorer", 50, 5, Some(8), (0, 900, 1920, 40)), "title", json!("")),
            ],
            &["Poem", "explorer"],
        );
        let host = h
            .backend
            .helper_result("click", json!({"x": 5, "y": 6, "windowId": 4, "pid": 40}))
            .expect_err("host window");
        assert!(host.contains("the Poem host window"), "{host}");
        let taskbar = h
            .backend
            .helper_result("click", json!({"x": 5, "y": 6, "windowId": 5, "pid": 50}))
            .expect_err("taskbar window");
        assert!(taskbar.contains("the Windows shell"), "{taskbar}");
        assert!(input_calls(&h).is_empty());
    }

    #[test]
    fn explicit_target_with_desktop_scope_passes_unlisted_but_blocks_listed_protected() {
        let h = with_desktop_scope_on(window_harness(
            vec![
                win("Poem", 40, 4, Some(9), (0, 0, 400, 400)),
                win("Notepad", 10, 1, Some(1), (0, 0, 400, 400)),
            ],
            &["Notepad"],
        ));
        // Unlisted window: desktop scope allows it, unchanged behaviour.
        h.backend
            .helper_result("click", json!({"x": 5, "y": 6, "windowId": 77, "pid": 77}))
            .expect("unlisted explicit target passes through with desktop scope");
        // Listed protected window: still refused.
        let err = h
            .backend
            .helper_result("click", json!({"x": 5, "y": 6, "windowId": 4, "pid": 40}))
            .expect_err("protected listed window");
        assert!(err.contains("the Poem host window"), "{err}");
        let calls = input_calls(&h);
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].1["window_id"], 77);
    }

    #[test]
    fn drag_with_explicit_target_to_ungranted_app_is_refused_without_input() {
        let h = window_harness(vec![win("Secret", 30, 3, Some(1), (0, 0, 400, 400))], &["Notepad"]);
        let err = h
            .backend
            .helper_result(
                "drag",
                json!({"from": {"x": 1, "y": 2}, "to": {"x": 3, "y": 4}, "windowId": 3, "pid": 30}),
            )
            .expect_err("ungranted drag target");
        assert!(err.contains("not granted"), "{err}");
        assert!(input_calls(&h).is_empty());
    }

    #[test]
    fn revocation_between_calls_blocks_the_explicit_target() {
        let h = window_harness(vec![win("Notepad", 10, 1, Some(1), (0, 0, 400, 400))], &["Notepad"]);
        h.backend
            .helper_result("click", json!({"x": 5, "y": 6, "windowId": 1, "pid": 10}))
            .expect("granted explicit click");
        h.backend.target_grants().replace(Vec::<String>::new());
        assert!(h
            .backend
            .helper_result("click", json!({"x": 5, "y": 6, "windowId": 1, "pid": 10}))
            .is_err());
        assert_eq!(input_calls(&h).len(), 1, "only the pre-revocation click reached the driver");
    }

    #[test]
    fn explorer_with_empty_title_is_protected_but_folder_window_is_targetable() {
        let shell = with_field(win("explorer", 50, 5, Some(1), (0, 900, 1920, 40)), "title", json!(""));
        let program_manager = with_field(
            win("explorer", 51, 6, Some(1), (0, 0, 1920, 1080)),
            "title",
            json!("Program Manager"),
        );
        assert_eq!(
            protected_window_reason(&WindowInfo::parse(&shell).expect("parse"), &[]),
            Some("the Windows shell (taskbar or desktop)")
        );
        assert!(protected_window_reason(&WindowInfo::parse(&program_manager).expect("parse"), &[]).is_some());

        let folder = with_field(
            win("explorer", 60, 7, Some(1), (100, 100, 800, 600)),
            "title",
            json!("Downloads"),
        );
        let h = window_harness(vec![folder], &["explorer"]);
        h.backend
            .helper_result("click", json!({"x": 110, "y": 120, "windowId": 7, "pid": 60}))
            .expect("granted File Explorer folder is targetable");
        assert_eq!(only_input(&h).1["window_id"], 7);
    }

    // --- virtual-screen mode ---

    fn solid(width: u32, height: u32, rgb: [u8; 3]) -> RgbImage {
        RgbImage::from_pixel(width, height, Rgb(rgb))
    }

    fn png_bytes(image: &RgbImage) -> Vec<u8> {
        let mut buffer = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut buffer), image::ImageFormat::Png)
            .expect("png encode");
        buffer
    }

    fn pixel(image: &RgbImage, x: u32, y: u32) -> [u8; 3] {
        image.get_pixel(x, y).0
    }

    fn near(actual: [u8; 3], expected: [u8; 3], tolerance: i32) -> bool {
        actual
            .iter()
            .zip(expected)
            .all(|(a, e)| (i32::from(*a) - i32::from(e)).abs() <= tolerance)
    }

    /// Mock with `list_windows` returning `windows`, `get_window_state` answering with the PNG
    /// from `capture(window_id)`, and the given grants. Virtual-screen mode is on, desktop scope off.
    fn virtual_harness<F>(windows: Vec<Value>, grants: &[&str], capture: F) -> Harness
    where
        F: Fn(u64) -> Result<RgbImage, String> + Send + Sync + 'static,
    {
        let windows = Value::Array(windows);
        let h = harness_with(move |name, args| match name {
            "list_windows" => Ok(ok(json!({"windows": windows.clone()}))),
            "get_window_state" => {
                let id = args["window_id"].as_u64().unwrap_or(0);
                let image = capture(id)?;
                Ok(CuaToolResult {
                    structured: json!({}),
                    content: vec![json!({
                        "type": "image",
                        "data": BASE64_STANDARD.encode(png_bytes(&image)),
                        "mimeType": "image/png"
                    })],
                })
            }
            _ => canned(name, args),
        });
        h.backend.target_grants().replace(grants.iter().map(|grant| grant.to_string()));
        Harness {
            backend: h
                .backend
                .with_desktop_scope(false)
                .with_virtual_screen(true)
                .with_window_cache_ttl(Duration::ZERO),
            calls: h.calls,
            cancels: h.cancels,
        }
    }

    /// Calls `get_window_state` for these window ids, in order.
    fn window_state_ids(h: &Harness) -> Vec<u64> {
        h.calls()
            .into_iter()
            .filter(|(name, _)| name == "get_window_state")
            .map(|(_, args)| args["window_id"].as_u64().unwrap_or(0))
            .collect()
    }

    /// Decodes the JPEG in a screenshot output (exact pixels need quality 100).
    fn decode_output(value: &Value) -> RgbImage {
        let bytes = BASE64_STANDARD
            .decode(value["base64"].as_str().expect("base64"))
            .expect("base64 decodes");
        image::load_from_memory(&bytes).expect("jpeg decodes").to_rgb8()
    }

    /// Virtual-screen mock for cursor tests: the driver's own `get_cursor_position` answers
    /// with the hidden desktop's (meaningless) point, which must never reach the model.
    fn isolated_cursor_harness() -> Harness {
        virtual_harness(
            vec![win("Notepad", 10, 1, Some(1), (100, 50, 200, 100))],
            &["Notepad"],
            |_| Ok(solid(200, 100, [200, 0, 0])),
        )
    }

    #[test]
    fn isolated_cursor_without_a_screenshot_is_an_error_not_the_driver_point() {
        let h = isolated_cursor_harness();
        let error = h.backend.helper_result("cursor_position", json!({})).expect_err("no composite yet");
        assert!(error.contains("take a screenshot first"), "{error}");
        assert!(
            raw_named(&h, "get_cursor_position").is_empty(),
            "the hidden desktop's cursor must not be reported"
        );
    }

    #[test]
    fn isolated_cursor_after_screenshot_with_no_click_is_composite_center() {
        let h = isolated_cursor_harness();
        h.backend.helper_result("screenshot", json!({"jpegQuality": 1.0})).expect("screenshot");
        let value = h.backend.helper_result("cursor_position", json!({})).expect("cursor");
        // Composite is 200x100 at origin (100, 50): the center is logical (200, 100).
        assert_eq!(value["x"], json!(200));
        assert_eq!(value["y"], json!(100));
        assert_eq!(value["coordinateSpace"], "logical_points");
        assert_eq!(value["note"], ISOLATED_CURSOR_NOTE);
        assert!(raw_named(&h, "get_cursor_position").is_empty());
    }

    #[test]
    fn isolated_cursor_after_click_is_the_last_acted_point_in_logical_points() {
        let h = isolated_cursor_harness();
        h.backend.helper_result("screenshot", json!({"jpegQuality": 1.0})).expect("screenshot");
        h.backend.helper_result("click", json!({"x": 130, "y": 70})).expect("click");
        let value = h.backend.helper_result("cursor_position", json!({})).expect("cursor");
        assert_eq!(value["x"], json!(130));
        assert_eq!(value["y"], json!(70));
        assert_eq!(value["coordinateSpace"], "logical_points");
        assert_eq!(value["note"], ISOLATED_CURSOR_NOTE);
    }

    #[test]
    fn non_virtual_cursor_still_reads_the_driver_point() {
        let h = harness();
        let value = h.backend.helper_result("cursor_position", json!({})).expect("cursor");
        assert_eq!(value, json!({"x": 100, "y": 200}));
        assert_eq!(h.only_call().0, "get_cursor_position");
    }

    #[test]
    fn virtual_single_window_composite_has_window_size_and_origin() {
        let h = virtual_harness(
            vec![win("Notepad", 10, 1, Some(1), (100, 50, 200, 100))],
            &["Notepad"],
            |_| Ok(solid(200, 100, [200, 0, 0])),
        );
        let value = h
            .backend
            .helper_result("screenshot", json!({"jpegQuality": 1.0}))
            .expect("screenshot");
        assert_eq!(value["mimeType"], "image/jpeg");
        assert_eq!(value["width"], json!(200));
        assert_eq!(value["height"], json!(100));
        assert_eq!(value["displayWidth"], json!(200));
        assert_eq!(value["displayHeight"], json!(100));
        assert_eq!(value["originX"], json!(100));
        assert_eq!(value["originY"], json!(50));
        assert_eq!(value["displayId"], json!(1));
        assert_eq!(window_state_ids(&h), vec![1]);
        let composite = h.backend.virtual_composite((None, None)).expect("composite");
        assert_eq!(pixel(&composite.image, 10, 10), [200, 0, 0]);
    }

    #[test]
    fn virtual_overlapping_windows_paint_higher_z_on_top() {
        let capture = |id: u64| Ok(if id == 1 { solid(100, 100, [255, 0, 0]) } else { solid(100, 100, [0, 0, 255]) });
        let front_b = virtual_harness(
            vec![
                win("A", 10, 1, Some(1), (0, 0, 100, 100)),
                win("B", 11, 2, Some(2), (50, 50, 100, 100)),
            ],
            &["A", "B"],
            capture,
        );
        let composite = front_b.backend.virtual_composite((None, None)).expect("composite");
        assert_eq!(pixel(&composite.image, 75, 75), [0, 0, 255], "B (z 2) is on top");
        assert_eq!(pixel(&composite.image, 10, 10), [255, 0, 0]);

        let front_a = virtual_harness(
            vec![
                win("A", 10, 1, Some(3), (0, 0, 100, 100)),
                win("B", 11, 2, Some(2), (50, 50, 100, 100)),
            ],
            &["A", "B"],
            capture,
        );
        let composite = front_a.backend.virtual_composite((None, None)).expect("composite");
        assert_eq!(pixel(&composite.image, 75, 75), [255, 0, 0], "A (z 3) is on top");
    }

    #[test]
    fn virtual_null_z_paints_first_and_equal_nulls_keep_list_order() {
        let capture = |id: u64| Ok(if id == 1 { solid(100, 100, [255, 0, 0]) } else { solid(100, 100, [0, 0, 255]) });
        // A has unknown order and B is z 5: B is on top regardless of list order.
        let known = virtual_harness(
            vec![
                win("A", 10, 1, None, (0, 0, 100, 100)),
                win("B", 11, 2, Some(5), (50, 50, 100, 100)),
            ],
            &["A", "B"],
            capture,
        );
        let composite = known.backend.virtual_composite((None, None)).expect("composite");
        assert_eq!(pixel(&composite.image, 75, 75), [0, 0, 255]);

        // Both unknown: the later window in list order is painted last (on top).
        let both_null = virtual_harness(
            vec![
                win("B", 11, 2, None, (50, 50, 100, 100)),
                win("A", 10, 1, None, (0, 0, 100, 100)),
            ],
            &["A", "B"],
            capture,
        );
        let composite = both_null.backend.virtual_composite((None, None)).expect("composite");
        assert_eq!(pixel(&composite.image, 75, 75), [255, 0, 0]);
    }

    #[test]
    fn virtual_ungranted_window_is_flat_gray_and_never_captured() {
        let h = virtual_harness(
            vec![
                win("A", 10, 1, Some(1), (0, 0, 100, 100)),
                win("Secret", 11, 2, Some(2), (100, 0, 100, 100)),
            ],
            &["A"],
            |_| Ok(solid(100, 100, [0, 255, 0])),
        );
        let composite = h.backend.virtual_composite((None, None)).expect("composite");
        for y in 0..100 {
            for x in 100..200 {
                assert_eq!(pixel(&composite.image, x, y), VIRTUAL_GRAY_WINDOW, "leaked at ({x},{y})");
            }
        }
        assert_eq!(window_state_ids(&h), vec![1], "ungranted window must not be captured");
    }

    #[test]
    fn virtual_protected_window_is_omitted_even_when_granted() {
        let h = virtual_harness(
            vec![
                win("A", 10, 1, Some(1), (0, 0, 100, 100)),
                win("Poem", 20, 3, Some(2), (0, 0, 100, 100)),
            ],
            &["A", "Poem"],
            |id| Ok(if id == 1 { solid(100, 100, [0, 255, 0]) } else { solid(100, 100, [255, 0, 0]) }),
        );
        let composite = h.backend.virtual_composite((None, None)).expect("composite");
        // The protected window sits above A (z 2) but is omitted, so A's green shows through.
        assert_eq!(pixel(&composite.image, 50, 50), [0, 255, 0]);
        assert_eq!(window_state_ids(&h), vec![1], "protected window must not be captured");
    }

    #[test]
    fn virtual_minimized_and_off_screen_windows_are_skipped() {
        let minimized = with_field(win("Min", 12, 4, Some(1), (0, 0, 100, 100)), "minimized", json!(true));
        let off = with_field(win("Off", 13, 5, Some(2), (0, 0, 100, 100)), "is_on_screen", json!(false));
        let h = virtual_harness(
            vec![minimized, off, win("A", 10, 1, Some(3), (300, 300, 50, 40))],
            &["Min", "Off", "A"],
            |_| Ok(solid(50, 40, [9, 9, 9])),
        );
        let value = h.backend.helper_result("screenshot", json!({})).expect("screenshot");
        assert_eq!((value["width"].clone(), value["height"].clone()), (json!(50), json!(40)));
        assert_eq!((value["originX"].clone(), value["originY"].clone()), (json!(300), json!(300)));
        assert_eq!(window_state_ids(&h), vec![1]);
    }

    #[test]
    fn virtual_dpi_resize_maps_capture_to_bounds_and_remembers_scale() {
        // Bounds 200x100, but the capture is 300x150 (scale 1.5 per axis).
        let h = virtual_harness(
            vec![win("A", 10, 1, Some(1), (0, 0, 200, 100))],
            &["A"],
            |_| Ok(solid(300, 150, [0, 128, 0])),
        );
        let value = h.backend.helper_result("screenshot", json!({"jpegQuality": 1.0})).expect("screenshot");
        assert_eq!((value["width"].clone(), value["height"].clone()), (json!(200), json!(100)));
        assert_eq!((value["displayWidth"].clone(), value["displayHeight"].clone()), (json!(200), json!(100)));
        let composite = h.backend.virtual_composite((None, None)).expect("composite");
        assert_eq!(composite.image.dimensions(), (200, 100));
        assert!(near(pixel(&composite.image, 100, 50), [0, 128, 0], 6));
        assert_eq!(h.backend.capture_scale(&WindowInfo::parse(&win("A", 10, 1, Some(1), (0, 0, 200, 100))).expect("parse")), (1.5, 1.5));
    }

    #[test]
    fn virtual_empty_desktop_is_a_1280x720_background_canvas() {
        let h = virtual_harness(vec![], &[], |_| Ok(solid(1, 1, [0, 0, 0])));
        let value = h.backend.helper_result("screenshot", json!({})).expect("screenshot");
        assert_eq!((value["width"].clone(), value["height"].clone()), (json!(1280), json!(720)));
        assert_eq!((value["originX"].clone(), value["originY"].clone()), (json!(0), json!(0)));
        let image = decode_output(&value);
        assert!(near(pixel(&image, 600, 300), VIRTUAL_BACKGROUND, 6));
        assert!(h.backend.last_warning().is_none());
    }

    #[test]
    fn virtual_downscale_keeps_display_size_and_scales_image() {
        let h = virtual_harness(
            vec![win("A", 10, 1, Some(1), (100, 100, 800, 400))],
            &["A"],
            |_| Ok(solid(800, 400, [1, 2, 3])),
        );
        let value = h
            .backend
            .helper_result("screenshot", json!({"targetWidth": 400, "targetHeight": 400}))
            .expect("screenshot");
        assert_eq!((value["width"].clone(), value["height"].clone()), (json!(400), json!(200)));
        assert_eq!((value["displayWidth"].clone(), value["displayHeight"].clone()), (json!(800), json!(400)));
        assert_eq!((value["originX"].clone(), value["originY"].clone()), (json!(100), json!(100)));
    }

    #[test]
    fn virtual_one_failing_window_is_gray_and_warns_without_failing() {
        let h = virtual_harness(
            vec![
                win("A", 10, 1, Some(1), (0, 0, 100, 100)),
                win("B", 11, 2, Some(2), (100, 0, 100, 100)),
            ],
            &["A", "B"],
            |id| if id == 2 { Err("window gone".to_string()) } else { Ok(solid(100, 100, [0, 255, 0])) },
        );
        let value = h.backend.helper_result("screenshot", json!({"jpegQuality": 1.0})).expect("screenshot still succeeds");
        assert_eq!(value["width"], json!(200));
        let image = decode_output(&value);
        assert!(near(pixel(&image, 150, 50), VIRTUAL_GRAY_WINDOW, 6));
        assert!(near(pixel(&image, 50, 50), [0, 255, 0], 6));
        let warning = h.backend.last_warning().expect("warning recorded");
        assert!(warning.contains("B") && warning.contains("window gone"), "{warning}");
    }

    #[test]
    fn virtual_zoom_crops_the_last_composite_region() {
        let h = virtual_harness(
            vec![win("A", 10, 1, Some(1), (0, 0, 200, 200))],
            &["A"],
            |_| {
                let mut image = solid(200, 200, [0, 0, 255]);
                for y in 50..100 {
                    for x in 50..100 {
                        image.put_pixel(x, y, Rgb([255, 255, 0]));
                    }
                }
                Ok(image)
            },
        );
        h.backend.helper_result("screenshot", json!({})).expect("screenshot");
        let value = h
            .backend
            .helper_result(
                "zoom",
                json!({"x": 50, "y": 50, "width": 50, "height": 50, "targetWidth": 100, "targetHeight": 100, "jpegQuality": 1.0}),
            )
            .expect("zoom");
        assert_eq!((value["width"].clone(), value["height"].clone()), (json!(100), json!(100)));
        let image = decode_output(&value);
        assert!(near(pixel(&image, 50, 50), [255, 255, 0], 12), "{:?}", pixel(&image, 50, 50));
    }

    #[test]
    fn virtual_zoom_without_prior_screenshot_is_an_error() {
        let h = virtual_harness(vec![win("A", 10, 1, Some(1), (0, 0, 10, 10))], &["A"], |_| Ok(solid(10, 10, [1, 1, 1])));
        let err = h
            .backend
            .helper_result("zoom", json!({"x": 0, "y": 0, "width": 5, "height": 5}))
            .expect_err("zoom needs a screenshot");
        assert!(err.contains("prior screenshot"), "{err}");
    }

    /// Production bridge mapping (`computer_use::scale_computer_use_coordinate`) applied to a
    /// screenshot output, using the snapshot fields the bridge reads.
    fn bridge_map(snapshot: &Value, (x, y): (f64, f64)) -> (f64, f64) {
        let f = |key: &str| snapshot[key].as_f64().expect(key);
        let shot = crate::computer_use::ComputerUseScreenshotSnapshot {
            width: f("width"),
            height: f("height"),
            display_width: f("displayWidth"),
            display_height: f("displayHeight"),
            origin_x: f("originX"),
            origin_y: f("originY"),
            display_id: Some(PRIMARY_DISPLAY_ID),
        };
        let display = crate::computer_use::ComputerUseDisplayGeometry {
            display_id: Some(PRIMARY_DISPLAY_ID),
            name: None,
            width: f("displayWidth"),
            height: f("displayHeight"),
            scale_factor: 1.0,
            origin_x: f("originX"),
            origin_y: f("originY"),
        };
        let mapped = crate::computer_use::scale_computer_use_coordinate(
            crate::computer_use::ComputerUseCoordinate { x, y },
            &display,
            Some(&shot),
        );
        (mapped.x, mapped.y)
    }

    #[test]
    fn virtual_screen_env_enables_only_for_exact_one() {
        assert!(virtual_screen_from_env_value(Some("1")));
        assert!(virtual_screen_from_env_value(Some(" 1 ")));
        assert!(!virtual_screen_from_env_value(Some("true")));
        assert!(!virtual_screen_from_env_value(Some("0")));
        assert!(!virtual_screen_from_env_value(None));
    }

    #[test]
    fn coordinate_round_trip_at_scale_one_and_one_and_a_half_with_negative_origin() {
        // Scale 1.0: window at (-200, -100), 400x300.
        let scale_one = virtual_harness(
            vec![win("A", 10, 1, Some(1), (-200, -100, 400, 300))],
            &["A"],
            |_| Ok(solid(400, 300, [5, 5, 5])),
        );
        let value = scale_one.backend.helper_result("screenshot", json!({})).expect("screenshot");
        assert_eq!((value["originX"].clone(), value["originY"].clone()), (json!(-200), json!(-100)));
        // Model point (100, 50) maps to screen (-100, -50), which maps to window-local (100, 50).
        let screen = bridge_map(&value, (100.0, 50.0));
        assert_eq!(screen, (-100.0, -50.0));
        let window = WindowInfo::parse(&win("A", 10, 1, Some(1), (-200, -100, 400, 300))).expect("parse");
        let scale = scale_one.backend.capture_scale(&window);
        assert_eq!(screen_to_window_local((screen.0 as i64, screen.1 as i64), &window, scale), (100, 50));

        // Scale 1.5: bounds 200x100 at (-50, 20), capture 300x150.
        let scale_15 = virtual_harness(
            vec![win("B", 11, 2, Some(1), (-50, 20, 200, 100))],
            &["B"],
            |_| Ok(solid(300, 150, [5, 5, 5])),
        );
        scale_15.backend.helper_result("screenshot", json!({})).expect("screenshot");
        let window = WindowInfo::parse(&win("B", 11, 2, Some(1), (-50, 20, 200, 100))).expect("parse");
        let scale = scale_15.backend.capture_scale(&window);
        assert_eq!(scale, (1.5, 1.5));
        // Screen point (-50 + 40, 20 + 30) is window-local (40, 30) in bounds px, i.e. (60, 45)
        // in the 300x150 capture.
        assert_eq!(screen_to_window_local((-10, 50), &window, scale), (60, 45));
    }

    #[test]
    fn screen_to_window_local_defaults_to_identity_scale_and_handles_negative_origin() {
        let window = WindowInfo::parse(&win("A", 10, 1, Some(1), (-1920, -100, 1920, 1080))).expect("parse");
        assert_eq!(screen_to_window_local((-100, 200), &window, (1.0, 1.0)), (1820, 300));
        assert_eq!(screen_to_window_local((-100, 200), &window, (1.5, 1.5)), (2730, 450));
    }

    // --- screenshot mode (text view for APIs without image support) ---

    /// Notepad at (100,50) 200x100 with two elements; `get_window_state` answers the tree call
    /// with elements and the pixel call with a PNG, like the real driver.
    fn text_mode_harness(mode: ScreenshotMode) -> Harness {
        let h = harness_with(|name, args| match name {
            "list_windows" => Ok(ok(json!({"windows": [win("Notepad", 10, 1, Some(1), (100, 50, 200, 100))]}))),
            "get_window_state" if args["include_screenshot"] == json!(false) => Ok(ok(json!({
                "elements": [
                    {"element_index": 3, "role": "Button", "label": "Save", "enabled": true,
                     "actions": ["invoke"], "frame": {"x": 110, "y": 60, "w": 40, "h": 20}},
                    {"element_index": 4, "role": "Edit", "label": "Text", "value": "hello\nworld",
                     "frame": {"x": 100, "y": 90, "w": 200, "h": 60}},
                    {"element_index": 5, "role": "Pane", "frame": {"x": 0, "y": 0, "w": 10, "h": 10}},
                    {"element_index": 6, "role": "Button", "label": "Gone", "actions": ["invoke"],
                     "frame": {"x": 5000, "y": 5000, "w": 10, "h": 10}}
                ]
            }))),
            "get_window_state" => Ok(CuaToolResult {
                structured: json!({}),
                content: vec![json!({
                    "type": "image",
                    "data": BASE64_STANDARD.encode(png_bytes(&solid(200, 100, [200, 0, 0]))),
                    "mimeType": "image/png"
                })],
            }),
            _ => canned(name, args),
        });
        h.backend.target_grants().replace(["Notepad".to_string()]);
        Harness {
            backend: h
                .backend
                .with_desktop_scope(false)
                .with_virtual_screen(true)
                .with_screenshot_mode(mode)
                .with_window_cache_ttl(Duration::ZERO),
            calls: h.calls,
            cancels: h.cancels,
        }
    }

    #[test]
    fn screenshot_mode_parses_known_values_only() {
        assert_eq!(ScreenshotMode::parse(" Text "), Some(ScreenshotMode::Text));
        assert_eq!(ScreenshotMode::parse("image"), Some(ScreenshotMode::Image));
        assert_eq!(ScreenshotMode::parse("BOTH"), Some(ScreenshotMode::Both));
        assert_eq!(ScreenshotMode::parse("png"), None);
        assert_eq!(ScreenshotMode::default(), ScreenshotMode::Image);
    }

    #[test]
    fn text_mode_returns_elements_in_screenshot_pixels_and_no_image() {
        let h = text_mode_harness(ScreenshotMode::Text);
        let value = h.backend.helper_result("screenshot", json!({})).expect("screenshot");
        assert!(value.get("base64").is_none(), "text mode must not return an image: {value}");
        assert!(value.get("mimeType").is_none());
        let text = value["text"].as_str().expect("text");
        // Save: centre (130,70) screen px; canvas origin is (100,50) -> (30, 20) image px.
        assert!(text.contains("[3] Button \"Save\" at (30, 20)"), "{text}");
        assert!(text.contains("[4] Edit \"Text\" value=\"hello world\" at (100, 70)"), "{text}");
        assert!(!text.contains("[5]"), "unnamed, non-actionable elements are skipped: {text}");
        assert!(!text.contains("Gone"), "elements outside the image are skipped: {text}");
        assert!(text.contains("1 more elements omitted"), "{text}");
        assert!(text.contains("window_id=1"), "{text}");
        // Geometry still comes back so the runtime can scale clicks.
        assert_eq!(value["width"], 200);
        assert_eq!(value["originX"], 100);
        let image_calls = raw_named(&h, "get_window_state")
            .iter()
            .filter(|args| args["include_screenshot"] != json!(false))
            .count();
        assert_eq!(image_calls, 1, "the composite still captures once to learn each window's scale");
    }

    #[test]
    fn both_mode_returns_image_and_text() {
        let h = text_mode_harness(ScreenshotMode::Both);
        let value = h.backend.helper_result("screenshot", json!({})).expect("screenshot");
        assert!(value["base64"].as_str().is_some_and(|data| !data.is_empty()));
        assert!(value["text"].as_str().is_some_and(|text| text.contains("\"Save\"")));
    }

    #[test]
    fn image_mode_adds_no_text_and_makes_no_tree_calls() {
        let h = text_mode_harness(ScreenshotMode::Image);
        let value = h.backend.helper_result("screenshot", json!({})).expect("screenshot");
        assert!(value.get("text").is_none());
        assert!(
            !raw_named(&h, "get_window_state")
                .iter()
                .any(|args| args["include_accessibility_tree"] == json!(true)),
            "image mode must not walk the UIA tree"
        );
    }

    #[test]
    fn internal_image_only_screenshots_skip_the_element_list() {
        let h = text_mode_harness(ScreenshotMode::Both);
        let value = h
            .backend
            .helper_result("screenshot", json!({"imageOnly": true}))
            .expect("screenshot");
        assert!(value.get("text").is_none());
        assert!(value.get("base64").is_some());
    }

    #[test]
    fn text_mode_reports_an_unreadable_tree_instead_of_failing() {
        let h = harness_with(|name, args| match name {
            "list_windows" => Ok(ok(json!({"windows": [win("Notepad", 10, 1, Some(1), (0, 0, 200, 100))]}))),
            "get_window_state" if args["include_screenshot"] == json!(false) => Err("uia walk failed".to_string()),
            "get_window_state" => Ok(CuaToolResult {
                structured: json!({}),
                content: vec![json!({
                    "type": "image",
                    "data": BASE64_STANDARD.encode(png_bytes(&solid(200, 100, [0, 0, 0]))),
                    "mimeType": "image/png"
                })],
            }),
            _ => canned(name, args),
        });
        h.backend.target_grants().replace(["Notepad".to_string()]);
        let backend = h
            .backend
            .with_desktop_scope(false)
            .with_virtual_screen(true)
            .with_screenshot_mode(ScreenshotMode::Text)
            .with_window_cache_ttl(Duration::ZERO);
        let value = backend.helper_result("screenshot", json!({})).expect("screenshot");
        let text = value["text"].as_str().expect("text");
        assert!(text.contains("UI tree unavailable: uia walk failed"), "{text}");
    }

    #[test]
    fn zoom_is_refused_in_text_mode() {
        let h = text_mode_harness(ScreenshotMode::Text);
        h.backend.helper_result("screenshot", json!({})).expect("screenshot");
        let error = h
            .backend
            .helper_result("zoom", json!({"x": 0, "y": 0, "width": 10, "height": 10}))
            .expect_err("zoom");
        assert!(error.contains("text screenshot mode"), "{error}");
    }

    #[test]
    fn clean_label_flattens_control_characters_and_truncates() {
        assert_eq!(clean_label("a\nb\t c", 10), "a b c");
        assert_eq!(clean_label("abcdef", 3), "abc...");
        assert_eq!(clean_label("   ", 5), "");
    }

    #[cfg(windows)]
    mod cdp_routing_tests {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/cdp_routing_tests.rs"));
    }
}

#[cfg(test)]
mod open_url_launch_tests {
    use super::*;

    #[test]
    fn url_is_the_last_browser_argument_after_every_flag() {
        let mut args = browser_launch_args(BrowserFamily::Chromium, r"C:\tmp\p1");
        args.push("https://www.douyin.com/search/x".to_string());
        assert_eq!(args.last().unwrap(), "https://www.douyin.com/search/x");
        assert!(args[..args.len() - 1].iter().all(|a| a.starts_with("--")));
    }
}

