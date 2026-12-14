//! Computer Use MCP 兼容入口。
//!
//! 本模块复刻旧 TypeScript `--computer-use-mcp` 子进程入口的协议外壳：
//! 能通过 stdio 响应 MCP initialize/tools/list/tools/call。
//! 默认 Rust 入口保持 fail-closed，因此工具调用按旧 vendor stub 语义返回 not-wired
//! 错误。测试和宿主可注入 `ComputerUseRuntime`，或通过显式环境变量启用
//! `ComputerUsePythonBridgeProvider`，将同一 JSON-RPC tools/call 路径接到真实
//! desktop/provider runtime。

use crate::computer_use_cua::{CuaDriverBackend, CuaHealth, resolve_cua_driver_exe};
use crate::server_requests::{OutboundMessage, ServerRequestHub};
use crate::jsonrpc::{McpJsonRpcId, McpJsonRpcMessage, McpJsonRpcWireRequest, McpJsonRpcWireResponse};
use base64::Engine as _;
use crate::host_shim::{t, t_with_params};
use crate::host_shim::{OutboundAuditChannel, OutboundAuditEvent, record_outbound_audit};
use crate::host_shim::{ControlledProcessExecutor, ControlledProcessRequest, ShellCancellationToken};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs::{OpenOptions, remove_file};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

struct RecoveringMutex<T>(std::sync::Mutex<T>);

impl<T> RecoveringMutex<T> {
    fn new(value: T) -> Self {
        Self(std::sync::Mutex::new(value))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, T> {
        match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                tracing::error!("recovering poisoned Computer Use runtime state lock");
                poisoned.into_inner()
            }
        }
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for RecoveringMutex<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("RecoveringMutex")
            .field(&*self.lock())
            .finish()
    }
}

/// Computer Use MCP server 名称。
pub const COMPUTER_USE_MCP_SERVER_NAME: &str = "computer-use";
/// Computer Use MCP server 版本。
const COMPUTER_USE_MCP_SERVER_VERSION: &str = "0.1.3";
const MIN_SCREENSHOT_BYTES: usize = 1024;
const COMPUTER_USE_IMAGE_PX_PER_TOKEN: u32 = 28;
const COMPUTER_USE_MAX_TARGET_PX: u32 = 1568;
const COMPUTER_USE_MAX_TARGET_TOKENS: u32 = 1568;
const COMPUTER_USE_SCREENSHOT_JPEG_QUALITY: f64 = 0.75;
const COMPUTER_USE_HELPER_TIMEOUT: Duration = Duration::from_secs(30);
/// A permission command waits for a person to answer a dialog, so it gets far longer than a
/// helper call. The dialog is only ever a deny on timeout, never a grant.
const COMPUTER_USE_PERMISSION_TIMEOUT: Duration = Duration::from_secs(180);
const COMPUTER_USE_HEALTH_TIMEOUT: Duration = Duration::from_secs(5);
/// 未绑定 session context 时的旧版错误文案。
pub const COMPUTER_USE_NOT_WIRED_MESSAGE: &str = "This computer-use server instance is not wired to a session. Per-session app permissions are not available on this code path.";
/// 显式启用 Python bridge 时的 Python 可执行文件环境变量。
pub const COMPUTER_USE_PYTHON_ENV: &str = "POEMAI_COMPUTER_USE_PYTHON";
/// 显式启用 Python bridge 时的 helper 脚本环境变量。
pub const COMPUTER_USE_HELPER_ENV: &str = "POEMAI_COMPUTER_USE_HELPER";
/// 可选：Computer Use 全局 lock 文件路径。
pub const COMPUTER_USE_LOCK_PATH_ENV: &str = "POEMAI_COMPUTER_USE_LOCK_PATH";
/// 可选：Rust host 自身 bundle id，prepareForAction fallback 会避免隐藏它。
pub const COMPUTER_USE_HOST_BUNDLE_ID_ENV: &str = "POEMAI_COMPUTER_USE_HOST_BUNDLE_ID";
/// 可选：permission payload 中 autoUnhideEnabled 的显式覆盖。
pub const COMPUTER_USE_AUTO_UNHIDE_ENV: &str = "POEMAI_COMPUTER_USE_AUTO_UNHIDE";
/// 可选：用户设置中拒绝 Computer Use 访问的 bundle ids。
pub const COMPUTER_USE_USER_DENIED_BUNDLE_IDS_ENV: &str =
    "POEMAI_COMPUTER_USE_USER_DENIED_BUNDLE_IDS";
/// 可选：teach overlay step command，JSON 字符串数组，stdin 接收 step payload。
pub const COMPUTER_USE_TEACH_STEP_COMMAND_ENV: &str = "POEMAI_COMPUTER_USE_TEACH_STEP_COMMAND";
/// 可选：teach overlay working command，JSON 字符串数组，stdin 接收 working payload。
pub const COMPUTER_USE_TEACH_WORKING_COMMAND_ENV: &str =
    "POEMAI_COMPUTER_USE_TEACH_WORKING_COMMAND";
/// 可选：permission approval command，JSON 字符串数组，stdin 收请求，stdout 回 grants。
pub const COMPUTER_USE_PERMISSION_COMMAND_ENV: &str = "POEMAI_COMPUTER_USE_PERMISSION_COMMAND";
/// 可选：permission helper script 路径。
pub const COMPUTER_USE_PERMISSION_SCRIPT_ENV: &str = "POEMAI_COMPUTER_USE_PERMISSION_SCRIPT";
/// 可选：显式允许内置 computer-use server 使用桌面级 scope（值为 `1` 时生效）。
pub const COMPUTER_USE_ALLOW_DESKTOP_SCOPE_ENV: &str = "POEMAI_COMPUTER_USE_ALLOW_DESKTOP_SCOPE";

/// 隔离模式环境变量（由 `computer_use_builtin_mcp_server_config` 从配置写入，不从父进程复制）。
pub const COMPUTER_USE_ISOLATION_ENV: &str = "POEMAI_COMPUTER_USE_ISOLATION";

/// 截图返回内容：`image`、`text`（仅控件列表，供不支持图片的 API）或 `both`（默认）。
pub const COMPUTER_USE_SCREENSHOT_MODE_ENV: &str = "POEMAI_COMPUTER_USE_SCREENSHOT_MODE";

/// 私有虚拟桌面开关；`hidden-desktop` 隔离模式下设为 `1`。
pub const COMPUTER_USE_VIRTUAL_SCREEN_ENV: &str = "POEMAI_COMPUTER_USE_VIRTUAL_SCREEN";

/// 决定内置 server 是否使用虚拟屏截图（只合成已授权窗口，不走整桌面路径）。
///
/// 显式设置的 `POEMAI_COMPUTER_USE_VIRTUAL_SCREEN` 为 `0` 或 `1` 时优先；其它取值视为未设置。
/// 未设置时，`hidden-desktop` 与 `window` 两种已知隔离模式都使用虚拟屏；未知隔离模式不使用。
pub fn virtual_screen_enabled(isolation: &str, explicit: Option<&str>) -> bool {
    match explicit.map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => matches!(isolation, "hidden-desktop" | "window"),
    }
}

/// 内置 computer-use 的稳定授权命令标识：不含可执行文件路径，换安装位置或构建产物不会让授权失效。
pub const COMPUTER_USE_BUILTIN_CONSENT_COMMAND: &str = "builtin:computer-use";

/// Computer Use runtime capabilities。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComputerUseRuntimeCapabilities {
    /// Teach mode 工具是否可用。
    pub teach_mode: bool,
    /// 已知应用名称，用于 request_access 描述提示。
    pub installed_apps: Vec<String>,
    /// 是否已经接入真实 desktop provider。
    pub desktop_provider: bool,
    /// 截图是否会隐藏/过滤非 allowlist app。
    pub screenshot_filtering: bool,
    /// 截图不返回图片（API 不支持图片时的纯文本模式）；此时不提供 zoom。
    pub screenshot_image_disabled: bool,
    /// 当前 desktop provider 报告的 OS 权限，用于模型可见工具目录分层。
    pub os_permissions: ComputerUseOsPermissions,
}

/// Desktop provider 平台。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ComputerUsePlatform {
    /// macOS / darwin。
    Darwin,
    /// Windows。
    Win32,
    /// 其他平台；安全快捷键 gate 采用 darwin/win32 blocklist 并集。
    #[default]
    Other,
}

/// Computer Use 应用权限 tier。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ComputerUseAppTier {
    /// 只允许出现在截图里，不允许输入。
    Read,
    /// 允许普通左键/滚动/移动鼠标，不允许键盘、右键、中键、带修饰键点击。
    Click,
    /// 允许完整鼠标和键盘输入。
    #[default]
    Full,
}

impl ComputerUseAppTier {
    pub const fn as_str(self) -> &'static str {
        match self {
            ComputerUseAppTier::Read => "read",
            ComputerUseAppTier::Click => "click",
            ComputerUseAppTier::Full => "full",
        }
    }

    fn from_str(value: &str) -> Self {
        match value {
            "read" => ComputerUseAppTier::Read,
            "click" => ComputerUseAppTier::Click,
            _ => ComputerUseAppTier::Full,
        }
    }
}

/// Computer Use 像素坐标。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ComputerUseCoordinate {
    /// X 坐标。
    pub x: f64,
    /// Y 坐标。
    pub y: f64,
}

/// Desktop 显示器几何信息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComputerUseDisplayGeometry {
    /// 显示器 id。
    pub display_id: Option<i64>,
    /// 显示器名称。
    pub name: Option<String>,
    /// 逻辑宽度。
    pub width: f64,
    /// 逻辑高度。
    pub height: f64,
    /// 缩放因子。
    pub scale_factor: f64,
    /// 虚拟桌面 X 原点。
    pub origin_x: f64,
    /// 虚拟桌面 Y 原点。
    pub origin_y: f64,
}

impl Default for ComputerUseDisplayGeometry {
    fn default() -> Self {
        Self {
            display_id: None,
            name: None,
            width: 1.0,
            height: 1.0,
            scale_factor: 1.0,
            origin_x: 0.0,
            origin_y: 0.0,
        }
    }
}

/// 最近截图的尺寸和捕获显示器快照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComputerUseScreenshotSnapshot {
    /// 截图图像宽度，单位为图像像素。
    pub width: f64,
    /// 截图图像高度，单位为图像像素。
    pub height: f64,
    /// 捕获显示器逻辑宽度。
    pub display_width: f64,
    /// 捕获显示器逻辑高度。
    pub display_height: f64,
    /// 捕获时显示器 X 原点。
    pub origin_x: f64,
    /// 捕获时显示器 Y 原点。
    pub origin_y: f64,
    /// 捕获显示器 id。
    pub display_id: Option<i64>,
}

impl ComputerUseScreenshotSnapshot {
    fn is_valid(&self) -> bool {
        self.width > 0.0
            && self.height > 0.0
            && self.display_width > 0.0
            && self.display_height > 0.0
    }
}

/// 单项 Desktop OS 权限状态。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputerUseOsPermissionState {
    /// Provider 未实现、查询失败或系统没有返回可信状态。
    #[default]
    Unknown,
    /// 系统明确拒绝。
    Denied,
    /// 系统明确授权。
    Granted,
}

impl ComputerUseOsPermissionState {
    fn from_reported_bool(value: Option<bool>) -> Self {
        match value {
            Some(true) => Self::Granted,
            Some(false) => Self::Denied,
            None => Self::Unknown,
        }
    }

    /// 返回稳定的审计和协议标签。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Denied => "denied",
            Self::Granted => "granted",
        }
    }

    /// 仅明确授权时返回 true。
    pub const fn is_granted(self) -> bool {
        matches!(self, Self::Granted)
    }
}

/// Desktop OS 权限状态。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputerUseOsPermissions {
    /// macOS Accessibility。
    pub accessibility: ComputerUseOsPermissionState,
    /// macOS Screen Recording。
    pub screen_recording: ComputerUseOsPermissionState,
}

impl ComputerUseOsPermissions {
    /// 两项权限均被系统明确授权时才允许桌面操作。
    pub const fn all_granted(self) -> bool {
        self.accessibility.is_granted() && self.screen_recording.is_granted()
    }

    fn audit_detail(self) -> String {
        format!(
            "accessibility={};screen_recording={}",
            self.accessibility.as_str(),
            self.screen_recording.as_str()
        )
    }
}

/// 全局 Computer Use lock 状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputerUseLockState {
    /// 当前持有者；None 表示未持有。
    pub holder: Option<String>,
    /// 当前 session 是否为持有者。
    pub is_self: bool,
}

/// 点击目标像素新鲜度校验结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputerUsePixelStalenessResult {
    /// true 表示可以继续点击。
    pub valid: bool,
    /// true 表示冷启动、provider 未接入或技术错误导致跳过校验。
    pub skipped: bool,
    /// valid=false 时返回给模型的提示。
    pub warning: Option<String>,
}

impl ComputerUsePixelStalenessResult {
    fn skipped_valid() -> Self {
        Self {
            valid: true,
            skipped: true,
            warning: None,
        }
    }
}

/// teach overlay 返回的用户决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComputerUseTeachDecision {
    /// 用户点击 Next，继续执行该步骤动作。
    Next,
    /// 用户点击 Exit，结束 teach mode。
    Exit,
}

/// request_access 授权开关。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputerUseGrantFlags {
    /// 允许读取剪贴板。
    pub clipboard_read: bool,
    /// 允许写入剪贴板。
    pub clipboard_write: bool,
    /// 允许系统级快捷键。
    pub system_key_combos: bool,
}

/// 文本输入传输层选项。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ComputerUseTypeOptions {
    /// 是否通过剪贴板粘贴通道输入文本。
    pub via_clipboard: bool,
}

/// 单个 session 内已授权应用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputerUseAppGrant {
    /// 应用显示名。
    pub display_name: String,
    /// bundle id / app id。
    pub bundle_id: String,
    /// 权限 tier，沿用旧 TS full/click/read 语义。
    pub tier: String,
}

/// 已安装桌面应用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerUseInstalledApp {
    /// 应用显示名。
    pub display_name: String,
    /// bundle id / app id。
    pub bundle_id: String,
    /// 可选应用路径。
    pub path: Option<String>,
    /// 可选图标 data URL。
    pub icon_data_url: Option<String>,
}

/// Desktop 上检测到的应用窗口。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputerUseDetectedApp {
    /// 应用显示名。
    pub display_name: String,
    /// bundle id / app id。
    pub bundle_id: String,
}

/// 授权后应用窗口所在显示器。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerUseWindowLocation {
    /// 应用显示名。
    pub display_name: String,
    /// bundle id / app id。
    pub bundle_id: String,
    /// 显示器信息。
    pub displays: Vec<ComputerUseWindowDisplay>,
}

/// 单个窗口显示器条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerUseWindowDisplay {
    /// 显示器 id。
    pub id: i64,
    /// 显示器标签。
    pub label: Option<String>,
    /// 是否主显示器。
    pub is_primary: Option<bool>,
}

/// 输入动作类别，对齐旧 TS `CuActionKind`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComputerUseActionKind {
    /// 只移动鼠标位置。
    MousePosition,
    /// 普通鼠标动作，click-tier 足够。
    Mouse,
    /// 鼠标动作但可能等价键盘/粘贴，必须 full。
    MouseFull,
    /// 键盘动作，必须 full。
    Keyboard,
}

/// request_access / request_teach_access 参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputerUseAccessRequest {
    /// 请求的应用名或 id。
    pub apps: Vec<String>,
    /// 展示给用户的理由。
    pub reason: String,
    /// 授权开关。
    pub flags: ComputerUseGrantFlags,
    /// 是否为 teach mode 授权。
    pub teach_mode: bool,
    /// 解析后需要 permission dialog 展示的 app。
    pub apps_for_dialog: Vec<ComputerUseResolvedAppRequest>,
    /// 已经授权、应跳过 dialog 直接合并的 app。
    pub skip_dialog_grants: Vec<ComputerUseAppGrant>,
    /// 被内置 policy 拒绝的 app。
    pub policy_denied: Vec<ComputerUseAccessDeniedApp>,
    /// 被用户设置拒绝的 app。
    pub user_denied: Vec<ComputerUseAccessDeniedApp>,
    /// 已安装应用解析器确认不存在的 app。
    pub not_installed: Vec<ComputerUseAccessDeniedApp>,
    /// 将在 action 前隐藏的 app 预览。
    pub will_hide: Vec<ComputerUseDetectedApp>,
    /// 是否会 turn-end 自动恢复隐藏 app。
    pub auto_unhide_enabled: Option<bool>,
    /// 已授权 app 的窗口显示器位置。
    pub window_locations: Vec<ComputerUseWindowLocation>,
    /// 当前 runtime 对截图过滤能力的描述，旧 TS 响应中为 screenshotFiltering。
    pub screenshot_filtering: String,
}

impl ComputerUseAccessRequest {
    fn parsed(
        apps: Vec<String>,
        reason: String,
        flags: ComputerUseGrantFlags,
        teach_mode: bool,
    ) -> Self {
        Self {
            apps,
            reason,
            flags,
            teach_mode,
            apps_for_dialog: Vec::new(),
            skip_dialog_grants: Vec::new(),
            policy_denied: Vec::new(),
            user_denied: Vec::new(),
            not_installed: Vec::new(),
            will_hide: Vec::new(),
            auto_unhide_enabled: None,
            window_locations: Vec::new(),
            screenshot_filtering: "none".to_string(),
        }
    }
}

/// request_access 中单个解析后的 app 请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerUseResolvedAppRequest {
    /// 模型原始请求名。
    pub requested_name: String,
    /// 解析到的已安装应用；None 表示 not_installed。
    pub resolved: Option<ComputerUseInstalledApp>,
    /// 是否 shell-access sentinel。
    pub is_sentinel: bool,
    /// 是否已经授权，dialog 应跳过。
    pub already_granted: bool,
    /// 建议权限 tier。
    pub proposed_tier: String,
}

/// request_access 自动拒绝 app。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerUseAccessDeniedApp {
    /// 模型原始请求名。
    pub requested_name: String,
    /// 展示名。
    pub display_name: String,
    /// bundle id / app id。
    pub bundle_id: Option<String>,
    /// 拒绝原因。
    pub reason: String,
}

const BROWSER_BUNDLE_IDS: &[&str] = &[
    "com.apple.Safari",
    "com.apple.SafariTechnologyPreview",
    "com.google.Chrome",
    "com.google.Chrome.beta",
    "com.google.Chrome.dev",
    "com.google.Chrome.canary",
    "com.microsoft.edgemac",
    "com.microsoft.edgemac.Beta",
    "com.microsoft.edgemac.Dev",
    "com.microsoft.edgemac.Canary",
    "org.mozilla.firefox",
    "org.mozilla.firefoxdeveloperedition",
    "org.mozilla.nightly",
    "org.chromium.Chromium",
    "com.brave.Browser",
    "com.brave.Browser.beta",
    "com.brave.Browser.nightly",
    "com.operasoftware.Opera",
    "com.operasoftware.OperaGX",
    "com.operasoftware.OperaDeveloper",
    "com.vivaldi.Vivaldi",
    "company.thebrowser.Browser",
    "company.thebrowser.dia",
    "org.torproject.torbrowser",
    "com.duckduckgo.macos.browser",
    "ru.yandex.desktop.yandex-browser",
    "ai.perplexity.comet",
    "com.sigmaos.sigmaos.macos",
    "com.kagi.kagimacOS",
];

const TERMINAL_BUNDLE_IDS: &[&str] = &[
    "com.apple.Terminal",
    "com.googlecode.iterm2",
    "dev.warp.Warp-Stable",
    "dev.warp.Warp-Beta",
    "com.github.wez.wezterm",
    "org.alacritty",
    "io.alacritty",
    "net.kovidgoyal.kitty",
    "co.zeit.hyper",
    "com.mitchellh.ghostty",
    "org.tabby",
    "com.termius-dmg.mac",
    "com.microsoft.VSCode",
    "com.microsoft.VSCodeInsiders",
    "com.vscodium",
    "com.todesktop.230313mzl4w4u92",
    "com.exafunction.windsurf",
    "dev.zed.Zed",
    "dev.zed.Zed-Preview",
    "com.jetbrains.intellij",
    "com.jetbrains.intellij.ce",
    "com.jetbrains.pycharm",
    "com.jetbrains.pycharm.ce",
    "com.jetbrains.WebStorm",
    "com.jetbrains.CLion",
    "com.jetbrains.goland",
    "com.jetbrains.rubymine",
    "com.jetbrains.PhpStorm",
    "com.jetbrains.datagrip",
    "com.jetbrains.rider",
    "com.jetbrains.AppCode",
    "com.jetbrains.rustrover",
    "com.jetbrains.fleet",
    "com.google.android.studio",
    "com.axosoft.gitkraken",
    "com.sublimetext.4",
    "com.sublimetext.3",
    "org.vim.MacVim",
    "com.neovim.neovim",
    "org.gnu.Emacs",
    "com.apple.dt.Xcode",
    "org.eclipse.platform.ide",
    "org.netbeans.ide",
    "com.microsoft.visual-studio",
    "com.apple.ScriptEditor2",
    "com.apple.Automator",
    "com.apple.shortcuts",
];

const TRADING_BUNDLE_IDS: &[&str] = &[
    "com.webull.desktop.v1",
    "com.webull.trade.mac.v1",
    "com.tastytrade.desktop",
    "com.tradingview.tradingviewapp.desktop",
    "com.fidelity.activetrader",
    "com.fmr.activetrader",
    "com.install4j.5889-6375-8446-2021",
    "com.binance.BinanceDesktop",
    "com.electron.exodus",
    "org.pythonmac.unspecified.Electrum",
    "com.ledger.live",
    "io.trezor.TrezorSuite",
];

const POLICY_DENIED_BUNDLE_IDS: &[&str] = &[
    "com.apple.TV",
    "com.apple.Music",
    "com.apple.iBooksX",
    "com.apple.podcasts",
    "com.spotify.client",
    "com.amazon.music",
    "com.tidal.desktop",
    "com.deezer.deezer-desktop",
    "com.pandora.desktop",
    "com.electron.pocket-casts",
    "au.com.shiftyjelly.PocketCasts",
    "tv.plex.desktop",
    "tv.plex.htpc",
    "tv.plex.plexamp",
    "com.amazon.aiv.AIVApp",
    "net.kovidgoyal.calibre",
    "com.amazon.Kindle",
    "com.amazon.Lassen",
    "com.kobo.desktop.Kobo",
];

const BROWSER_NAME_SUBSTRINGS: &[&str] = &[
    "safari",
    "chrome",
    "firefox",
    "microsoft edge",
    "brave",
    "opera",
    "vivaldi",
    "chromium",
    "arc browser",
    "tor browser",
    "duckduckgo",
    "yandex",
    "orion browser",
    "comet",
    "sigmaos",
    "dia browser",
];

const TERMINAL_NAME_SUBSTRINGS: &[&str] = &[
    "terminal",
    "iterm",
    "wezterm",
    "alacritty",
    "kitty",
    "ghostty",
    "tabby",
    "termius",
    "script editor",
    "automator",
    "powershell",
    "cmd.exe",
    "command prompt",
    "git bash",
    "conemu",
    "cmder",
    "visual studio code",
    "visual studio",
    "vscode",
    "vs code",
    "vscodium",
    "cursor",
    "windsurf",
    "intellij",
    "pycharm",
    "webstorm",
    "clion",
    "goland",
    "rubymine",
    "phpstorm",
    "datagrip",
    "rider",
    "appcode",
    "rustrover",
    "fleet",
    "android studio",
    "sublime text",
    "macvim",
    "neovim",
    "emacs",
    "xcode",
    "eclipse",
    "netbeans",
];

const TRADING_NAME_SUBSTRINGS: &[&str] = &[
    "bloomberg",
    "ameritrade",
    "thinkorswim",
    "schwab",
    "fidelity",
    "e*trade",
    "interactive brokers",
    "trader workstation",
    "tradestation",
    "webull",
    "robinhood",
    "tastytrade",
    "ninjatrader",
    "tradingview",
    "moomoo",
    "tradezero",
    "prorealtime",
    "plus500",
    "saxotrader",
    "oanda",
    "metatrader",
    "forex.com",
    "avaoptions",
    "ctrader",
    "jforex",
    "iq option",
    "olymp trade",
    "binomo",
    "pocket option",
    "raceoption",
    "expertoption",
    "quotex",
    "naga",
    "morgan stanley",
    "ubs neo",
    "eikon",
    "coinbase",
    "kraken",
    "binance",
    "okx",
    "bybit",
    "phemex",
    "stormgain",
    "crypto.com",
    "electrum",
    "ledger live",
    "trezor",
    "guarda",
    "atomic wallet",
    "bitpay",
    "bisq",
    "koinly",
    "cointracker",
    "blockfi",
    "stripe cli",
    "decentraland",
    "axie infinity",
    "gods unchained",
];

const POLICY_DENIED_NAME_SUBSTRINGS: &[&str] = &[
    "netflix",
    "disney+",
    "hulu",
    "prime video",
    "apple tv",
    "peacock",
    "paramount+",
    "tubi",
    "crunchyroll",
    "vudu",
    "kindle",
    "apple books",
    "kobo",
    "play books",
    "calibre",
    "libby",
    "readium",
    "audible",
    "libro.fm",
    "speechify",
    "spotify",
    "apple music",
    "amazon music",
    "youtube music",
    "tidal",
    "deezer",
    "pandora",
    "pocket casts",
    "naver",
    "reddit",
    "sony music",
    "vegas pro",
    "pitchfork",
    "economist",
    "nytimes",
];

/// teach mode 单步请求。
#[derive(Debug, Clone, PartialEq)]
pub struct ComputerUseTeachStep {
    /// tooltip 正文。
    pub explanation: String,
    /// 用户点击 Next 后会发生什么。
    pub next_preview: String,
    /// tooltip anchor。
    pub anchor: Option<ComputerUseCoordinate>,
    /// 点击 Next 后执行的动作。
    pub actions: Vec<ComputerUseAction>,
}

/// Computer Use 可执行动作。
#[derive(Debug, Clone, PartialEq)]
pub enum ComputerUseAction {
    Screenshot {
        save_to_disk: bool,
    },
    Zoom {
        region: [i64; 4],
        save_to_disk: bool,
    },
    Click {
        button: ComputerUseMouseButton,
        count: u8,
        coordinate: ComputerUseCoordinate,
        modifiers: Option<String>,
    },
    Type {
        text: String,
    },
    Key {
        text: String,
        repeat: u32,
    },
    Scroll {
        coordinate: ComputerUseCoordinate,
        direction: ComputerUseScrollDirection,
        amount: u32,
    },
    Drag {
        start_coordinate: Option<ComputerUseCoordinate>,
        coordinate: ComputerUseCoordinate,
    },
    MouseMove {
        coordinate: ComputerUseCoordinate,
    },
    OpenApplication {
        app: String,
        /// Optional http(s) URL opened by a browser app at launch.
        url: Option<String>,
    },
    SwitchDisplay {
        display: String,
    },
    ListGrantedApplications,
    ReadClipboard,
    WriteClipboard {
        text: String,
    },
    Wait {
        duration_seconds: f64,
    },
    CursorPosition,
    HoldKey {
        text: String,
        duration_seconds: f64,
    },
    LeftMouseDown,
    LeftMouseUp,
    Batch {
        actions: Vec<ComputerUseAction>,
    },
    TeachStep(ComputerUseTeachStep),
    TeachBatch {
        steps: Vec<ComputerUseTeachStep>,
    },
}

/// 鼠标按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComputerUseMouseButton {
    Left,
    Right,
    Middle,
}

/// 滚动方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComputerUseScrollDirection {
    Up,
    Down,
    Left,
    Right,
}

/// 结构化工具请求。
#[derive(Debug, Clone, PartialEq)]
pub enum ComputerUseToolRequest {
    Access(ComputerUseAccessRequest),
    Action(ComputerUseAction),
}

/// Desktop 截图/显示 provider contract。
pub trait ComputerUseScreenshotProvider {
    /// 截图。
    fn screenshot(&self, save_to_disk: bool) -> ComputerUseToolCallOutput;

    /// 放大最近截图区域。
    fn zoom(&self, region: [i64; 4], save_to_disk: bool) -> ComputerUseToolCallOutput;

    /// 切换显示器。
    fn switch_display(&self, display: &str) -> ComputerUseToolCallOutput;
}

/// Desktop 鼠标/键盘 provider contract。
pub trait ComputerUseInputProvider {
    /// 鼠标点击。
    fn click(
        &self,
        button: ComputerUseMouseButton,
        count: u8,
        coordinate: ComputerUseCoordinate,
        modifiers: Option<&str>,
    ) -> ComputerUseToolCallOutput;

    /// 输入文本。
    fn type_text(&self, text: &str) -> ComputerUseToolCallOutput;

    /// 带传输层选项的文本输入；默认保持旧 provider 兼容。
    fn type_text_with_options(
        &self,
        text: &str,
        _options: ComputerUseTypeOptions,
    ) -> ComputerUseToolCallOutput {
        self.type_text(text)
    }

    /// 按键。
    fn key(&self, text: &str, repeat: u32) -> ComputerUseToolCallOutput;

    /// 滚动。
    fn scroll(
        &self,
        coordinate: ComputerUseCoordinate,
        direction: ComputerUseScrollDirection,
        amount: u32,
    ) -> ComputerUseToolCallOutput;

    /// 拖拽。
    fn drag(
        &self,
        start_coordinate: Option<ComputerUseCoordinate>,
        coordinate: ComputerUseCoordinate,
    ) -> ComputerUseToolCallOutput;

    /// 移动鼠标。
    fn mouse_move(&self, coordinate: ComputerUseCoordinate) -> ComputerUseToolCallOutput;

    /// 当前光标位置。
    fn cursor_position(&self) -> ComputerUseToolCallOutput;

    /// 按住按键。
    fn hold_key(&self, text: &str, duration_seconds: f64) -> ComputerUseToolCallOutput;

    /// 鼠标左键按下。
    fn left_mouse_down(&self) -> ComputerUseToolCallOutput;

    /// 鼠标左键抬起。
    fn left_mouse_up(&self) -> ComputerUseToolCallOutput;
}

/// Desktop 应用 provider contract。
pub trait ComputerUseApplicationProvider {
    /// 打开或前置应用。
    fn open_application(&self, app: &str, url: Option<&str>) -> ComputerUseToolCallOutput;
}

/// Desktop 剪贴板 provider contract。
pub trait ComputerUseClipboardProvider {
    /// 读取剪贴板。
    fn read_clipboard(&self) -> ComputerUseToolCallOutput;

    /// 写入剪贴板。
    fn write_clipboard(&self, text: &str) -> ComputerUseToolCallOutput;
}

/// Computer Use 工具调用输出。
#[derive(Debug, Clone, PartialEq)]
pub struct ComputerUseToolCallOutput {
    /// MCP content 数组。
    pub content: Vec<Value>,
    /// 是否为工具错误。
    pub is_error: bool,
    /// `_meta` 内容。
    pub meta: serde_json::Map<String, Value>,
}

impl ComputerUseToolCallOutput {
    /// 构造文本输出。
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![json!({"type": "text", "text": text.into()})],
            is_error: false,
            meta: serde_json::Map::new(),
        }
    }

    /// 构造错误文本输出。
    pub fn error_text(text: impl Into<String>, status: impl Into<String>, tool_name: &str) -> Self {
        let mut meta = serde_json::Map::new();
        meta.insert(
            "poemai/computerUseStatus".to_string(),
            Value::String(status.into()),
        );
        meta.insert(
            "poemai/toolName".to_string(),
            Value::String(tool_name.to_string()),
        );
        Self {
            content: vec![json!({"type": "text", "text": text.into()})],
            is_error: true,
            meta,
        }
    }

    fn into_mcp_result(mut self) -> Value {
        // 图像同时落盘并在 `_meta` 给出路径，供客户端显示虚拟桌面画面；不影响原有 content。
        if let Some(dir) = crate::screenshot_store::root() {
            let files = crate::screenshot_store::files_for_content(&dir, &self.content);
            if !files.is_empty() {
                self.meta
                    .insert(crate::screenshot_store::META_KEY.to_string(), Value::Array(files));
            }
        }
        json!({
            "content": self.content,
            "isError": self.is_error,
            "_meta": self.meta,
        })
    }
}

/// Computer Use MCP runtime。
///
/// 真实宿主应在这里实现截图、鼠标、键盘、per-session app permission 与 teach mode。
/// 默认 runtime fail-closed，不执行任何桌面动作。
pub trait ComputerUseRuntime: Sync {
    /// 返回 runtime capabilities。
    fn capabilities(&self) -> ComputerUseRuntimeCapabilities {
        ComputerUseRuntimeCapabilities::default()
    }

    /// 调用工具。
    fn call_tool(&self, name: &str, arguments: &Value) -> ComputerUseToolCallOutput;

    /// 完成一轮工具调用后的清理。默认 runtime 没有状态，no-op。
    fn finish_turn(&self) -> Result<(), String> {
        Ok(())
    }

    /// Cancels external helper processes currently owned by this runtime.
    fn cancel_pending_processes(&self) {}

    fn begin_tool_request(&self, _request_id: &McpJsonRpcId) -> Result<(), String> {
        Ok(())
    }

    fn cancel_tool_request(&self, _request_id: &McpJsonRpcId) -> bool {
        false
    }

    fn finish_tool_request(&self, _request_id: &McpJsonRpcId) {}
}

struct ComputerUseRequestGuard<'a> {
    runtime: &'a dyn ComputerUseRuntime,
    request_id: McpJsonRpcId,
}

impl<'a> ComputerUseRequestGuard<'a> {
    fn new(runtime: &'a dyn ComputerUseRuntime, request_id: McpJsonRpcId) -> Self {
        Self {
            runtime,
            request_id,
        }
    }
}

impl Drop for ComputerUseRequestGuard<'_> {
    fn drop(&mut self) {
        self.runtime.finish_tool_request(&self.request_id);
    }
}

/// 原子 resolve -> prepare -> capture 结果。
#[derive(Debug, Clone)]
pub struct ComputerUseResolvePrepareCaptureResult {
    /// 截图工具输出。
    pub output: ComputerUseToolCallOutput,
    /// 本次隐藏的非 allowlist app bundle ids。
    pub hidden: Vec<String>,
    /// provider 解析出的显示器 id。
    pub resolved_display_id: Option<i64>,
    /// hide 成功但 capture 失败时的错误。
    pub capture_error: Option<String>,
    /// 是否实际执行了 auto-resolve。
    pub auto_resolved: bool,
}

/// Desktop provider contract。
///
/// 这是 Rust 迁移中的真实传输/执行层接入点：宿主实现该 trait 后，MCP 层负责
/// JSON-RPC、工具 schema、参数校验、session 权限状态和 teach-mode gating；provider
/// 只负责执行已经校验过的结构化请求。默认实现应 fail-closed。
pub trait ComputerUseDesktopProvider: Send + Sync {
    /// provider 平台；用于系统级快捷键 blocklist。
    fn platform(&self) -> ComputerUsePlatform {
        ComputerUsePlatform::Other
    }

    /// 当前前台应用。默认 None 表示 provider 尚未接入该能力，runtime 不伪造判断。
    fn frontmost_app(&self) -> Option<ComputerUseDetectedApp> {
        None
    }

    /// 指定坐标下的应用。默认 None 表示 provider 尚未接入 hit-test。
    fn app_under_point(
        &self,
        _coordinate: ComputerUseCoordinate,
    ) -> Option<ComputerUseDetectedApp> {
        None
    }

    /// Receives the full current grant list after every change to the session allowlist.
    /// Providers that act on windows use it to fail closed. Revocations arrive as a
    /// smaller list. The default ignores it.
    fn set_granted_targets(&self, _grants: &[ComputerUseAppGrant]) {}

    /// OS/TCC 权限状态。默认 unknown，未接入该 gate 的 provider 不得执行桌面动作。
    fn os_permissions(&self) -> ComputerUseOsPermissions {
        ComputerUseOsPermissions::default()
    }

    /// 全局 Computer Use lock 状态。默认 None 表示 provider 未接入 lock gate。
    fn cu_lock_state(&self) -> Option<ComputerUseLockState> {
        None
    }

    /// 获取全局 Computer Use lock。默认 no-op。
    fn acquire_cu_lock(&self) -> Result<(), String> {
        Ok(())
    }

    /// 释放当前 session 持有的全局 Computer Use lock。默认 no-op。
    fn release_cu_lock(&self) -> Result<(), String> {
        Ok(())
    }

    /// Cancels external helper processes currently owned by this provider.
    fn cancel_pending_processes(&self) {}

    fn begin_tool_request(&self) {}

    /// 在输入动作前隐藏非 allowlisted app 并 defocus host。返回刚隐藏的 bundle ids。
    fn prepare_for_action(
        &self,
        _allowed_bundle_ids: &[String],
        _selected_display_id: Option<i64>,
    ) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }

    /// 输入动作或截图完成后恢复 prepareForAction 隐藏的 app。默认 no-op。
    fn restore_hidden_apps(&self, _bundle_ids: &[String]) -> Result<(), String> {
        Ok(())
    }

    /// 读取真实剪贴板。默认 None 表示 provider 未接入。
    fn read_clipboard_text(&self) -> Option<String> {
        None
    }

    /// 写入真实剪贴板。默认 no-op，表示 provider 未接入。
    fn write_clipboard_text(&self, _text: &str) -> Result<(), String> {
        Ok(())
    }

    /// 获取指定显示器几何。默认使用 1x1 fallback，只用于未截图坐标 fallback。
    fn display_geometry(&self, _display_id: Option<i64>) -> Option<ComputerUseDisplayGeometry> {
        None
    }

    /// 枚举当前显示器，用于 switch_display label -> id 解析。
    fn list_displays(&self) -> Result<Vec<ComputerUseDisplayGeometry>, String> {
        Ok(Vec::new())
    }

    /// 已安装应用列表，用于 request_access name -> bundle id 解析。
    fn installed_apps(&self) -> Vec<ComputerUseInstalledApp> {
        Vec::new()
    }

    /// Installed apps for resolving `requested` names. Defaults to `installed_apps`. A provider
    /// that starts apps itself (hidden desktop) may also resolve a requested name that is
    /// installed but not running yet.
    fn installed_apps_for_request(&self, _requested: &[String]) -> Vec<ComputerUseInstalledApp> {
        self.installed_apps()
    }

    /// 当前运行中的应用列表，用于 screenshot hidden note 将 bundle id 映射成人类可读名称。
    fn list_running_apps(&self) -> Vec<ComputerUseDetectedApp> {
        Vec::new()
    }

    /// 用户设置里自动拒绝的 bundle ids。
    fn user_denied_bundle_ids(&self) -> Vec<String> {
        Vec::new()
    }

    /// 预览首次 action 前将被隐藏的 app。
    fn preview_hide_set(
        &self,
        _allowed_bundle_ids: &[String],
        _selected_display_id: Option<i64>,
    ) -> Vec<ComputerUseDetectedApp> {
        Vec::new()
    }

    /// turn-end 是否自动恢复隐藏 app。
    fn auto_unhide_enabled(&self) -> Option<bool> {
        None
    }

    /// 授权 app 当前窗口所在显示器。
    fn window_locations(&self, _bundle_ids: &[String]) -> Vec<ComputerUseWindowLocation> {
        Vec::new()
    }

    /// 可选原子 resolve -> prepare -> capture。
    ///
    /// 默认 None 表示 provider 未接入该能力，runtime 会回退到分离式
    /// prepare_for_action + screenshot 路径。
    fn resolve_prepare_capture(
        &self,
        _allowed_bundle_ids: &[String],
        _preferred_display_id: Option<i64>,
        _auto_resolve: bool,
        _do_hide: bool,
        _save_to_disk: bool,
    ) -> Option<Result<ComputerUseResolvePrepareCaptureResult, String>> {
        None
    }

    /// 检查点击位置相对上次截图是否已经变 stale。
    ///
    /// 默认 skip-valid，对齐旧 TS：技术缺失或内部错误不阻断点击。真实 provider 可通过
    /// 原始截图 patch 比较实现 9x9 exact byte equality。
    fn validate_pixel_staleness(
        &self,
        _coordinate: ComputerUseCoordinate,
        _last_screenshot: Option<&ComputerUseScreenshotSnapshot>,
        _selected_display_id: Option<i64>,
        _allowed_bundle_ids: &[String],
    ) -> ComputerUsePixelStalenessResult {
        ComputerUsePixelStalenessResult::skipped_valid()
    }

    /// 执行普通 request_access。
    fn request_access(&self, request: &ComputerUseAccessRequest) -> ComputerUseToolCallOutput;

    /// 执行 teach-mode request_teach_access。
    fn request_teach_access(
        &self,
        request: &ComputerUseAccessRequest,
    ) -> ComputerUseToolCallOutput {
        self.request_access(request)
    }

    /// 显示 teach overlay 并等待用户点击 Next 或 Exit。
    fn request_teach_step(
        &self,
        _step: &ComputerUseTeachStep,
    ) -> Result<ComputerUseTeachDecision, String> {
        Err("teach overlay provider is not wired".to_string())
    }

    /// 通知 teach overlay 进入 working 状态。
    fn notify_teach_step_working(&self) -> Result<(), String> {
        Ok(())
    }

    /// 带传输层选项的文本输入。
    ///
    /// 默认回退到普通 action 分发，保持既有 provider 实现兼容。
    fn type_text_with_options(
        &self,
        text: &str,
        _options: ComputerUseTypeOptions,
    ) -> ComputerUseToolCallOutput {
        self.perform_action(&ComputerUseAction::Type {
            text: text.to_string(),
        })
    }

    /// 执行已校验的动作。
    fn perform_action(&self, action: &ComputerUseAction) -> ComputerUseToolCallOutput;
}

/// 由细分 provider trait 组成的默认分发实现。
pub trait ComputerUseProviderParts:
    ComputerUseScreenshotProvider
    + ComputerUseInputProvider
    + ComputerUseApplicationProvider
    + ComputerUseClipboardProvider
{
}

impl<T> ComputerUseProviderParts for T where
    T: ComputerUseScreenshotProvider
        + ComputerUseInputProvider
        + ComputerUseApplicationProvider
        + ComputerUseClipboardProvider
{
}

/// 将结构化 action 分发到细分 provider trait。
pub fn dispatch_computer_use_action_to_provider<P>(
    provider: &P,
    action: &ComputerUseAction,
) -> ComputerUseToolCallOutput
where
    P: ComputerUseProviderParts,
{
    match action {
        ComputerUseAction::Screenshot { save_to_disk } => provider.screenshot(*save_to_disk),
        ComputerUseAction::Zoom {
            region,
            save_to_disk,
        } => provider.zoom(*region, *save_to_disk),
        ComputerUseAction::Click {
            button,
            count,
            coordinate,
            modifiers,
        } => provider.click(*button, *count, *coordinate, modifiers.as_deref()),
        ComputerUseAction::Type { text } => {
            provider.type_text_with_options(text, ComputerUseTypeOptions::default())
        }
        ComputerUseAction::Key { text, repeat } => provider.key(text, *repeat),
        ComputerUseAction::Scroll {
            coordinate,
            direction,
            amount,
        } => provider.scroll(*coordinate, *direction, *amount),
        ComputerUseAction::Drag {
            start_coordinate,
            coordinate,
        } => provider.drag(*start_coordinate, *coordinate),
        ComputerUseAction::MouseMove { coordinate } => provider.mouse_move(*coordinate),
        ComputerUseAction::OpenApplication { app, url } => provider.open_application(app, url.as_deref()),
        ComputerUseAction::SwitchDisplay { display } => provider.switch_display(display),
        ComputerUseAction::ReadClipboard => provider.read_clipboard(),
        ComputerUseAction::WriteClipboard { text } => provider.write_clipboard(text),
        ComputerUseAction::CursorPosition => provider.cursor_position(),
        ComputerUseAction::HoldKey {
            text,
            duration_seconds,
        } => provider.hold_key(text, *duration_seconds),
        ComputerUseAction::LeftMouseDown => provider.left_mouse_down(),
        ComputerUseAction::LeftMouseUp => provider.left_mouse_up(),
        ComputerUseAction::Wait { duration_seconds } => {
            wait_for_duration(*duration_seconds);
            ComputerUseToolCallOutput::text(format!("Waited {duration_seconds}s."))
        }
        ComputerUseAction::Batch { .. }
        | ComputerUseAction::TeachStep(_)
        | ComputerUseAction::TeachBatch { .. }
        | ComputerUseAction::ListGrantedApplications => ComputerUseToolCallOutput::error_text(
            "Composite computer-use actions must be expanded by ComputerUseSessionRuntime before provider dispatch.",
            "bad_args",
            "computer-use",
        ),
    }
}

fn wait_for_duration(duration_seconds: f64) {
    if duration_seconds.is_finite() && duration_seconds > 0.0 {
        std::thread::sleep(Duration::from_secs_f64(duration_seconds));
    }
}

/// 会话状态。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ComputerUseSessionState {
    /// 当前 session allowlist。
    pub allowed_apps: Vec<ComputerUseAppGrant>,
    /// 当前 session grant flags。
    pub flags: ComputerUseGrantFlags,
    /// teach mode 是否已经激活。
    pub teach_mode_active: bool,
    /// 当前选中的显示器 id。
    pub selected_display_id: Option<i64>,
    /// 是否由模型显式 pin 显示器。
    pub display_pinned_by_model: bool,
    /// 最近一次 auto display resolve 对应的 allowlist app set key。
    pub display_resolved_for_apps: Option<String>,
    /// 最近一次截图快照。
    pub last_screenshot: Option<ComputerUseScreenshotSnapshot>,
    /// clipboard guard stash；None 表示无 stash。
    pub clipboard_stash: Option<String>,
    /// 是否已有 left_mouse_down 尚未匹配 left_mouse_up。
    pub mouse_button_held: bool,
    /// left_mouse_down 后是否发生过 mouse_move/scroll，用于区分 click-release 与 drop。
    pub mouse_moved_since_down: bool,
    /// 本 session 是否已持有 CU lock。
    pub cu_lock_acquired: bool,
    /// 最近 prepareForAction 隐藏的 app bundle ids。
    pub hidden_apps: Vec<String>,
}

/// 注入 desktop provider 的 session runtime。
pub struct ComputerUseSessionRuntime<P> {
    provider: P,
    capabilities: ComputerUseRuntimeCapabilities,
    state: RecoveringMutex<ComputerUseSessionState>,
    active_tool_request: RecoveringMutex<Option<McpJsonRpcId>>,
}

impl<P> ComputerUseSessionRuntime<P> {
    /// 创建 session runtime。
    pub fn new(provider: P, capabilities: ComputerUseRuntimeCapabilities) -> Self {
        Self {
            provider,
            capabilities,
            state: RecoveringMutex::new(ComputerUseSessionState::default()),
            active_tool_request: RecoveringMutex::new(None),
        }
    }

    /// 获取当前 session 状态快照。
    pub fn session_state(&self) -> ComputerUseSessionState {
        self.state.lock().clone()
    }
}

impl<P> ComputerUseRuntime for ComputerUseSessionRuntime<P>
where
    P: ComputerUseDesktopProvider,
{
    fn capabilities(&self) -> ComputerUseRuntimeCapabilities {
        let mut capabilities = self.capabilities.clone();
        capabilities.os_permissions =
            effective_os_permissions(self.provider.os_permissions(), self.provider.platform());
        capabilities
    }

    fn call_tool(&self, name: &str, arguments: &Value) -> ComputerUseToolCallOutput {
        let os_permissions = self.provider.os_permissions();
        let output = (|| {
            let request = match parse_computer_use_tool_request(name, arguments, &self.capabilities)
            {
                Ok(request) => request,
                Err(error) => {
                    return ComputerUseToolCallOutput::error_text(error, "bad_args", name);
                }
            };
            match request {
                ComputerUseToolRequest::Access(request) => {
                    if let Some(error) = self.validate_access_runtime_gate(name, request.teach_mode)
                    {
                        return error;
                    }
                    let request = {
                        let state = self.state.lock();
                        let mut request =
                            build_access_request_for_provider(&self.provider, &state, &request);
                        request.screenshot_filtering = if self.capabilities.screenshot_filtering {
                            "native".to_string()
                        } else {
                            "none".to_string()
                        };
                        request
                    };
                    if request.teach_mode
                        && request.apps_for_dialog.is_empty()
                        && request.skip_dialog_grants.is_empty()
                    {
                        return permission_response_output(
                            &request,
                            &json!({
                                "granted": [],
                                "denied": [],
                                "flags": {},
                                "userConsented": false
                            }),
                        );
                    }
                    if !request.teach_mode && !access_request_needs_permission_dialog(&request) {
                        let output = permission_response_output(
                            &request,
                            &json!({
                                "granted": [],
                                "denied": [],
                                "flags": request.flags
                            }),
                        );
                        if !output.is_error {
                            let mut state = self.state.lock();
                            if !merge_access_output_into_state(&mut state, &request, &output) {
                                merge_requested_apps_into_state(&mut state, &request);
                            }
                        }
                        self.sync_granted_targets();
                        return output;
                    }
                    let output = if request.teach_mode {
                        self.provider.request_teach_access(&request)
                    } else {
                        self.provider.request_access(&request)
                    };
                    if !output.is_error {
                        let mut state = self.state.lock();
                        if !merge_access_output_into_state(&mut state, &request, &output) {
                            merge_requested_apps_into_state(&mut state, &request);
                        }
                    }
                    self.sync_granted_targets();
                    output
                }
                ComputerUseToolRequest::Action(ComputerUseAction::ListGrantedApplications) => {
                    let state = self.state.lock();
                    ComputerUseToolCallOutput::text(
                    json!({
                        "allowedApps": state.allowed_apps,
                        "grantFlags": state.flags,
                        "coordinateMode": "pixels",
                        "desktopProvider": self.capabilities.desktop_provider,
                        "screenshotFiltering": if self.capabilities.screenshot_filtering { "native" } else { "none" },
                        "selectedDisplayId": state.selected_display_id,
                        "displayPinnedByModel": state.display_pinned_by_model,
                        "lastScreenshot": state.last_screenshot
                    })
                    .to_string(),
                )
                }
                ComputerUseToolRequest::Action(action) => {
                    if let Some(error) = self.validate_runtime_gate(name, &action, &os_permissions)
                    {
                        return error;
                    }
                    let state = self.state.lock();
                    if matches!(
                        action,
                        ComputerUseAction::TeachStep(_) | ComputerUseAction::TeachBatch { .. }
                    ) && !state.teach_mode_active
                    {
                        return ComputerUseToolCallOutput::error_text(
                            "Teach mode is not active. Call request_teach_access first.",
                            "teach_mode_not_active",
                            name,
                        );
                    }
                    drop(state);
                    if action_releases_held_mouse(&action) {
                        let _ = self.release_held_mouse();
                    }
                    if matches!(action, ComputerUseAction::LeftMouseUp) {
                        return self.perform_validated_action(name, &action);
                    }
                    if let Some(error) = self.validate_nested_action(name, &action) {
                        return error;
                    }
                    self.perform_validated_action(name, &action)
                }
            }
        })();
        record_outbound_audit(
            OutboundAuditEvent::new(
                OutboundAuditChannel::Computer,
                "computer_use_tool_call",
                name,
                if output.is_error {
                    "denied_or_error"
                } else {
                    "success"
                },
            )
            .with_transport("desktop_provider")
            .with_detail(format!(
                "desktop_provider={};teach_mode={};screenshot_filtering={};{}",
                self.capabilities.desktop_provider,
                self.capabilities.teach_mode,
                self.capabilities.screenshot_filtering,
                os_permissions.audit_detail()
            )),
        );
        output
    }

    fn finish_turn(&self) -> Result<(), String> {
        self.restore_turn_state()
    }

    fn cancel_pending_processes(&self) {
        self.provider.cancel_pending_processes();
    }

    fn begin_tool_request(&self, request_id: &McpJsonRpcId) -> Result<(), String> {
        let mut active = self.active_tool_request.lock();
        if let Some(active_request) = active.as_ref() {
            return Err(format!(
                "another computer-use tool request is active: {}",
                active_request.as_stable_string()
            ));
        }
        self.provider.begin_tool_request();
        *active = Some(request_id.clone());
        Ok(())
    }

    fn cancel_tool_request(&self, request_id: &McpJsonRpcId) -> bool {
        let active = self.active_tool_request.lock();
        if active.as_ref() != Some(request_id) {
            return false;
        }
        self.provider.cancel_pending_processes();
        true
    }

    fn finish_tool_request(&self, request_id: &McpJsonRpcId) {
        let mut active = self.active_tool_request.lock();
        if active.as_ref() == Some(request_id) {
            *active = None;
        }
    }
}

impl<P> ComputerUseSessionRuntime<P>
where
    P: ComputerUseDesktopProvider,
{
    /// 使用已有 session 状态创建 runtime。The provider receives the initial grants.
    pub fn with_session_state(
        provider: P,
        capabilities: ComputerUseRuntimeCapabilities,
        state: ComputerUseSessionState,
    ) -> Self {
        let runtime = Self {
            provider,
            capabilities,
            state: RecoveringMutex::new(state),
            active_tool_request: RecoveringMutex::new(None),
        };
        runtime.sync_granted_targets();
        runtime
    }

    /// Pushes the current allowlist to the provider. Called after every change to it.
    /// The lock is released first so the provider never runs under the state lock.
    fn sync_granted_targets(&self) {
        let grants = self.state.lock().allowed_apps.clone();
        self.provider.set_granted_targets(&grants);
    }

    /// 结束一轮模型 turn，恢复 clipboard guard 和 prepareForAction 隐藏状态。
    pub fn finish_turn(&self) -> Result<(), String> {
        self.restore_turn_state()
    }

    /// Cancels external helper processes currently owned by this session.
    pub fn cancel_pending_processes(&self) {
        self.provider.cancel_pending_processes();
    }

    fn restore_turn_state(&self) -> Result<(), String> {
        let (clipboard_stash, hidden_apps) = {
            let mut state = self.state.lock();
            (
                state.clipboard_stash.take(),
                std::mem::take(&mut state.hidden_apps),
            )
        };
        let mut errors = Vec::new();
        if let Some(text) = clipboard_stash {
            if let Err(error) = self.provider.write_clipboard_text(&text) {
                errors.push(format!("restore clipboard failed: {error}"));
            }
        }
        if let Err(error) = self.release_held_mouse() {
            errors.push(format!("release held mouse failed: {error}"));
        }
        if !hidden_apps.is_empty() {
            if let Err(error) = self.provider.restore_hidden_apps(&hidden_apps) {
                errors.push(format!("restore hidden apps failed: {error}"));
            }
        }
        if self.state.lock().cu_lock_acquired {
            if let Err(error) = self.provider.release_cu_lock() {
                errors.push(format!("release Computer Use lock failed: {error}"));
            } else {
                self.state.lock().cu_lock_acquired = false;
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    fn release_held_mouse(&self) -> Result<(), String> {
        let was_held = {
            let mut state = self.state.lock();
            if !state.mouse_button_held {
                return Ok(());
            }
            state.mouse_button_held = false;
            state.mouse_moved_since_down = false;
            true
        };
        if was_held {
            let output = self
                .provider
                .perform_action(&ComputerUseAction::LeftMouseUp);
            if output.is_error {
                return Err(output
                    .content
                    .first()
                    .and_then(|value| value.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("mouse_up failed")
                    .to_string());
            }
        }
        Ok(())
    }

    fn perform_validated_action(
        &self,
        tool_name: &str,
        action: &ComputerUseAction,
    ) -> ComputerUseToolCallOutput {
        match action {
            ComputerUseAction::Batch { actions } => self.perform_batch_action(tool_name, actions),
            ComputerUseAction::TeachStep(step) => {
                for action in &step.actions {
                    if let Some(error) = self.validate_nested_action(tool_name, action) {
                        return error;
                    }
                }
                self.perform_teach_step(tool_name, step, true)
            }
            ComputerUseAction::TeachBatch { steps } => {
                let mut results = Vec::new();
                let screen_changed = steps.iter().any(|step| !step.actions.is_empty());
                for (step_index, step) in steps.iter().enumerate() {
                    for action in &step.actions {
                        if let Some(error) = self.validate_nested_action(tool_name, action) {
                            return error;
                        }
                    }
                    let output = self.perform_teach_step(tool_name, step, false);
                    if output.is_error {
                        return output;
                    }
                    let text = output
                        .content
                        .first()
                        .and_then(|value| value.get("text"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let parsed = serde_json::from_str::<Value>(&text)
                        .unwrap_or_else(|_| json!({"text": text}));
                    if parsed.get("exited").and_then(Value::as_bool) == Some(true) {
                        return output;
                    }
                    if parsed.get("failed").is_some() {
                        return ComputerUseToolCallOutput::text(
                            json!({
                                "stepsCompleted": step_index,
                                "stepFailed": step_index,
                                "executed": parsed.get("executed").cloned().unwrap_or_else(|| json!(0)),
                                "failed": parsed.get("failed").cloned().unwrap_or(Value::Null),
                                "remaining": parsed.get("remaining").cloned().unwrap_or_else(|| json!(0)),
                                "results": results
                            })
                            .to_string(),
                        );
                    }
                    results.push(parsed.get("results").cloned().unwrap_or_else(|| json!([])));
                }
                let result = json!({"stepsCompleted": results.len(), "results": results});
                if screen_changed {
                    self.append_teach_screenshot(tool_name, result)
                } else {
                    ComputerUseToolCallOutput::text(result.to_string())
                }
            }
            _ => self.perform_leaf_action(tool_name, action),
        }
    }

    fn perform_teach_step(
        &self,
        tool_name: &str,
        step: &ComputerUseTeachStep,
        append_screenshot: bool,
    ) -> ComputerUseToolCallOutput {
        match self.provider.request_teach_step(step) {
            Ok(ComputerUseTeachDecision::Exit) => {
                let _ = self.release_held_mouse();
                self.state.lock().teach_mode_active = false;
                return ComputerUseToolCallOutput::text(json!({"exited": true}).to_string());
            }
            Ok(ComputerUseTeachDecision::Next) => {}
            Err(error) => {
                return ComputerUseToolCallOutput::error_text(
                    format!("teach overlay failed: {error}"),
                    "teach_overlay_unavailable",
                    tool_name,
                );
            }
        }
        if let Err(error) = self.provider.notify_teach_step_working() {
            return ComputerUseToolCallOutput::error_text(
                format!("teach overlay working notification failed: {error}"),
                "teach_overlay_unavailable",
                tool_name,
            );
        }
        let mut outputs = Vec::new();
        for (index, action) in step.actions.iter().enumerate() {
            let output = self.perform_leaf_action(tool_name, action);
            let text = output
                .content
                .first()
                .and_then(|value| value.get("text"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if output.is_error {
                let _ = self.release_held_mouse();
                return ComputerUseToolCallOutput::text(
                    json!({
                        "executed": outputs.len(),
                        "failed": {
                            "action": computer_use_action_name(action),
                            "ok": false,
                            "output": text
                        },
                        "remaining": step.actions.len().saturating_sub(index + 1)
                    })
                    .to_string(),
                );
            }
            outputs.push(json!({
                "action": computer_use_action_name(action),
                "ok": true,
                "output": text
            }));
        }
        let result = json!({"executed": outputs.len(), "results": outputs});
        if append_screenshot && !step.actions.is_empty() {
            self.append_teach_screenshot(tool_name, result)
        } else {
            ComputerUseToolCallOutput::text(result.to_string())
        }
    }

    fn perform_batch_action(
        &self,
        tool_name: &str,
        actions: &[ComputerUseAction],
    ) -> ComputerUseToolCallOutput {
        if let Some(error) = self.prepare_batch_action(tool_name) {
            return error;
        }

        let mut completed = Vec::new();
        for (index, action) in actions.iter().enumerate() {
            let output = self.perform_batch_leaf_action(tool_name, action);
            let text = output
                .content
                .first()
                .and_then(|value| value.get("text"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if output.is_error {
                let _ = self.release_held_mouse();
                return ComputerUseToolCallOutput::text(
                    json!({
                        "completed": completed,
                        "failed": {"index": index, "output": text},
                        "remaining": actions.len().saturating_sub(index + 1)
                    })
                    .to_string(),
                );
            }
            completed.push(json!({"index": index, "output": text}));
        }
        ComputerUseToolCallOutput::text(json!({"completed": completed}).to_string())
    }

    fn prepare_batch_action(&self, tool_name: &str) -> Option<ComputerUseToolCallOutput> {
        let (allowed_bundle_ids, selected_display_id) = {
            let state = self.state.lock();
            (
                state
                    .allowed_apps
                    .iter()
                    .map(|grant| grant.bundle_id.clone())
                    .collect::<Vec<_>>(),
                state.selected_display_id,
            )
        };
        match self
            .provider
            .prepare_for_action(&allowed_bundle_ids, selected_display_id)
        {
            Ok(hidden) => {
                if !hidden.is_empty() {
                    self.state.lock().hidden_apps.extend(hidden);
                }
                None
            }
            Err(error) => Some(ComputerUseToolCallOutput::error_text(
                format!("prepareForAction failed: {error}"),
                "executor_threw",
                tool_name,
            )),
        }
    }

    fn perform_batch_leaf_action(
        &self,
        tool_name: &str,
        action: &ComputerUseAction,
    ) -> ComputerUseToolCallOutput {
        if matches!(action, ComputerUseAction::LeftMouseUp) {
            return self.perform_left_mouse_up_action(tool_name);
        }
        if action_releases_held_mouse(action) {
            let _ = self.release_held_mouse();
        }
        if let Some(error) = self.validate_nested_action(tool_name, action) {
            return error;
        }
        match action {
            ComputerUseAction::Zoom { region, .. } => {
                if let Some(error) = self.validate_zoom_region(tool_name, *region) {
                    return error;
                }
            }
            ComputerUseAction::SwitchDisplay { display } => {
                return self.resolve_and_pin_display(tool_name, display);
            }
            ComputerUseAction::OpenApplication { app, url } => {
                return self.perform_open_application_action(tool_name, app, url.as_deref());
            }
            ComputerUseAction::CursorPosition => {
                return self.perform_cursor_position_action(action);
            }
            ComputerUseAction::Wait { duration_seconds } => {
                wait_for_duration(*duration_seconds);
                return ComputerUseToolCallOutput::text(format!("Waited {duration_seconds}s."));
            }
            ComputerUseAction::LeftMouseDown => {
                return self.perform_left_mouse_down_action(tool_name, false);
            }
            ComputerUseAction::Batch { .. }
            | ComputerUseAction::TeachStep(_)
            | ComputerUseAction::TeachBatch { .. } => {
                return ComputerUseToolCallOutput::error_text(
                    "Composite computer-use actions are not allowed inside computer_batch.",
                    "bad_args",
                    tool_name,
                );
            }
            _ => {}
        }
        let provider_action = self.action_for_provider(action);
        if matches!(
            action,
            ComputerUseAction::Click { .. } | ComputerUseAction::Drag { .. }
        ) {
            let _ = self.release_held_mouse();
        }
        let output = self.provider.perform_action(&provider_action);
        if !output.is_error && !matches!(action, ComputerUseAction::Screenshot { .. }) {
            self.update_state_after_successful_action(action, &output);
        }
        output
    }

    fn append_teach_screenshot(&self, tool_name: &str, result: Value) -> ComputerUseToolCallOutput {
        let screenshot = self.perform_screenshot_action(
            tool_name,
            &ComputerUseAction::Screenshot {
                save_to_disk: false,
            },
        );
        if screenshot.is_error {
            return ComputerUseToolCallOutput::text(result.to_string());
        }
        let mut content = vec![json!({"type": "text", "text": result.to_string()})];
        content.extend(screenshot.content);
        ComputerUseToolCallOutput {
            content,
            is_error: false,
            meta: screenshot.meta,
        }
    }

    fn perform_leaf_action(
        &self,
        tool_name: &str,
        action: &ComputerUseAction,
    ) -> ComputerUseToolCallOutput {
        if let ComputerUseAction::Screenshot { .. } = action {
            return self.perform_screenshot_action(tool_name, action);
        }
        if let ComputerUseAction::CursorPosition = action {
            return self.perform_cursor_position_action(action);
        }
        if let ComputerUseAction::LeftMouseDown = action {
            return self.perform_left_mouse_down_action(tool_name, true);
        }
        if let ComputerUseAction::LeftMouseUp = action {
            return self.perform_left_mouse_up_action(tool_name);
        }
        if let ComputerUseAction::ReadClipboard = action {
            return self.perform_read_clipboard_action(tool_name);
        }
        if let ComputerUseAction::WriteClipboard { text } = action {
            return self.perform_write_clipboard_action(tool_name, text);
        }
        if let ComputerUseAction::Wait { duration_seconds } = action {
            wait_for_duration(*duration_seconds);
            return ComputerUseToolCallOutput::text(format!("Waited {duration_seconds}s."));
        }
        if action_releases_held_mouse(action) {
            let _ = self.release_held_mouse();
        }
        if let Some((frontmost_kind, _hit_kind)) = self.action_gate_kinds(action) {
            if let Some(error) = self.prepare_input_action(tool_name, frontmost_kind) {
                return error;
            }
            if let Some(error) = self.validate_pixel_staleness(tool_name, action) {
                return error;
            }
            if let Some(error) = self.validate_nested_action(tool_name, action) {
                return error;
            }
        }
        match action {
            ComputerUseAction::Zoom { region, .. } => {
                if let Some(error) = self.validate_zoom_region(tool_name, *region) {
                    return error;
                }
            }
            ComputerUseAction::SwitchDisplay { display } => {
                return self.resolve_and_pin_display(tool_name, display);
            }
            ComputerUseAction::OpenApplication { app, url } => {
                return self.perform_open_application_action(tool_name, app, url.as_deref());
            }
            ComputerUseAction::Type { text } => {
                let options = self.type_options_for_text(text);
                return self.provider.type_text_with_options(text, options);
            }
            _ => {}
        }
        let provider_action = self.action_for_provider(action);
        let output = self.provider.perform_action(&provider_action);
        if !output.is_error {
            self.update_state_after_successful_action(action, &output);
        }
        output
    }

    fn perform_read_clipboard_action(&self, _tool_name: &str) -> ComputerUseToolCallOutput {
        self.sync_clipboard_guard_for_frontmost();
        self.provider
            .perform_action(&ComputerUseAction::ReadClipboard)
    }

    fn perform_write_clipboard_action(
        &self,
        tool_name: &str,
        text: &str,
    ) -> ComputerUseToolCallOutput {
        if self.frontmost_tier() == Some(ComputerUseAppTier::Click) {
            let frontmost = self.provider.frontmost_app();
            let display_name = frontmost
                .as_ref()
                .map(|app| app.display_name.as_str())
                .unwrap_or("The frontmost app");
            return ComputerUseToolCallOutput::error_text(
                format!(
                    "\"{display_name}\" is granted at tier \"click\" and is currently frontmost. write_clipboard is blocked because a UI Paste button in this app cannot be used to inject text. Bring a tier \"full\" app forward before writing to the clipboard."
                ),
                "tier_insufficient",
                tool_name,
            );
        }
        self.sync_clipboard_guard_for_frontmost();
        self.provider
            .perform_action(&ComputerUseAction::WriteClipboard {
                text: text.to_string(),
            })
    }

    fn perform_open_application_action(
        &self,
        tool_name: &str,
        app: &str,
        url: Option<&str>,
    ) -> ComputerUseToolCallOutput {
        let url = match url.map(validate_open_url).transpose() {
            Ok(url) => url,
            Err(error) => {
                return ComputerUseToolCallOutput::error_text(error, "invalid_url", tool_name);
            }
        };
        let (target_bundle_id, display_pinned) = {
            let state = self.state.lock();
            let allowed = state
                .allowed_apps
                .iter()
                .map(|grant| grant.bundle_id.as_str())
                .collect::<std::collections::HashSet<_>>();
            let target_bundle_id = if looks_like_bundle_id(app) && allowed.contains(app) {
                Some(app.to_string())
            } else {
                // A bare executable name (`notepad.exe`) matches a granted app whose display
                // name has the same stem (`Notepad`). A path never matches.
                let stem = bare_executable_stem(app);
                state
                    .allowed_apps
                    .iter()
                    .find(|grant| {
                        grant.display_name.eq_ignore_ascii_case(app)
                            || stem
                                .as_deref()
                                .is_some_and(|stem| grant.display_name.eq_ignore_ascii_case(stem))
                    })
                    .map(|grant| grant.bundle_id.clone())
            };
            (target_bundle_id, state.display_pinned_by_model)
        };
        let Some(target_bundle_id) = target_bundle_id else {
            return ComputerUseToolCallOutput::error_text(
                format!(
                    "\"{app}\" is not granted for this session. Call request_access first with this app and wait for the user to approve it. {SESSION_GRANT_NOTE}"
                ),
                "app_not_granted",
                tool_name,
            );
        };
        let output = self
            .provider
            .perform_action(&ComputerUseAction::OpenApplication {
                app: target_bundle_id,
                url,
            });
        if output.is_error {
            return output;
        }
        let display_count = if display_pinned {
            self.provider
                .list_displays()
                .map(|displays| displays.len())
                .unwrap_or(1)
        } else {
            1
        };
        if display_count >= 2 {
            ComputerUseToolCallOutput::text(format!(
                "Opened \"{app}\". If it isn't visible in the next screenshot, it may have opened on a different monitor - use switch_display to check."
            ))
        } else {
            ComputerUseToolCallOutput::text(format!("Opened \"{app}\"."))
        }
    }

    fn perform_left_mouse_down_action(
        &self,
        tool_name: &str,
        run_prepare: bool,
    ) -> ComputerUseToolCallOutput {
        if self.state.lock().mouse_button_held {
            return ComputerUseToolCallOutput::error_text(
                "mouse button already held, call left_mouse_up first",
                "state_conflict",
                tool_name,
            );
        }
        if run_prepare {
            if let Some(error) = self.prepare_input_action(tool_name, ComputerUseActionKind::Mouse)
            {
                return error;
            }
        }
        let cursor = self
            .provider
            .perform_action(&ComputerUseAction::CursorPosition);
        if let Some(cursor) = cursor_position_from_output(&cursor) {
            let allowed_apps = self.state.lock().allowed_apps.clone();
            if let Some(error) = self.validate_hit_test_tier_for_target(
                allowed_apps,
                self.provider.app_under_point(cursor),
                ComputerUseActionKind::Mouse,
                tool_name,
            ) {
                return error;
            }
        }
        let output = self
            .provider
            .perform_action(&ComputerUseAction::LeftMouseDown);
        if !output.is_error {
            let mut state = self.state.lock();
            state.mouse_button_held = true;
            state.mouse_moved_since_down = false;
        }
        output
    }

    fn perform_left_mouse_up_action(&self, tool_name: &str) -> ComputerUseToolCallOutput {
        let (was_held, moved_since_down) = {
            let state = self.state.lock();
            (state.mouse_button_held, state.mouse_moved_since_down)
        };
        if was_held {
            if let Some(error) = self.prepare_input_action(tool_name, ComputerUseActionKind::Mouse)
            {
                let _ = self.release_held_mouse();
                return error;
            }
            let cursor = self
                .provider
                .perform_action(&ComputerUseAction::CursorPosition);
            if let Some(cursor) = cursor_position_from_output(&cursor) {
                let allowed_apps = self.state.lock().allowed_apps.clone();
                let hit_kind = if moved_since_down {
                    ComputerUseActionKind::MouseFull
                } else {
                    ComputerUseActionKind::Mouse
                };
                if let Some(error) = self.validate_hit_test_tier_for_target(
                    allowed_apps,
                    self.provider.app_under_point(cursor),
                    hit_kind,
                    tool_name,
                ) {
                    let _ = self.release_held_mouse();
                    return error;
                }
            }
        }
        let output = self
            .provider
            .perform_action(&ComputerUseAction::LeftMouseUp);
        if !output.is_error {
            let mut state = self.state.lock();
            state.mouse_button_held = false;
            state.mouse_moved_since_down = false;
        }
        output
    }

    fn perform_cursor_position_action(
        &self,
        action: &ComputerUseAction,
    ) -> ComputerUseToolCallOutput {
        let output = self.provider.perform_action(action);
        if output.is_error {
            return output;
        }
        let Some(logical) = cursor_position_from_output(&output) else {
            return output;
        };
        // Isolated mode: the point is where the agent last acted on the private canvas, not a
        // physical cursor, so the note never claims a different monitor.
        let isolated = isolated_cursor_note_from_output(&output);
        let Some(snapshot) = self.state.lock().last_screenshot.clone() else {
            let note = if isolated {
                ISOLATED_CURSOR_NOTE
            } else {
                "take a screenshot first for image-pixel coordinates"
            };
            return ComputerUseToolCallOutput::text(
                json!({
                    "x": logical.x,
                    "y": logical.y,
                    "coordinateSpace": "logical_points",
                    "note": note
                })
                .to_string(),
            );
        };
        let local_x = logical.x - snapshot.origin_x;
        let local_y = logical.y - snapshot.origin_y;
        if local_x < 0.0
            || local_x > snapshot.display_width
            || local_y < 0.0
            || local_y > snapshot.display_height
        {
            let note = if isolated {
                ISOLATED_CURSOR_NOTE
            } else {
                "cursor is on a different monitor than your last screenshot; take a fresh screenshot"
            };
            return ComputerUseToolCallOutput::text(
                json!({
                    "x": logical.x,
                    "y": logical.y,
                    "coordinateSpace": "logical_points",
                    "note": note
                })
                .to_string(),
            );
        }
        if isolated {
            let x = (local_x * (snapshot.width / snapshot.display_width)).round();
            let y = (local_y * (snapshot.height / snapshot.display_height)).round();
            return ComputerUseToolCallOutput::text(
                json!({
                    "x": x,
                    "y": y,
                    "coordinateSpace": "image_pixels",
                    "note": ISOLATED_CURSOR_NOTE
                })
                .to_string(),
            );
        }
        let x = (local_x * (snapshot.width / snapshot.display_width)).round();
        let y = (local_y * (snapshot.height / snapshot.display_height)).round();
        ComputerUseToolCallOutput::text(
            json!({"x": x, "y": y, "coordinateSpace": "image_pixels"}).to_string(),
        )
    }

    fn perform_screenshot_action(
        &self,
        tool_name: &str,
        action: &ComputerUseAction,
    ) -> ComputerUseToolCallOutput {
        let (
            allowed_bundle_ids,
            selected_display_id,
            had_last_screenshot,
            last_display_id,
            auto_resolve,
        ) = {
            let state = self.state.lock();
            let allowed_bundle_ids = state
                .allowed_apps
                .iter()
                .map(|grant| grant.bundle_id.clone())
                .collect::<Vec<_>>();
            let current_key = app_set_key(&allowed_bundle_ids);
            let app_set_changed = state.display_resolved_for_apps.as_deref() != Some(&current_key);
            let auto_resolve = !state.display_pinned_by_model && app_set_changed;
            (
                allowed_bundle_ids,
                state.selected_display_id,
                state.last_screenshot.is_some(),
                state
                    .last_screenshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.display_id),
                auto_resolve,
            )
        };
        if let Some(result) = self.provider.resolve_prepare_capture(
            &allowed_bundle_ids,
            selected_display_id,
            auto_resolve,
            true,
            matches!(action, ComputerUseAction::Screenshot { save_to_disk: true }),
        ) {
            return self.finish_resolve_prepare_capture_screenshot(
                tool_name,
                allowed_bundle_ids,
                had_last_screenshot,
                last_display_id,
                result,
            );
        }
        let hidden = match self
            .provider
            .prepare_for_action(&allowed_bundle_ids, selected_display_id)
        {
            Ok(hidden) => hidden,
            Err(error) => {
                return ComputerUseToolCallOutput::error_text(
                    format!("prepareForAction failed: {error}"),
                    "executor_threw",
                    tool_name,
                );
            }
        };
        if !hidden.is_empty() {
            self.state.lock().hidden_apps.extend(hidden.clone());
        }

        let mut output = self.provider.perform_action(action);
        if output.is_error {
            return output;
        }
        let snapshot = screenshot_snapshot_from_output(&output);
        if let Some(snapshot) = &snapshot {
            let monitor_note = self.build_monitor_note(snapshot.display_id, last_display_id);
            let hidden_note = if had_last_screenshot {
                self.build_hidden_note(&hidden)
            } else {
                None
            };
            prepend_text_notes(&mut output, monitor_note, hidden_note);
            self.state.lock().last_screenshot = Some(snapshot.clone());
        }
        output
    }

    fn finish_resolve_prepare_capture_screenshot(
        &self,
        tool_name: &str,
        allowed_bundle_ids: Vec<String>,
        had_last_screenshot: bool,
        last_display_id: Option<i64>,
        result: Result<ComputerUseResolvePrepareCaptureResult, String>,
    ) -> ComputerUseToolCallOutput {
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                return ComputerUseToolCallOutput::error_text(
                    format!("resolvePrepareCapture failed: {error}"),
                    "executor_threw",
                    tool_name,
                );
            }
        };
        if let Some(error) = result.capture_error {
            if !result.hidden.is_empty() {
                self.state.lock().hidden_apps.extend(result.hidden.clone());
            }
            return ComputerUseToolCallOutput::error_text(error, "capture_failed", tool_name);
        }
        if !result.hidden.is_empty() {
            self.state.lock().hidden_apps.extend(result.hidden.clone());
        }
        let mut output = result.output;
        if output.is_error {
            return output;
        }
        let snapshot = screenshot_snapshot_from_output(&output);
        if let Some(snapshot) = &snapshot {
            let monitor_note = self.build_monitor_note(snapshot.display_id, last_display_id);
            let hidden_note = if had_last_screenshot {
                self.build_hidden_note(&result.hidden)
            } else {
                None
            };
            prepend_text_notes(&mut output, monitor_note, hidden_note);
            let mut state = self.state.lock();
            if result.resolved_display_id != state.selected_display_id {
                state.selected_display_id = result.resolved_display_id;
                state.display_pinned_by_model = false;
            }
            if result.auto_resolved {
                state.display_resolved_for_apps = Some(app_set_key(&allowed_bundle_ids));
            }
            state.last_screenshot = Some(snapshot.clone());
        }
        output
    }

    fn build_hidden_note(&self, hidden_bundle_ids: &[String]) -> Option<String> {
        if hidden_bundle_ids.is_empty() {
            return None;
        }
        let running = self.provider.list_running_apps();
        let name_by_bundle = running
            .iter()
            .map(|app| (app.bundle_id.as_str(), app.display_name.as_str()))
            .collect::<std::collections::HashMap<_, _>>();
        let names = hidden_bundle_ids
            .iter()
            .map(|bundle_id| {
                name_by_bundle
                    .get(bundle_id.as_str())
                    .copied()
                    .unwrap_or(bundle_id.as_str())
                    .to_string()
            })
            .collect::<Vec<_>>();
        let list = names
            .iter()
            .map(|name| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let one = names.len() == 1;
        Some(format!(
            "{list} {} open and got hidden before this screenshot (not in the session allowlist). If a previous action was meant to open {}, that's why you don't see it - call request_access to add {} to the allowlist.",
            if one { "was" } else { "were" },
            if one { "it" } else { "one of them" },
            if one { "it" } else { "them" }
        ))
    }

    fn build_monitor_note(
        &self,
        shot_display_id: Option<i64>,
        last_display_id: Option<i64>,
    ) -> Option<String> {
        let shot_display_id = shot_display_id?;
        let displays = self.provider.list_displays().ok()?;
        if displays.len() < 2 {
            return None;
        }
        let labels = unique_display_labels(&displays);
        let name_of = |id: i64| {
            labels
                .get(&id)
                .cloned()
                .unwrap_or_else(|| format!("display {id}"))
        };
        let current = name_of(shot_display_id);
        let others = displays
            .iter()
            .filter_map(|display| display.display_id)
            .filter(|id| *id != shot_display_id)
            .map(|id| name_of(id))
            .collect::<Vec<_>>();
        let switch_hint = " Use switch_display to capture a different monitor.";
        let others_list = if others.is_empty() {
            String::new()
        } else {
            format!(
                " Other attached monitors: {}.{}",
                others
                    .iter()
                    .map(|name| format!("\"{name}\""))
                    .collect::<Vec<_>>()
                    .join(", "),
                switch_hint
            )
        };
        match last_display_id {
            None | Some(0) => Some(format!(
                "This screenshot was taken on monitor \"{current}\".{others_list}"
            )),
            Some(previous) if previous != shot_display_id => Some(format!(
                "This screenshot was taken on monitor \"{current}\", which is different from your previous screenshot (taken on \"{}\").{others_list}",
                name_of(previous)
            )),
            _ => None,
        }
    }

    fn action_for_provider(&self, action: &ComputerUseAction) -> ComputerUseAction {
        let (display_id, last_screenshot) = {
            let state = self.state.lock();
            (state.selected_display_id, state.last_screenshot.clone())
        };
        let display = self
            .provider
            .display_geometry(display_id)
            .unwrap_or_else(|| ComputerUseDisplayGeometry {
                display_id,
                ..Default::default()
            });
        let scale = |coordinate: ComputerUseCoordinate| {
            scale_computer_use_coordinate(coordinate, &display, last_screenshot.as_ref())
        };
        let scale_region = |region: [i64; 4]| {
            let top_left = scale(ComputerUseCoordinate {
                x: region[0] as f64,
                y: region[1] as f64,
            });
            let bottom_right = scale(ComputerUseCoordinate {
                x: region[2] as f64,
                y: region[3] as f64,
            });
            [
                top_left.x.round() as i64,
                top_left.y.round() as i64,
                bottom_right.x.round() as i64,
                bottom_right.y.round() as i64,
            ]
        };
        match action {
            ComputerUseAction::Zoom {
                region,
                save_to_disk,
            } => ComputerUseAction::Zoom {
                region: scale_region(*region),
                save_to_disk: *save_to_disk,
            },
            ComputerUseAction::Click {
                button,
                count,
                coordinate,
                modifiers,
            } => ComputerUseAction::Click {
                button: *button,
                count: *count,
                coordinate: scale(*coordinate),
                modifiers: modifiers.clone(),
            },
            ComputerUseAction::Scroll {
                coordinate,
                direction,
                amount,
            } => ComputerUseAction::Scroll {
                coordinate: scale(*coordinate),
                direction: *direction,
                amount: *amount,
            },
            ComputerUseAction::Drag {
                start_coordinate,
                coordinate,
            } => ComputerUseAction::Drag {
                start_coordinate: start_coordinate.map(scale),
                coordinate: scale(*coordinate),
            },
            ComputerUseAction::MouseMove { coordinate } => ComputerUseAction::MouseMove {
                coordinate: scale(*coordinate),
            },
            _ => action.clone(),
        }
    }

    fn validate_pixel_staleness(
        &self,
        tool_name: &str,
        action: &ComputerUseAction,
    ) -> Option<ComputerUseToolCallOutput> {
        let Some(coordinate) = hit_test_coordinate(action) else {
            return None;
        };
        if !matches!(
            action,
            ComputerUseAction::Click {
                button: ComputerUseMouseButton::Left,
                count: 1,
                ..
            }
        ) {
            return None;
        }
        let (last_screenshot, selected_display_id, allowed_bundle_ids) = {
            let state = self.state.lock();
            (
                state.last_screenshot.clone(),
                state.selected_display_id,
                state
                    .allowed_apps
                    .iter()
                    .map(|grant| grant.bundle_id.clone())
                    .collect::<Vec<_>>(),
            )
        };
        let result = self.provider.validate_pixel_staleness(
            coordinate,
            last_screenshot.as_ref(),
            selected_display_id,
            &allowed_bundle_ids,
        );
        if result.valid {
            return None;
        }
        Some(ComputerUseToolCallOutput::error_text(
            result.warning.unwrap_or_else(|| {
                "Screen content at the target location changed since the last screenshot. Take a new screenshot before clicking.".to_string()
            }),
            "pixel_stale",
            tool_name,
        ))
    }

    fn validate_runtime_gate(
        &self,
        tool_name: &str,
        action: &ComputerUseAction,
        permissions: &ComputerUseOsPermissions,
    ) -> Option<ComputerUseToolCallOutput> {
        if !permissions_satisfy_gate(permissions, self.provider.platform())
            && !matches!(action, ComputerUseAction::ListGrantedApplications)
        {
            return Some(ComputerUseToolCallOutput::error_text(
                format!(
                    "Accessibility and Screen Recording permissions are required. accessibility={}, screenRecording={}.",
                    permissions.accessibility.as_str(),
                    permissions.screen_recording.as_str()
                ),
                "tcc_not_granted",
                tool_name,
            ));
        }
        if let Some(lock) = self.provider.cu_lock_state() {
            if lock.holder.is_some() && !lock.is_self {
                return Some(ComputerUseToolCallOutput::error_text(
                    format!(
                        "Another Poem session is currently using the computer: {}.",
                        lock.holder.unwrap_or_else(|| "unknown".to_string())
                    ),
                    "cu_lock_held",
                    tool_name,
                ));
            }
            if lock.holder.is_none() && !defers_lock_acquire(action) {
                if let Err(error) = self.provider.acquire_cu_lock() {
                    return Some(ComputerUseToolCallOutput::error_text(
                        format!("Failed to acquire Computer Use lock: {error}"),
                        "cu_lock_held",
                        tool_name,
                    ));
                }
                self.state.lock().cu_lock_acquired = true;
            }
        }
        None
    }

    fn validate_access_runtime_gate(
        &self,
        tool_name: &str,
        teach_mode: bool,
    ) -> Option<ComputerUseToolCallOutput> {
        if let Some(lock) = self.provider.cu_lock_state() {
            if lock.holder.is_some() && !lock.is_self {
                return Some(ComputerUseToolCallOutput::error_text(
                    format!(
                        "Another Poem session is currently using the computer: {}.",
                        lock.holder.unwrap_or_else(|| "unknown".to_string())
                    ),
                    "cu_lock_held",
                    tool_name,
                ));
            }
            if lock.holder.is_none() && teach_mode {
                if let Err(error) = self.provider.acquire_cu_lock() {
                    return Some(ComputerUseToolCallOutput::error_text(
                        format!("Failed to acquire Computer Use lock: {error}"),
                        "cu_lock_held",
                        tool_name,
                    ));
                }
                self.state.lock().cu_lock_acquired = true;
            }
        }
        None
    }

    fn prepare_input_action(
        &self,
        tool_name: &str,
        action_kind: ComputerUseActionKind,
    ) -> Option<ComputerUseToolCallOutput> {
        let (allowed_bundle_ids, selected_display_id, frontmost_tier) = {
            let state = self.state.lock();
            let frontmost_tier = self
                .provider
                .frontmost_app()
                .as_ref()
                .and_then(|app| grant_tier_for_app(&state.allowed_apps, app));
            (
                state
                    .allowed_apps
                    .iter()
                    .map(|grant| grant.bundle_id.clone())
                    .collect::<Vec<_>>(),
                state.selected_display_id,
                frontmost_tier,
            )
        };
        match self
            .provider
            .prepare_for_action(&allowed_bundle_ids, selected_display_id)
        {
            Ok(hidden) => {
                if !hidden.is_empty() {
                    self.state.lock().hidden_apps.extend(hidden);
                }
            }
            Err(error) => {
                return Some(ComputerUseToolCallOutput::error_text(
                    format!("prepareForAction failed: {error}"),
                    "executor_threw",
                    tool_name,
                ));
            }
        }
        if matches!(
            action_kind,
            ComputerUseActionKind::Mouse | ComputerUseActionKind::MouseFull
        ) {
            self.sync_clipboard_guard(matches!(frontmost_tier, Some(ComputerUseAppTier::Click)));
        }
        None
    }

    fn sync_clipboard_guard(&self, frontmost_is_click_tier: bool) {
        if !frontmost_is_click_tier {
            let clipboard_stash = self.state.lock().clipboard_stash.clone();
            if let Some(text) = clipboard_stash {
                if self.provider.write_clipboard_text(&text).is_ok() {
                    self.state.lock().clipboard_stash = None;
                }
            }
            return;
        }
        let mut state = self.state.lock();
        if state.clipboard_stash.is_none() {
            state.clipboard_stash = self.provider.read_clipboard_text().or(Some(String::new()));
        }
        drop(state);
        let _ = self.provider.write_clipboard_text("");
    }

    fn frontmost_tier(&self) -> Option<ComputerUseAppTier> {
        let allowed_apps = self.state.lock().allowed_apps.clone();
        self.provider
            .frontmost_app()
            .as_ref()
            .and_then(|app| grant_tier_for_app(&allowed_apps, app))
    }

    fn sync_clipboard_guard_for_frontmost(&self) {
        self.sync_clipboard_guard(self.frontmost_tier() == Some(ComputerUseAppTier::Click));
    }

    fn type_options_for_text(&self, text: &str) -> ComputerUseTypeOptions {
        let flags = self.state.lock().flags;
        let via_clipboard = flags.clipboard_write
            && (text.contains('\n')
                || (self.provider.platform() == ComputerUsePlatform::Darwin
                    && text.chars().count() > 1));
        ComputerUseTypeOptions { via_clipboard }
    }

    fn validate_zoom_region(
        &self,
        tool_name: &str,
        region: [i64; 4],
    ) -> Option<ComputerUseToolCallOutput> {
        let state = self.state.lock();
        let Some(snapshot) = &state.last_screenshot else {
            return Some(ComputerUseToolCallOutput::error_text(
                "zoom requires a prior screenshot.",
                "state_conflict",
                tool_name,
            ));
        };
        if !snapshot.is_valid() {
            return Some(ComputerUseToolCallOutput::error_text(
                "last screenshot dimensions are invalid.",
                "state_conflict",
                tool_name,
            ));
        }
        if region[0] < 0
            || region[1] < 0
            || region[2] <= region[0]
            || region[3] <= region[1]
            || region[2] as f64 > snapshot.width
            || region[3] as f64 > snapshot.height
        {
            return Some(ComputerUseToolCallOutput::error_text(
                "zoom region must be inside the most recent screenshot.",
                "bad_args",
                tool_name,
            ));
        }
        None
    }

    fn update_state_after_successful_action(
        &self,
        action: &ComputerUseAction,
        output: &ComputerUseToolCallOutput,
    ) {
        match action {
            ComputerUseAction::Screenshot { .. } => {
                if let Some(snapshot) = screenshot_snapshot_from_output(output) {
                    self.state.lock().last_screenshot = Some(snapshot);
                }
            }
            ComputerUseAction::SwitchDisplay { display } => {
                let _ = display;
            }
            ComputerUseAction::MouseMove { .. } | ComputerUseAction::Scroll { .. } => {
                let mut state = self.state.lock();
                if state.mouse_button_held {
                    state.mouse_moved_since_down = true;
                }
            }
            _ => {}
        }
    }

    fn resolve_and_pin_display(&self, tool_name: &str, display: &str) -> ComputerUseToolCallOutput {
        if display.eq_ignore_ascii_case("auto") {
            let mut state = self.state.lock();
            state.selected_display_id = None;
            state.display_pinned_by_model = false;
            return ComputerUseToolCallOutput::text(
                "Returned to automatic monitor selection. Call screenshot to continue.",
            );
        }

        let displays = match self.provider.list_displays() {
            Ok(displays) => displays,
            Err(error) => {
                return ComputerUseToolCallOutput::error_text(
                    format!("Failed to enumerate displays: {error}"),
                    "display_error",
                    tool_name,
                );
            }
        };
        if displays.len() < 2 {
            return ComputerUseToolCallOutput::error_text(
                "Only one monitor is connected. There is nothing to switch to.",
                "bad_args",
                tool_name,
            );
        }

        let labels = unique_display_labels(&displays);
        let wanted = display.to_ascii_lowercase();
        let numeric_id = display.parse::<i64>().ok();
        let target = displays.iter().find(|geometry| {
            geometry.display_id == numeric_id
                || geometry
                    .display_id
                    .and_then(|id| labels.get(&id))
                    .map(|label| label.eq_ignore_ascii_case(&wanted))
                    .unwrap_or(false)
        });
        let Some(target) = target else {
            let available = displays
                .iter()
                .filter_map(|geometry| geometry.display_id.and_then(|id| labels.get(&id)))
                .map(|label| format!("\"{label}\""))
                .collect::<Vec<_>>()
                .join(", ");
            return ComputerUseToolCallOutput::error_text(
                format!(
                    "No monitor named \"{display}\" is connected. Available monitors: {available}."
                ),
                "bad_args",
                tool_name,
            );
        };
        let Some(display_id) = target.display_id else {
            return ComputerUseToolCallOutput::error_text(
                format!("No monitor named \"{display}\" is connected."),
                "bad_args",
                tool_name,
            );
        };
        let label = labels
            .get(&display_id)
            .cloned()
            .unwrap_or_else(|| format!("display {display_id}"));
        let mut state = self.state.lock();
        state.selected_display_id = Some(display_id);
        state.display_pinned_by_model = true;
        ComputerUseToolCallOutput::text(format!(
            "Switched to monitor \"{label}\". Call screenshot to see it."
        ))
    }

    fn validate_nested_action(
        &self,
        tool_name: &str,
        action: &ComputerUseAction,
    ) -> Option<ComputerUseToolCallOutput> {
        let (flags, mouse_button_held, mouse_moved_since_down, allowed_apps) = {
            let state = self.state.lock();
            (
                state.flags,
                state.mouse_button_held,
                state.mouse_moved_since_down,
                state.allowed_apps.clone(),
            )
        };
        if let Some(message) = missing_grant_flag_message(action, flags, self.provider.platform()) {
            return Some(ComputerUseToolCallOutput::error_text(
                message,
                "grant_flag_required",
                tool_name,
            ));
        }
        if let Some((frontmost_kind, hit_kind)) =
            action_gate_kinds_for_state(action, mouse_button_held, mouse_moved_since_down)
        {
            if let Some(error) = validate_frontmost_tier(
                &allowed_apps,
                self.provider.frontmost_app(),
                frontmost_kind,
                tool_name,
            ) {
                return Some(error);
            }
            if let (Some(coordinate), Some(hit_kind)) = (hit_test_coordinate(action), hit_kind) {
                if let Some(error) = self.validate_hit_test_tier_for_target(
                    allowed_apps.clone(),
                    self.provider.app_under_point(coordinate),
                    hit_kind,
                    tool_name,
                ) {
                    return Some(error);
                }
            }
            if let ComputerUseAction::Drag {
                start_coordinate,
                coordinate,
            } = action
            {
                if let Some(error) =
                    self.validate_drag_endpoint_gates(tool_name, *start_coordinate, *coordinate)
                {
                    return Some(error);
                }
            }
        }
        if action_requires_allowlist(action) && allowed_apps.is_empty() {
            return Some(ComputerUseToolCallOutput::error_text(
                allowlist_empty_message(action),
                "allowlist_empty",
                tool_name,
            ));
        }
        None
    }

    fn validate_hit_test_tier_for_target(
        &self,
        grants: Vec<ComputerUseAppGrant>,
        target: Option<ComputerUseDetectedApp>,
        action_kind: ComputerUseActionKind,
        tool_name: &str,
    ) -> Option<ComputerUseToolCallOutput> {
        let target = target?;
        let target_tier = grant_tier_for_app(&grants, &target);
        if matches!(target_tier, Some(ComputerUseAppTier::Click)) {
            self.sync_clipboard_guard(true);
        }
        validate_hit_test_tier(&grants, Some(target), action_kind, tool_name)
    }

    fn validate_drag_endpoint_gates(
        &self,
        tool_name: &str,
        start_coordinate: Option<ComputerUseCoordinate>,
        coordinate: ComputerUseCoordinate,
    ) -> Option<ComputerUseToolCallOutput> {
        let from = match start_coordinate {
            Some(coordinate) => coordinate,
            None => {
                let output = self
                    .provider
                    .perform_action(&ComputerUseAction::CursorPosition);
                if output.is_error {
                    return Some(output);
                }
                let Some(cursor) = cursor_position_from_output(&output) else {
                    return Some(ComputerUseToolCallOutput::error_text(
                        "cursor_position did not return logical coordinates for drag start.",
                        "executor_threw",
                        tool_name,
                    ));
                };
                cursor
            }
        };
        let allowed_apps = self.state.lock().allowed_apps.clone();
        if let Some(error) = self.validate_hit_test_tier_for_target(
            allowed_apps.clone(),
            self.provider.app_under_point(from),
            ComputerUseActionKind::Mouse,
            tool_name,
        ) {
            return Some(error);
        }
        self.validate_hit_test_tier_for_target(
            allowed_apps,
            self.provider.app_under_point(coordinate),
            ComputerUseActionKind::MouseFull,
            tool_name,
        )
    }

    fn action_gate_kinds(
        &self,
        action: &ComputerUseAction,
    ) -> Option<(ComputerUseActionKind, Option<ComputerUseActionKind>)> {
        let state = self.state.lock();
        action_gate_kinds_for_state(
            action,
            state.mouse_button_held,
            state.mouse_moved_since_down,
        )
    }
}

fn merge_requested_apps_into_state(
    state: &mut ComputerUseSessionState,
    request: &ComputerUseAccessRequest,
) {
    state.flags.clipboard_read |= request.flags.clipboard_read;
    state.flags.clipboard_write |= request.flags.clipboard_write;
    state.flags.system_key_combos |= request.flags.system_key_combos;
    state.teach_mode_active |= request.teach_mode
        && (!request.apps_for_dialog.is_empty() || !request.skip_dialog_grants.is_empty());
    for grant in &request.skip_dialog_grants {
        if !state
            .allowed_apps
            .iter()
            .any(|existing| existing.bundle_id == grant.bundle_id)
        {
            state.allowed_apps.push(grant.clone());
        }
    }
    let fallback_grants = if request.apps_for_dialog.is_empty() {
        request
            .apps
            .iter()
            .filter(|app| !is_policy_denied_app(Some(app), app))
            .map(|app| ComputerUseAppGrant {
                display_name: app.clone(),
                bundle_id: app.clone(),
                tier: get_default_tier_for_app(Some(app), app)
                    .as_str()
                    .to_string(),
            })
            .collect::<Vec<_>>()
    } else {
        request
            .apps_for_dialog
            .iter()
            .filter_map(|app| {
                app.resolved.as_ref().map(|resolved| ComputerUseAppGrant {
                    display_name: resolved.display_name.clone(),
                    bundle_id: resolved.bundle_id.clone(),
                    tier: app.proposed_tier.clone(),
                })
            })
            .collect::<Vec<_>>()
    };
    for grant in fallback_grants {
        if state
            .allowed_apps
            .iter()
            .any(|existing| existing.bundle_id == grant.bundle_id)
        {
            continue;
        }
        state.allowed_apps.push(grant);
    }
}

fn build_access_request_for_provider<P: ComputerUseDesktopProvider>(
    provider: &P,
    state: &ComputerUseSessionState,
    request: &ComputerUseAccessRequest,
) -> ComputerUseAccessRequest {
    let requested: Vec<String> = request.apps.clone();
    let installed = provider.installed_apps_for_request(&requested);
    let user_denied = provider
        .user_denied_bundle_ids()
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    let mut enriched = request.clone();
    enriched.apps_for_dialog.clear();
    enriched.skip_dialog_grants.clear();
    enriched.policy_denied.clear();
    enriched.user_denied.clear();
    enriched.not_installed.clear();
    enriched.will_hide.clear();
    enriched.auto_unhide_enabled = None;
    enriched.window_locations.clear();

    let mut visible_bundle_ids = state
        .allowed_apps
        .iter()
        .map(|grant| grant.bundle_id.clone())
        .collect::<Vec<_>>();

    for app in &request.apps {
        let resolved = resolve_requested_app(app, &installed);
        let display_name = resolved
            .as_ref()
            .map(|app| app.display_name.as_str())
            .unwrap_or(app.as_str());
        let bundle_id = resolved
            .as_ref()
            .map(|app| app.bundle_id.as_str())
            .unwrap_or(app.as_str());

        if is_policy_denied_app(Some(bundle_id), display_name) {
            enriched.policy_denied.push(ComputerUseAccessDeniedApp {
                requested_name: app.clone(),
                display_name: display_name.to_string(),
                bundle_id: resolved.as_ref().map(|app| app.bundle_id.clone()),
                reason: "policy_denied".to_string(),
            });
            continue;
        }

        if resolved.is_none() && !installed.is_empty() {
            enriched.not_installed.push(ComputerUseAccessDeniedApp {
                requested_name: app.clone(),
                display_name: display_name.to_string(),
                bundle_id: looks_like_bundle_id(app).then(|| app.clone()),
                reason: "not_installed".to_string(),
            });
            continue;
        }

        if resolved
            .as_ref()
            .is_some_and(|app| user_denied.contains(&app.bundle_id))
        {
            enriched.user_denied.push(ComputerUseAccessDeniedApp {
                requested_name: app.clone(),
                display_name: display_name.to_string(),
                bundle_id: resolved.as_ref().map(|app| app.bundle_id.clone()),
                reason: "user_denied".to_string(),
            });
            continue;
        }

        let already_granted = state.allowed_apps.iter().any(|grant| {
            grant.bundle_id == bundle_id || grant.display_name.eq_ignore_ascii_case(display_name)
        });
        if already_granted {
            if let Some(existing) = state.allowed_apps.iter().find(|grant| {
                grant.bundle_id == bundle_id
                    || grant.display_name.eq_ignore_ascii_case(display_name)
            }) {
                enriched.skip_dialog_grants.push(existing.clone());
            }
        } else if resolved.is_some() || installed.is_empty() {
            visible_bundle_ids.push(bundle_id.to_string());
        }

        let proposed_tier = get_default_tier_for_app(Some(bundle_id), display_name);
        if resolved.is_some() || installed.is_empty() {
            enriched
                .apps_for_dialog
                .push(ComputerUseResolvedAppRequest {
                    requested_name: app.clone(),
                    resolved: resolved.or_else(|| {
                        installed.is_empty().then(|| ComputerUseInstalledApp {
                            display_name: app.clone(),
                            bundle_id: app.clone(),
                            path: None,
                            icon_data_url: None,
                        })
                    }),
                    is_sentinel: proposed_tier == ComputerUseAppTier::Click,
                    already_granted,
                    proposed_tier: proposed_tier.as_str().to_string(),
                });
        }
    }

    enriched
        .apps_for_dialog
        .retain(|request| !request.already_granted);
    enriched.will_hide = provider.preview_hide_set(&visible_bundle_ids, state.selected_display_id);
    if !enriched.will_hide.is_empty() {
        enriched.auto_unhide_enabled = provider.auto_unhide_enabled();
    }
    enriched.window_locations = provider.window_locations(&visible_bundle_ids);
    enriched
}

fn access_request_needs_permission_dialog(request: &ComputerUseAccessRequest) -> bool {
    !request.apps_for_dialog.is_empty()
        || request.flags.clipboard_read
        || request.flags.clipboard_write
        || request.flags.system_key_combos
}

fn resolve_requested_app(
    requested: &str,
    installed: &[ComputerUseInstalledApp],
) -> Option<ComputerUseInstalledApp> {
    let exact = |app: &&ComputerUseInstalledApp| {
        (looks_like_bundle_id(requested) && app.bundle_id == requested)
            || app.display_name.eq_ignore_ascii_case(requested)
    };
    if let Some(app) = installed.iter().find(exact) {
        return Some(app.clone());
    }
    // Windows lists a running app as `Notepad.exe` and a packaged one as `Windows 记事本`
    // (`Microsoft.WindowsNotepad_...`), so the name a model naturally asks for (`Notepad`) never
    // matches exactly. Fall back to the executable stem and to the packaged app's own name. Only
    // a whole-name match counts, never a substring.
    let wanted = bare_executable_stem(requested)
        .unwrap_or_else(|| requested.trim().to_string())
        .to_ascii_lowercase();
    if wanted.is_empty() || looks_like_bundle_id(requested) {
        return None;
    }
    installed
        .iter()
        .find(|app| {
            let stem = bare_executable_stem(&app.display_name)
                .unwrap_or_else(|| app.display_name.clone())
                .to_ascii_lowercase();
            stem == wanted || packaged_app_name(&app.bundle_id).is_some_and(|name| name == wanted)
        })
        .cloned()
}

/// Name inside a packaged-app id: `Microsoft.WindowsNotepad_8wekyb3d8bbwe` gives `notepad`.
fn packaged_app_name(bundle_id: &str) -> Option<String> {
    let (identity, publisher) = bundle_id.split_once('_')?;
    if publisher.is_empty() {
        return None;
    }
    let name = identity.rsplit('.').next()?.to_ascii_lowercase();
    let name = name.strip_prefix("windows").unwrap_or(&name);
    (!name.is_empty()).then(|| name.to_string())
}

/// Stem of a bare executable name: `notepad.exe` gives `notepad`. Returns `None` for a path
/// (any backslash, slash, or colon) or for anything that is not a `.exe` name.
fn bare_executable_stem(app: &str) -> Option<String> {
    if app.contains(['\\', '/', ':']) {
        return None;
    }
    let (stem, extension) = app.rsplit_once('.')?;
    (!stem.is_empty() && extension.eq_ignore_ascii_case("exe")).then(|| stem.to_string())
}

fn looks_like_bundle_id(value: &str) -> bool {
    let mut parts = value.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    let Some(second) = parts.next() else {
        return false;
    };
    !first.is_empty()
        && !second.is_empty()
        && !value.contains(' ')
        && !value.contains('/')
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ComputerUseDeniedCategory {
    Browser,
    Terminal,
    Trading,
}

/// Whether the OS permission state allows desktop actions on `platform`.
///
/// Accessibility and Screen Recording are macOS (TCC) permissions, so macOS and unknown
/// platforms still require both to be explicitly granted. Windows has no such permission: the
/// driver drives windows through UI Automation, which needs no grant, and reports it as
/// available. There an `unknown` state means the status query did not answer, not that access
/// was refused, so it must not block the tools. An explicit `denied` still does.
fn permissions_satisfy_gate(
    permissions: &ComputerUseOsPermissions,
    platform: ComputerUsePlatform,
) -> bool {
    effective_os_permissions(*permissions, platform).all_granted()
}

/// The permission state the runtime acts on. On Windows an `unknown` state (the status query did
/// not answer) is treated as granted, because there is nothing to grant; `denied` is kept. Other
/// platforms are unchanged and stay fail-closed.
fn effective_os_permissions(
    permissions: ComputerUseOsPermissions,
    platform: ComputerUsePlatform,
) -> ComputerUseOsPermissions {
    if platform != ComputerUsePlatform::Win32 {
        return permissions;
    }
    let lift = |state| match state {
        ComputerUseOsPermissionState::Unknown => ComputerUseOsPermissionState::Granted,
        other => other,
    };
    ComputerUseOsPermissions {
        accessibility: lift(permissions.accessibility),
        screen_recording: lift(permissions.screen_recording),
    }
}

fn category_to_tier(category: Option<ComputerUseDeniedCategory>) -> ComputerUseAppTier {
    match category {
        // 浏览器默认给完整操作权限（用户在应用内授权弹窗里能看到并确认）；交易类仍然只读。
        Some(ComputerUseDeniedCategory::Browser) => ComputerUseAppTier::Full,
        Some(ComputerUseDeniedCategory::Trading) => ComputerUseAppTier::Read,
        Some(ComputerUseDeniedCategory::Terminal) => ComputerUseAppTier::Click,
        None => ComputerUseAppTier::Full,
    }
}

fn restrict_tier_to_default(
    requested: ComputerUseAppTier,
    default: ComputerUseAppTier,
) -> ComputerUseAppTier {
    match default {
        ComputerUseAppTier::Read => ComputerUseAppTier::Read,
        ComputerUseAppTier::Click => match requested {
            ComputerUseAppTier::Read => ComputerUseAppTier::Read,
            ComputerUseAppTier::Click | ComputerUseAppTier::Full => ComputerUseAppTier::Click,
        },
        ComputerUseAppTier::Full => requested,
    }
}

fn get_default_tier_for_app(bundle_id: Option<&str>, display_name: &str) -> ComputerUseAppTier {
    category_to_tier(get_denied_category_for_app(bundle_id, display_name))
}

fn get_denied_category_for_app(
    bundle_id: Option<&str>,
    display_name: &str,
) -> Option<ComputerUseDeniedCategory> {
    if let Some(bundle_id) = bundle_id {
        if BROWSER_BUNDLE_IDS.contains(&bundle_id) {
            return Some(ComputerUseDeniedCategory::Browser);
        }
        if TERMINAL_BUNDLE_IDS.contains(&bundle_id) {
            return Some(ComputerUseDeniedCategory::Terminal);
        }
        if TRADING_BUNDLE_IDS.contains(&bundle_id) {
            return Some(ComputerUseDeniedCategory::Trading);
        }
    }
    let lower = display_name.to_ascii_lowercase();
    if TRADING_NAME_SUBSTRINGS
        .iter()
        .any(|substring| lower.contains(substring))
    {
        return Some(ComputerUseDeniedCategory::Trading);
    }
    if BROWSER_NAME_SUBSTRINGS
        .iter()
        .any(|substring| lower.contains(substring))
    {
        return Some(ComputerUseDeniedCategory::Browser);
    }
    if TERMINAL_NAME_SUBSTRINGS
        .iter()
        .any(|substring| lower.contains(substring))
    {
        return Some(ComputerUseDeniedCategory::Terminal);
    }
    None
}

fn is_policy_denied_app(bundle_id: Option<&str>, display_name: &str) -> bool {
    if let Some(bundle_id) = bundle_id {
        if POLICY_DENIED_BUNDLE_IDS.contains(&bundle_id) {
            return true;
        }
    }
    let lower = display_name.to_ascii_lowercase();
    POLICY_DENIED_NAME_SUBSTRINGS
        .iter()
        .any(|substring| lower.contains(substring))
}

fn access_app_request_value(app: &str) -> Value {
    let tier = get_default_tier_for_app(Some(app), app);
    json!({
        "bundleId": app,
        "displayName": app,
        "alreadyGranted": false,
        "proposedTier": tier.as_str()
    })
}

fn resolved_access_app_request_value(app: &ComputerUseResolvedAppRequest) -> Value {
    json!({
        "requestedName": app.requested_name,
        "resolved": app.resolved.as_ref().map(|resolved| json!({
            "displayName": resolved.display_name,
            "bundleId": resolved.bundle_id,
            "path": resolved.path,
            "iconDataUrl": resolved.icon_data_url
        })),
        "isSentinel": app.is_sentinel,
        "alreadyGranted": app.already_granted,
        "proposedTier": app.proposed_tier
    })
}

fn access_policy_denied_value(app: &str) -> Value {
    json!({
        "bundleId": app,
        "displayName": app,
        "reason": "policy_denied"
    })
}

fn access_denied_app_value(app: &ComputerUseAccessDeniedApp) -> Value {
    json!({
        "requestedName": app.requested_name,
        "displayName": app.display_name,
        "bundleId": app.bundle_id,
        "reason": app.reason
    })
}

fn denied_apps_with_guidance(
    apps: &[ComputerUseAccessDeniedApp],
    guidance: impl FnOnce(&[ComputerUseAccessDeniedApp]) -> String,
) -> Option<Value> {
    (!apps.is_empty()).then(|| {
        json!({
            "apps": apps.iter().map(access_denied_app_value).collect::<Vec<_>>(),
            "guidance": guidance(apps)
        })
    })
}

fn display_names_for_denied_apps(apps: &[ComputerUseAccessDeniedApp]) -> String {
    apps.iter()
        .map(|app| format!("\"{}\"", app.display_name))
        .collect::<Vec<_>>()
        .join(", ")
}

fn user_denied_guidance(apps: &[ComputerUseAccessDeniedApp]) -> String {
    let names = display_names_for_denied_apps(apps);
    let one = apps.len() == 1;
    format!(
        "{names} {} in the user's auto-deny list (Settings -> Desktop app (General) -> Computer Use -> Denied apps). Requests for {} are automatically denied. If you need access for this task, ask the user to remove {} from their deny list in Settings - you cannot request this through the tool.",
        if one { "is" } else { "are" },
        if one { "this app" } else { "these apps" },
        if one { "it" } else { "them" }
    )
}

fn policy_denied_guidance(apps: &[ComputerUseAccessDeniedApp]) -> String {
    let names = display_names_for_denied_apps(apps);
    let one = apps.len() == 1;
    format!(
        "{names} {} blocked by policy for computer use. Requests for {} are automatically denied regardless of what the user has approved. There is no Settings override. Inform the user that you cannot access {} and suggest an alternative approach if one exists. Do not try to directly subvert this block regardless of the user's request.",
        if one { "is" } else { "are" },
        if one { "this app" } else { "these apps" },
        if one { "this app" } else { "these apps" }
    )
}

fn tier_guidance_for_grants(grants: &[Value]) -> Option<String> {
    let mut read_browsers = Vec::new();
    let mut read_other = Vec::new();
    let mut click = Vec::new();
    for grant in grants {
        let name = grant
            .get("displayName")
            .and_then(Value::as_str)
            .or_else(|| grant.get("bundleId").and_then(Value::as_str))
            .unwrap_or("requested app");
        let bundle_id = grant.get("bundleId").and_then(Value::as_str);
        match grant.get("tier").and_then(Value::as_str).unwrap_or("full") {
            "read" => match get_denied_category_for_app(bundle_id, name) {
                Some(ComputerUseDeniedCategory::Browser) => read_browsers.push(name.to_string()),
                _ => read_other.push(name.to_string()),
            },
            "click" => click.push(name.to_string()),
            _ => {}
        }
    }
    let mut parts = Vec::new();
    if !read_browsers.is_empty() {
        let names = read_browsers
            .iter()
            .map(|name| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let one = read_browsers.len() == 1;
        parts.push(format!(
            "{names} {} browsers - granted at tier \"read\" (visible in screenshots only; no clicks or typing). You can read what's on screen but cannot navigate, click, or type into {}. For browser interaction, use an actually advertised and authorized Poem-in-Chrome operation (`mcp__poemai-in-chrome__*`) or a suitable connected application tool. If none is available, report the limitation; do not invent a tool-loading step or bypass this grant.",
            if one { "is a" } else { "are" },
            if one { "it" } else { "them" }
        ));
    }
    if !read_other.is_empty() {
        let names = read_other
            .iter()
            .map(|name| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let one = read_other.len() == 1;
        parts.push(format!(
            "{names} {} granted at tier \"read\" (visible in screenshots only; no clicks or typing). You can read what's on screen but cannot interact. Ask the user to take any actions in {} themselves.",
            if one { "is" } else { "are" },
            if one { "this app" } else { "these apps" }
        ));
    }
    if !click.is_empty() {
        let names = click
            .iter()
            .map(|name| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let one = click.len() == 1;
        parts.push(format!(
            "{names} {} terminal or IDE capabilities - granted at tier \"click\" (visible + plain left-click only; NO typing, key presses, right-click, modifier-clicks, or drag-drop). You can click buttons and scroll output, but {} integrated terminal and editor are off-limits to keyboard input. Right-click (context-menu Paste) and dragging text onto {} require tier \"full\". For shell commands within the user task, use an actually advertised native Shell, Bash or PowerShell tool with its own permissions. A desktop grant does not authorize shell access or a bypass of this restriction.",
            if one { "has" } else { "have" },
            if one { "its" } else { "their" },
            if one { "it" } else { "them" }
        ));
    }
    (!parts.is_empty()).then(|| {
        format!(
            "{}\n\nDo not bypass these restrictions using shell commands, AppleScript, accessibility APIs, browser automation, clipboard tricks, or other tools. If an action is blocked by the tier, ask the user to do it or use a safer MCP/tool path explicitly intended for that app.",
            parts.join("\n\n")
        )
    })
}

fn normalize_permission_grant_value(grant: &Value) -> Option<Value> {
    let (bundle_id, display_name, tier) = if let Some(bundle_id) = grant.as_str() {
        (
            bundle_id,
            bundle_id,
            get_default_tier_for_app(Some(bundle_id), bundle_id),
        )
    } else {
        let bundle_id = grant
            .get("bundleId")
            .or_else(|| grant.get("bundle_id"))
            .and_then(Value::as_str)?;
        let display_name = grant
            .get("displayName")
            .or_else(|| grant.get("display_name"))
            .and_then(Value::as_str)
            .unwrap_or(bundle_id);
        let default_tier = get_default_tier_for_app(Some(bundle_id), display_name);
        let requested_tier = grant
            .get("tier")
            .and_then(Value::as_str)
            .map(ComputerUseAppTier::from_str)
            .unwrap_or(default_tier);
        let tier = restrict_tier_to_default(requested_tier, default_tier);
        (bundle_id, display_name, tier)
    };
    if is_policy_denied_app(Some(bundle_id), display_name) {
        return None;
    }
    Some(json!({
        "bundleId": bundle_id,
        "displayName": display_name,
        "tier": tier.as_str()
    }))
}

fn normalize_permission_grants(response: &Value) -> (Vec<Value>, Vec<Value>) {
    let mut granted = Vec::new();
    let mut policy_denied = Vec::new();
    for grant in response
        .get("granted")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let bundle_id = grant
            .as_str()
            .or_else(|| {
                grant
                    .get("bundleId")
                    .or_else(|| grant.get("bundle_id"))
                    .and_then(Value::as_str)
            })
            .unwrap_or_default();
        let display_name = grant
            .get("displayName")
            .or_else(|| grant.get("display_name"))
            .and_then(Value::as_str)
            .unwrap_or(bundle_id);
        if is_policy_denied_app(Some(bundle_id), display_name) {
            policy_denied.push(access_policy_denied_value(display_name));
            continue;
        }
        if let Some(normalized) = normalize_permission_grant_value(grant) {
            granted.push(normalized);
        }
    }
    (granted, policy_denied)
}

fn merge_access_output_into_state(
    state: &mut ComputerUseSessionState,
    request: &ComputerUseAccessRequest,
    output: &ComputerUseToolCallOutput,
) -> bool {
    let Some(text) = output
        .content
        .first()
        .and_then(|value| value.get("text"))
        .and_then(Value::as_str)
    else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let Some(granted) = value.get("granted").and_then(Value::as_array) else {
        return false;
    };
    state.flags.clipboard_read |= value
        .get("flags")
        .or_else(|| value.get("grantFlags"))
        .and_then(|flags| {
            flags
                .get("clipboard_read")
                .or_else(|| flags.get("clipboardRead"))
        })
        .and_then(Value::as_bool)
        .unwrap_or(request.flags.clipboard_read);
    state.flags.clipboard_write |= value
        .get("flags")
        .or_else(|| value.get("grantFlags"))
        .and_then(|flags| {
            flags
                .get("clipboard_write")
                .or_else(|| flags.get("clipboardWrite"))
        })
        .and_then(Value::as_bool)
        .unwrap_or(request.flags.clipboard_write);
    state.flags.system_key_combos |= value
        .get("flags")
        .or_else(|| value.get("grantFlags"))
        .and_then(|flags| {
            flags
                .get("system_key_combos")
                .or_else(|| flags.get("systemKeyCombos"))
        })
        .and_then(Value::as_bool)
        .unwrap_or(request.flags.system_key_combos);
    state.teach_mode_active |= request.teach_mode
        && value
            .get("teachModeActive")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    for grant in granted {
        let Some(normalized) = normalize_permission_grant_value(grant) else {
            continue;
        };
        let Some(bundle_id) = normalized.get("bundleId").and_then(Value::as_str) else {
            continue;
        };
        // Host-side guard: never add an app the request did not name (skip_dialog_grants are already held).
        let bundle_key = bundle_id.trim().to_lowercase();
        let already_held = request
            .skip_dialog_grants
            .iter()
            .any(|grant| grant.bundle_id.trim().to_lowercase() == bundle_key);
        if !already_held && !requested_app_identifiers(request).contains(&bundle_key) {
            continue;
        }
        let display_name = normalized
            .get("displayName")
            .and_then(Value::as_str)
            .unwrap_or(bundle_id);
        let tier = normalized
            .get("tier")
            .and_then(Value::as_str)
            .unwrap_or("full");
        if state
            .allowed_apps
            .iter()
            .any(|existing| existing.bundle_id == bundle_id)
        {
            continue;
        }
        state.allowed_apps.push(ComputerUseAppGrant {
            display_name: display_name.to_string(),
            bundle_id: bundle_id.to_string(),
            tier: tier.to_string(),
        });
    }
    true
}

fn permission_request_payload(
    request: &ComputerUseAccessRequest,
    permissions: &ComputerUseOsPermissions,
    screenshot_filtering: &str,
) -> Value {
    let apps = if request.apps_for_dialog.is_empty() {
        request
            .apps
            .iter()
            .filter(|app| !is_policy_denied_app(Some(app), app))
            .map(|app| access_app_request_value(app))
            .collect::<Vec<_>>()
    } else {
        request
            .apps_for_dialog
            .iter()
            .map(resolved_access_app_request_value)
            .collect::<Vec<_>>()
    };
    let mut policy_denied = request
        .policy_denied
        .iter()
        .map(access_denied_app_value)
        .collect::<Vec<_>>();
    if policy_denied.is_empty() {
        policy_denied.extend(
            request
                .apps
                .iter()
                .filter(|app| is_policy_denied_app(Some(app), app))
                .map(|app| access_policy_denied_value(app)),
        );
    }
    json!({
        "reason": request.reason,
        "apps": apps,
        "policyDenied": policy_denied,
        "userDenied": request.user_denied.iter().map(access_denied_app_value).collect::<Vec<_>>(),
        "notInstalled": request.not_installed.iter().map(access_denied_app_value).collect::<Vec<_>>(),
        "requestedFlags": {
            "clipboardRead": request.flags.clipboard_read,
            "clipboardWrite": request.flags.clipboard_write,
            "systemKeyCombos": request.flags.system_key_combos
        },
        "screenshotFiltering": screenshot_filtering,
        "teachMode": request.teach_mode,
        "willHide": (!request.will_hide.is_empty()).then_some(request.will_hide.iter().map(|app| json!({
            "bundleId": app.bundle_id,
            "displayName": app.display_name
        })).collect::<Vec<_>>()),
        "autoUnhideEnabled": request.auto_unhide_enabled,
        "tccState": (!permissions.all_granted()).then_some(json!({
            "accessibility": permissions.accessibility.as_str(),
            "screenRecording": permissions.screen_recording.as_str(),
            "allGranted": permissions.all_granted()
        }))
    })
}

/// Identifiers the permission dialog could have shown for this request, lowercased.
/// Covers raw `request.apps` entries (the dialog uses them verbatim as bundleId),
/// and for resolved requests the `requestedName` and resolved `bundleId`.
fn requested_app_identifiers(request: &ComputerUseAccessRequest) -> std::collections::BTreeSet<String> {
    let mut set = std::collections::BTreeSet::new();
    for app in &request.apps {
        set.insert(app.trim().to_lowercase());
    }
    for app in &request.apps_for_dialog {
        set.insert(app.requested_name.trim().to_lowercase());
        if let Some(resolved) = &app.resolved {
            set.insert(resolved.bundle_id.trim().to_lowercase());
        }
    }
    set.remove("");
    set
}

fn permission_response_output(
    request: &ComputerUseAccessRequest,
    response: &Value,
) -> ComputerUseToolCallOutput {
    let (granted, policy_denied) = normalize_permission_grants(response);
    // Host-side guard: a permission response may only grant apps that were requested.
    let requested = requested_app_identifiers(request);
    let mut not_requested = Vec::new();
    let granted = granted
        .into_iter()
        .filter(|grant| {
            let bundle_id = grant
                .get("bundleId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if requested.contains(&bundle_id.trim().to_lowercase()) {
                true
            } else {
                not_requested.push(json!({
                    "bundleId": bundle_id,
                    "displayName": grant.get("displayName").and_then(Value::as_str).unwrap_or(bundle_id),
                    "reason": "not_requested"
                }));
                false
            }
        })
        .collect::<Vec<_>>();
    let dialog_granted_count = granted.len();
    let granted_candidates = request
        .skip_dialog_grants
        .iter()
        .map(|grant| {
            json!({
                "bundleId": grant.bundle_id,
                "displayName": grant.display_name,
                "tier": grant.tier
            })
        })
        .chain(granted)
        .collect::<Vec<_>>();
    let mut seen_grants = std::collections::BTreeSet::new();
    let granted = granted_candidates
        .into_iter()
        .filter(|grant| {
            let bundle_id = grant
                .get("bundleId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            !bundle_id.is_empty() && seen_grants.insert(bundle_id)
        })
        .collect::<Vec<_>>();
    let mut denied = response
        .get("denied")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    denied.extend(policy_denied);
    denied.extend(not_requested);
    denied.extend(request.user_denied.iter().map(access_denied_app_value));
    denied.extend(request.not_installed.iter().map(access_denied_app_value));
    denied.extend(
        request
            .apps
            .iter()
            .filter(|app| is_policy_denied_app(Some(app), app))
            .map(|app| access_policy_denied_value(app)),
    );
    let tier_guidance = tier_guidance_for_grants(&granted);
    let policy_denied = denied_apps_with_guidance(&request.policy_denied, policy_denied_guidance);
    let user_denied = denied_apps_with_guidance(&request.user_denied, user_denied_guidance);
    let flags = response
        .get("flags")
        .cloned()
        .unwrap_or_else(|| json!(request.flags));
    let teach_mode_active = request.teach_mode
        && response
            .get("userConsented")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        && !granted.is_empty();
    let mut body = json!({
        "granted": granted,
        "denied": denied,
        "flags": flags,
        "teachModeActive": teach_mode_active,
        "policyDenied": policy_denied,
        "userDenied": user_denied,
        "notInstalled": request.not_installed,
        "tierGuidance": tier_guidance,
        "screenshotFiltering": request.screenshot_filtering,
        "windowLocations": request.window_locations
    });
    // Script-level reason (e.g. permission_script_error) so a failed prompt is explainable.
    if let Some(reason) = response.get("reason").and_then(Value::as_str) {
        body["denialReason"] = json!(reason);
    }
    let mut output = ComputerUseToolCallOutput::text(body.to_string());
    let denied_count = response
        .get("denied")
        .and_then(Value::as_array)
        .map(|items| items.len())
        .unwrap_or_default();
    output
        .meta
        .insert("granted_count".to_string(), json!(dialog_granted_count));
    output
        .meta
        .insert("denied_count".to_string(), json!(denied_count));
    let denied_browser_count = granted
        .iter()
        .filter(|grant| grant.get("tier").and_then(Value::as_str) == Some("read"))
        .count();
    let denied_terminal_count = granted
        .iter()
        .filter(|grant| grant.get("tier").and_then(Value::as_str) == Some("click"))
        .count();
    if denied_browser_count > 0 {
        output.meta.insert(
            "denied_browser_count".to_string(),
            json!(denied_browser_count),
        );
    }
    if denied_terminal_count > 0 {
        output.meta.insert(
            "denied_terminal_count".to_string(),
            json!(denied_terminal_count),
        );
    }
    output
}

/// Explains how grants live, so a model (or user) that hits a gate knows to ask again instead of
/// retrying the same call or concluding that Computer Use is broken.
/// What the model is told once, at connection time. It is the "how to use this" a first-time
/// user never has to write: the order of steps, what is and is not possible in the private
/// desktop, and what to tell the user instead of retrying.
pub const COMPUTER_USE_INSTRUCTIONS: &str = "\
Computer Use lets you see and operate desktop apps for the user.

Order of use:
1. Call request_access with the app names and a one-line reason. The USER approves in a dialog; wait for it. Never try to work around a refusal.
2. Call open_application for an app that is not open yet.
3. Call screenshot. It lists each window's controls as [index] role \"name\" at (x, y). Use those (x, y) with left_click, double_click, right_click, scroll and left_click_drag. Take a new screenshot after anything that changes the screen.
4. Click a text box, then use type for text and key for single keys and shortcuts.

The apps run on a private hidden desktop, so the user keeps using their own mouse and keyboard undisturbed. Because of that:
- Shift/Ctrl/Alt+click and a true mouse wheel are not available. scroll works through the app's scroll controls (or arrow keys when it has none).
- Some key shortcuts (such as Ctrl+A or Ctrl+S) are refused by modern Windows apps like Notepad. Use the menu or a button from the screenshot instead.
- Packaged apps such as Calculator and Paint cannot start there. Tell the user; they can switch Settings > Computer Use > Isolation to \"window\". Do not try to change settings yourself.
- Clipboard access and system shortcuts (Alt+F4, Win+...) need extra permission that the user must grant through request_access.

If a call says Computer Use is turned off, tell the user to turn it on in Settings > Computer Use; do not retry. If something is refused, report the reason plainly and suggest the next step instead of repeating the same call.";

const SESSION_GRANT_NOTE: &str = "Approvals last at most 30 minutes, and are cleared earlier when Poem restarts (for example after switching the isolation mode) or when the computer-use server restarts, so request access again after any of these. Only the user can approve; do not try to work around the prompt.";

/// Message for an action that needs the allowlist while no app has been approved yet.
fn allowlist_empty_message(action: &ComputerUseAction) -> String {
    let target = match action {
        ComputerUseAction::OpenApplication { app, .. } => format!(
            " For this request call request_access with apps [\"{app}\"] and a short reason, then retry open_application."
        ),
        _ => " Call request_access with the apps you need and a short reason, then retry.".to_string(),
    };
    format!(
        "Computer-use allowlist is empty: no application has been approved in this session.{target} {SESSION_GRANT_NOTE}"
    )
}

fn action_requires_allowlist(action: &ComputerUseAction) -> bool {
    !matches!(
        action,
        ComputerUseAction::Wait { .. } | ComputerUseAction::ListGrantedApplications
    )
}

fn defers_lock_acquire(action: &ComputerUseAction) -> bool {
    matches!(
        action,
        ComputerUseAction::ListGrantedApplications | ComputerUseAction::Wait { .. }
    )
}

/// 将模型看到的截图像素坐标转换为桌面逻辑坐标。
pub fn scale_computer_use_coordinate(
    coordinate: ComputerUseCoordinate,
    display: &ComputerUseDisplayGeometry,
    last_screenshot: Option<&ComputerUseScreenshotSnapshot>,
) -> ComputerUseCoordinate {
    if let Some(snapshot) = last_screenshot.filter(|snapshot| snapshot.is_valid()) {
        return ComputerUseCoordinate {
            x: (coordinate.x * (snapshot.display_width / snapshot.width)).round()
                + snapshot.origin_x,
            y: (coordinate.y * (snapshot.display_height / snapshot.height)).round()
                + snapshot.origin_y,
        };
    }
    ComputerUseCoordinate {
        x: (coordinate.x / display.scale_factor.max(1.0)).round() + display.origin_x,
        y: (coordinate.y / display.scale_factor.max(1.0)).round() + display.origin_y,
    }
}

fn unique_display_labels(
    displays: &[ComputerUseDisplayGeometry],
) -> std::collections::HashMap<i64, String> {
    let mut sorted = displays
        .iter()
        .filter_map(|display| display.display_id.map(|id| (id, display.name.as_deref())))
        .collect::<Vec<_>>();
    sorted.sort_by_key(|(id, _)| *id);

    let mut counts = std::collections::HashMap::<String, usize>::new();
    for (id, name) in &sorted {
        let base = name
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("display {id}"));
        *counts.entry(base).or_default() += 1;
    }

    let mut seen = std::collections::HashMap::<String, usize>::new();
    sorted
        .into_iter()
        .map(|(id, name)| {
            let base = name
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("display {id}"));
            let count = counts.get(&base).copied().unwrap_or_default();
            let index = seen.entry(base.clone()).or_default();
            *index += 1;
            let label = if count <= 1 {
                base
            } else {
                format!("{base} ({index})")
            };
            (id, label)
        })
        .collect()
}

fn prepend_text_notes(
    output: &mut ComputerUseToolCallOutput,
    first: Option<String>,
    second: Option<String>,
) {
    let notes = [first, second]
        .into_iter()
        .flatten()
        .map(|text| json!({"type": "text", "text": text}))
        .collect::<Vec<_>>();
    if notes.is_empty() {
        return;
    }
    let mut content = notes;
    content.append(&mut output.content);
    output.content = content;
}

fn screenshot_snapshot_from_output(
    output: &ComputerUseToolCallOutput,
) -> Option<ComputerUseScreenshotSnapshot> {
    output
        .meta
        .get("poemai/screenshot")
        .and_then(parse_screenshot_snapshot_value)
        .or_else(|| {
            output.content.iter().find_map(|value| {
                value
                    .get("screenshot")
                    .and_then(parse_screenshot_snapshot_value)
            })
        })
}

fn parse_screenshot_snapshot_value(value: &Value) -> Option<ComputerUseScreenshotSnapshot> {
    Some(ComputerUseScreenshotSnapshot {
        width: value.get("width")?.as_f64()?,
        height: value.get("height")?.as_f64()?,
        display_width: value
            .get("displayWidth")
            .or_else(|| value.get("display_width"))?
            .as_f64()?,
        display_height: value
            .get("displayHeight")
            .or_else(|| value.get("display_height"))?
            .as_f64()?,
        origin_x: value
            .get("originX")
            .or_else(|| value.get("origin_x"))
            .and_then(Value::as_f64)
            .unwrap_or_default(),
        origin_y: value
            .get("originY")
            .or_else(|| value.get("origin_y"))
            .and_then(Value::as_f64)
            .unwrap_or_default(),
        display_id: value
            .get("displayId")
            .or_else(|| value.get("display_id"))
            .and_then(Value::as_i64),
    })
    .filter(ComputerUseScreenshotSnapshot::is_valid)
}

/// Note the cua backend attaches to `cursor_position` in isolated (virtual-screen) mode, where
/// the reported point is where the agent last acted rather than the physical mouse.
pub(crate) const ISOLATED_CURSOR_NOTE: &str =
    "isolated mode: the position shown is where the agent last acted, not the physical mouse";

/// The isolated-mode note carried by a `cursor_position` output, if the backend sent one.
fn isolated_cursor_note_from_output(output: &ComputerUseToolCallOutput) -> bool {
    output.content.iter().any(|value| {
        value
            .get("text")
            .and_then(Value::as_str)
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .and_then(|value| value.get("note").and_then(Value::as_str).map(str::to_string))
            .is_some_and(|note| note == ISOLATED_CURSOR_NOTE)
    })
}

fn cursor_position_from_output(
    output: &ComputerUseToolCallOutput,
) -> Option<ComputerUseCoordinate> {
    output.content.iter().find_map(|value| {
        let text = value.get("text").and_then(Value::as_str)?;
        serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|value| parse_cursor_position_value(&value))
    })
}

fn parse_cursor_position_value(value: &Value) -> Option<ComputerUseCoordinate> {
    Some(ComputerUseCoordinate {
        x: value
            .get("x")
            .or_else(|| value.get("X"))
            .and_then(Value::as_f64)?,
        y: value
            .get("y")
            .or_else(|| value.get("Y"))
            .and_then(Value::as_f64)?,
    })
}

fn decoded_base64_len(base64: &str) -> usize {
    let padding = if base64.ends_with("==") {
        2
    } else if base64.ends_with('=') {
        1
    } else {
        0
    };
    base64.len().saturating_mul(3) / 4 - padding
}

fn app_set_key(bundle_ids: &[String]) -> String {
    let mut sorted = bundle_ids.to_vec();
    sorted.sort();
    sorted.join(",")
}

fn computer_use_action_name(action: &ComputerUseAction) -> &'static str {
    match action {
        ComputerUseAction::Screenshot { .. } => "screenshot",
        ComputerUseAction::Zoom { .. } => "zoom",
        ComputerUseAction::Click {
            button: ComputerUseMouseButton::Left,
            count: 1,
            ..
        } => "left_click",
        ComputerUseAction::Click {
            button: ComputerUseMouseButton::Left,
            count: 2,
            ..
        } => "double_click",
        ComputerUseAction::Click {
            button: ComputerUseMouseButton::Left,
            count: 3,
            ..
        } => "triple_click",
        ComputerUseAction::Click {
            button: ComputerUseMouseButton::Right,
            ..
        } => "right_click",
        ComputerUseAction::Click {
            button: ComputerUseMouseButton::Middle,
            ..
        } => "middle_click",
        ComputerUseAction::Click { .. } => "left_click",
        ComputerUseAction::Type { .. } => "type",
        ComputerUseAction::Key { .. } => "key",
        ComputerUseAction::Scroll { .. } => "scroll",
        ComputerUseAction::Drag { .. } => "left_click_drag",
        ComputerUseAction::MouseMove { .. } => "mouse_move",
        ComputerUseAction::OpenApplication { .. } => "open_application",
        ComputerUseAction::SwitchDisplay { .. } => "switch_display",
        ComputerUseAction::ListGrantedApplications => "list_granted_applications",
        ComputerUseAction::ReadClipboard => "read_clipboard",
        ComputerUseAction::WriteClipboard { .. } => "write_clipboard",
        ComputerUseAction::Wait { .. } => "wait",
        ComputerUseAction::CursorPosition => "cursor_position",
        ComputerUseAction::HoldKey { .. } => "hold_key",
        ComputerUseAction::LeftMouseDown => "left_mouse_down",
        ComputerUseAction::LeftMouseUp => "left_mouse_up",
        ComputerUseAction::Batch { .. } => "computer_batch",
        ComputerUseAction::TeachStep(_) => "teach_step",
        ComputerUseAction::TeachBatch { .. } => "teach_batch",
    }
}

fn computer_use_token_count(width: u32, height: u32) -> u32 {
    width.div_ceil(COMPUTER_USE_IMAGE_PX_PER_TOKEN)
        * height.div_ceil(COMPUTER_USE_IMAGE_PX_PER_TOKEN)
}

fn computer_use_target_image_size(width: u32, height: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (width, height);
    }
    if width <= COMPUTER_USE_MAX_TARGET_PX
        && height <= COMPUTER_USE_MAX_TARGET_PX
        && computer_use_token_count(width, height) <= COMPUTER_USE_MAX_TARGET_TOKENS
    {
        return (width, height);
    }
    let transpose = height > width;
    if transpose {
        let (target_height, target_width) = computer_use_target_image_size(height, width);
        return (target_width, target_height);
    }

    let aspect_ratio = width as f64 / height as f64;
    let mut upper_bound_width = width;
    let mut lower_bound_width = 1_u32;
    loop {
        if lower_bound_width + 1 == upper_bound_width {
            return (
                lower_bound_width,
                ((lower_bound_width as f64) / aspect_ratio).round().max(1.0) as u32,
            );
        }

        let middle_width = (lower_bound_width + upper_bound_width) / 2;
        let middle_height = ((middle_width as f64) / aspect_ratio).round().max(1.0) as u32;
        if middle_width <= COMPUTER_USE_MAX_TARGET_PX
            && computer_use_token_count(middle_width, middle_height)
                <= COMPUTER_USE_MAX_TARGET_TOKENS
        {
            lower_bound_width = middle_width;
        } else {
            upper_bound_width = middle_width;
        }
    }
}

fn computer_use_target_dims_from_geometry(display: &ComputerUseDisplayGeometry) -> (u32, u32) {
    let physical_width = (display.width * display.scale_factor).round().max(1.0) as u32;
    let physical_height = (display.height * display.scale_factor).round().max(1.0) as u32;
    computer_use_target_image_size(physical_width, physical_height)
}

fn computer_use_target_dims_from_logical_size(
    width: f64,
    height: f64,
    scale_factor: f64,
) -> (u32, u32) {
    let physical_width = (width * scale_factor).round().max(1.0) as u32;
    let physical_height = (height * scale_factor).round().max(1.0) as u32;
    computer_use_target_image_size(physical_width, physical_height)
}

/// Python helper bridge 配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputerUsePythonBridgeConfig {
    /// Python 可执行文件路径。
    pub python: PathBuf,
    /// `runtime/mac_helper.py` 路径或等价 helper。
    pub helper: PathBuf,
    /// 全局 Computer Use lock 文件路径。
    pub lock_path: Option<PathBuf>,
    /// 宿主应用 bundle id；prepareForAction fallback 不会隐藏它。
    pub host_bundle_id: Option<String>,
    /// request_access willHide copy 是否声明 turn-end 自动恢复隐藏 app。
    pub auto_unhide_enabled: Option<bool>,
    /// 用户设置中拒绝 Computer Use 访问的 bundle ids。
    pub user_denied_bundle_ids: Vec<String>,
    /// teach overlay step 命令；stdin 收 JSON，stdout 回 `{action}`。
    pub teach_step_command: Option<Vec<String>>,
    /// teach overlay working 通知命令；stdin 收 JSON。
    pub teach_working_command: Option<Vec<String>>,
    /// request_access / request_teach_access 权限审批命令。
    pub permission_command: Option<Vec<String>>,
}

/// 当前进程环境中 Python bridge 的可注入状态。
///
/// 该结构只读取环境变量，不启动 helper，也不触碰桌面权限；用于 CLI/doctor 做
/// fail-closed 入口审计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputerUsePythonBridgeEnvStatus {
    /// 是否已同时配置 Python 和 helper，入口可以构造 provider。
    pub configured: bool,
    /// 缺失的必需环境变量。
    pub missing_required: Vec<&'static str>,
    /// 是否配置了全局 Computer Use lock 文件路径。
    pub lock_configured: bool,
    /// 是否配置了宿主 bundle id，用于 prepareForAction fallback 保护宿主。
    pub host_bundle_id_configured: bool,
    /// 是否显式配置 auto-unhide 生命周期。
    pub auto_unhide_configured: bool,
    /// 是否配置用户拒绝 bundle id 列表。
    pub user_denied_bundle_ids_configured: bool,
    /// 是否配置 teach overlay 的阻塞式 Next/Exit provider。
    pub teach_step_configured: bool,
    /// 是否配置 teach overlay working 通知 provider。
    pub teach_working_configured: bool,
    /// 是否配置 request_access / request_teach_access 权限审批 provider。
    pub permission_configured: bool,
    /// permission provider 来源：`env-command` | `default-script` | `none`。
    pub permission_source: &'static str,
}

/// Python bridge 启动前健康探测结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputerUsePythonBridgeHealth {
    pub python_invocable: bool,
    pub helper_is_file: bool,
    pub protocol_ready: bool,
    pub os_permissions: ComputerUseOsPermissions,
    pub ready: bool,
    pub error: Option<String>,
}

/// 基于旧 `runtime/mac_helper.py` 协议的真实 desktop provider。
///
/// 该 provider 不由默认 `--computer-use-mcp` 自动启用；宿主必须显式传入 Python 和
/// helper 路径，避免在未配置时伪装成可执行桌面 runtime。
#[derive(Debug, Clone)]
pub struct ComputerUsePythonBridgeProvider {
    config: ComputerUsePythonBridgeConfig,
    /// 设置后 helper 命令改由 cua-driver 回答；否则走 Python helper。
    cua: Option<CuaBackendRef>,
    state: Arc<RecoveringMutex<ComputerUsePythonBridgeState>>,
    process_cancellation: Arc<RecoveringMutex<ShellCancellationToken>>,
}

/// Ends the cua-driver session (best effort) when dropped. Does not close launched apps.
pub struct CuaSessionGuard(Arc<CuaDriverBackend>);

/// Ends the hidden-desktop session and terminates every process on the private desktop when
/// dropped. The desktop's own `Drop` is only a backstop, because the runtime keeps backend
/// clones alive after the MCP loop returns.
pub struct HiddenDesktopGuard(Arc<CuaDriverBackend>);

impl HiddenDesktopGuard {
    /// Window pids on the hidden desktop right now (for leftover checks before teardown).
    pub fn window_pids(&self) -> Vec<u32> {
        self.0.hidden_desktop_window_pids()
    }

    /// Test-only: the live backend, for raw driver calls and the recorded call log.
    #[cfg(test)]
    pub(crate) fn backend(&self) -> &crate::computer_use_cua::CuaDriverBackend {
        &self.0
    }
}

impl Drop for HiddenDesktopGuard {
    fn drop(&mut self) {
        if let Err(error) = self.0.teardown_hidden_desktop() {
            tracing::warn!(%error, "hidden desktop teardown incomplete");
        }
    }
}

impl CuaSessionGuard {
    /// Explicitly ends the session now; dropping the guard afterwards is a no-op.
    pub fn finish(&self) {
        self.0.finish();
    }

    /// Warning for the host (failed start/end, or apps left open), if any.
    pub fn last_warning(&self) -> Option<String> {
        self.0.last_warning()
    }
}

/// 共享的 cua-driver backend 句柄（`CuaDriverBackend` 不实现 Debug）。
#[derive(Clone)]
struct CuaBackendRef(Arc<CuaDriverBackend>);

impl std::fmt::Debug for CuaBackendRef {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CuaDriverBackend")
    }
}

#[derive(Debug, Clone, Default)]
struct ComputerUsePythonBridgeState {
    last_screenshot_base64: Option<String>,
    last_screenshot: Option<ComputerUseScreenshotSnapshot>,
    lock_owner: Option<String>,
    lock_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ComputerUsePythonBridgeLockFile {
    #[serde(rename = "sessionId")]
    session_id: String,
    pid: u32,
    #[serde(rename = "acquiredAt")]
    acquired_at: u128,
}

impl ComputerUsePythonBridgeProvider {
    /// 创建 Python bridge provider。
    pub fn new(config: ComputerUsePythonBridgeConfig) -> Self {
        Self {
            config,
            cua: None,
            state: Arc::new(RecoveringMutex::new(ComputerUsePythonBridgeState::default())),
            process_cancellation: Arc::new(RecoveringMutex::new(ShellCancellationToken::new())),
        }
    }

    /// 创建由 cua-driver 回答 helper 命令的 provider；不使用 Python/helper 配置。
    pub fn with_cua_backend(backend: CuaDriverBackend) -> Self {
        let mut provider = Self::new(ComputerUsePythonBridgeConfig {
            python: PathBuf::new(),
            helper: PathBuf::new(),
            lock_path: None,
            host_bundle_id: None,
            auto_unhide_enabled: None,
            user_denied_bundle_ids: Vec::new(),
            teach_step_command: None,
            teach_working_command: None,
            permission_command: None,
        });
        provider.cua = Some(CuaBackendRef(Arc::new(backend)));
        provider
    }

    /// Returns a guard that ends the cua-driver session when dropped, or `None` when the
    /// provider is not cua-driver backed. Hold it for the lifetime of the MCP loop.
    pub fn cua_session_guard(&self) -> Option<CuaSessionGuard> {
        self.cua
            .as_ref()
            .map(|cua| CuaSessionGuard(Arc::clone(&cua.0)))
    }

    /// Pids that own a window on the hidden desktop. Empty unless the provider is hidden-desktop.
    pub fn hidden_desktop_window_pids(&self) -> Vec<u32> {
        self.cua
            .as_ref()
            .filter(|cua| cua.0.is_hidden_desktop())
            .map(|cua| cua.0.hidden_desktop_window_pids())
            .unwrap_or_default()
    }

    /// Returns a guard that, when dropped, ends the cua-driver session and terminates the
    /// hidden desktop with every process on it. `None` unless the provider runs in
    /// hidden-desktop mode. Hold it for the lifetime of the MCP loop.
    pub fn hidden_desktop_guard(&self) -> Option<HiddenDesktopGuard> {
        self.cua
            .as_ref()
            .filter(|cua| cua.0.is_hidden_desktop())
            .map(|cua| HiddenDesktopGuard(Arc::clone(&cua.0)))
    }

    pub fn cancel_pending_processes(&self) {
        if let Some(cua) = &self.cua {
            cua.0.cancel();
        }
        self.process_cancellation.lock().cancel();
    }

    pub fn begin_tool_request(&self) {
        *self.process_cancellation.lock() = ShellCancellationToken::new();
    }

    fn current_process_cancellation(&self) -> ShellCancellationToken {
        self.process_cancellation.lock().clone()
    }

    fn helper_result(&self, command: &str, payload: Value) -> Result<Value, String> {
        self.helper_result_with_timeout(command, payload, COMPUTER_USE_HELPER_TIMEOUT)
    }

    fn helper_result_with_timeout(
        &self,
        command: &str,
        payload: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        if let Some(cua) = &self.cua {
            return cua.0.helper_result(command, payload);
        }
        let output = ControlledProcessExecutor
            .execute(
                controlled_process_request(
                    &self.config.python,
                    format!("computer_use_python_{command}"),
                    Some(self.current_process_cancellation()),
                )
                .with_args([
                    self.config.helper.as_os_str().to_os_string(),
                    command.into(),
                    "--payload".into(),
                    payload.to_string().into(),
                ])
                .with_timeout(timeout),
            )
            .map_err(|error| format!("failed to run python helper {command}: {error}"))?;
        if output.timed_out {
            return Err(format!(
                "python helper {command} timed out after {} ms",
                timeout.as_millis()
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output.exit_code != Some(0) && stdout.trim().is_empty() {
            return Err(if stderr.trim().is_empty() {
                format!("python helper {command} exited with {:?}", output.exit_code)
            } else {
                stderr.trim().to_string()
            });
        }
        let parsed = serde_json::from_str::<Value>(stdout.trim()).map_err(|_| {
            if stderr.trim().is_empty() {
                format!("python helper {command} returned invalid JSON: {stdout}")
            } else {
                stderr.trim().to_string()
            }
        })?;
        if parsed.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(parsed.get("result").cloned().unwrap_or(Value::Null))
        } else {
            Err(parsed
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("python helper failed")
                .to_string())
        }
    }

    /// 在暴露 Computer Use 工具前验证解释器、helper 文件和协议握手。
    pub fn health_check(&self) -> ComputerUsePythonBridgeHealth {
        if let Some(cua) = &self.cua {
            return bridge_health_from_cua(cua.0.health_check());
        }
        let helper_is_file = self
            .config
            .helper
            .metadata()
            .is_ok_and(|metadata| metadata.is_file());
        if !helper_is_file {
            return ComputerUsePythonBridgeHealth {
                python_invocable: false,
                helper_is_file: false,
                protocol_ready: false,
                os_permissions: ComputerUseOsPermissions::default(),
                ready: false,
                error: Some(format!(
                    "computer-use helper is not a file: {}",
                    self.config.helper.display()
                )),
            };
        }

        let python_invocable = ControlledProcessExecutor
            .execute(
                controlled_process_request(
                    &self.config.python,
                    "computer_use_python_probe",
                    Some(self.current_process_cancellation()),
                )
                .with_args(["--version"])
                .with_timeout(COMPUTER_USE_HEALTH_TIMEOUT),
            )
            .is_ok_and(|output| output.exit_code == Some(0) && !output.timed_out);
        if !python_invocable {
            return ComputerUsePythonBridgeHealth {
                python_invocable: false,
                helper_is_file: true,
                protocol_ready: false,
                os_permissions: ComputerUseOsPermissions::default(),
                ready: false,
                error: Some(format!(
                    "computer-use python is not executable: {}",
                    self.config.python.display()
                )),
            };
        }

        match self.helper_result_with_timeout(
            "check_permissions",
            json!({}),
            COMPUTER_USE_HEALTH_TIMEOUT,
        ) {
            Ok(value) => {
                let os_permissions = ComputerUseOsPermissions {
                    accessibility: ComputerUseOsPermissionState::from_reported_bool(
                        value.get("accessibility").and_then(Value::as_bool),
                    ),
                    screen_recording: ComputerUseOsPermissionState::from_reported_bool(
                        value
                            .get("screenRecording")
                            .or_else(|| value.get("screen_recording"))
                            .and_then(Value::as_bool),
                    ),
                };
                ComputerUsePythonBridgeHealth {
                    python_invocable: true,
                    helper_is_file: true,
                    protocol_ready: true,
                    os_permissions,
                    ready: true,
                    error: None,
                }
            }
            Err(error) => ComputerUsePythonBridgeHealth {
                python_invocable: true,
                helper_is_file: true,
                protocol_ready: false,
                os_permissions: ComputerUseOsPermissions::default(),
                ready: false,
                error: Some(error),
            },
        }
    }

    fn ok_helper(&self, command: &str, payload: Value, ok_text: &str) -> ComputerUseToolCallOutput {
        self.helper_result(command, payload).map_or_else(
            |error| ComputerUseToolCallOutput::error_text(error, "executor_threw", command),
            |_| ComputerUseToolCallOutput::text(ok_text),
        )
    }

    fn screenshot_with_retry(&self, save_to_disk: bool) -> Result<Value, String> {
        let mut payload = json!({
            "saveToDisk": save_to_disk,
            "jpegQuality": COMPUTER_USE_SCREENSHOT_JPEG_QUALITY
        });
        if let Some(display) = self.display_geometry(None) {
            let (target_width, target_height) = computer_use_target_dims_from_geometry(&display);
            payload["targetWidth"] = json!(target_width);
            payload["targetHeight"] = json!(target_height);
        }
        let first = self.helper_result("screenshot", payload.clone())?;
        if first
            .get("base64")
            .and_then(Value::as_str)
            .is_some_and(|base64| decoded_base64_len(base64) < MIN_SCREENSHOT_BYTES)
        {
            return self.helper_result("screenshot", payload);
        }
        Ok(first)
    }

    fn screenshot_output(&self, value: Value, tool_name: &str) -> ComputerUseToolCallOutput {
        let base64 = value.get("base64").and_then(Value::as_str);
        let text = value.get("text").and_then(Value::as_str);
        if base64.is_none() && text.is_none() {
            return ComputerUseToolCallOutput::error_text(
                "python helper screenshot result is missing base64",
                "executor_threw",
                tool_name,
            );
        }
        let mime_type = value
            .get("mimeType")
            .and_then(Value::as_str)
            .unwrap_or("image/jpeg");
        let mut content = Vec::new();
        if let Some(base64) = base64 {
            content.push(json!({"type": "image", "data": base64, "mimeType": mime_type}));
        }
        if let Some(text) = text {
            content.push(json!({"type": "text", "text": text}));
        }
        let mut output = ComputerUseToolCallOutput {
            content,
            is_error: false,
            meta: serde_json::Map::new(),
        };
        if let Some(snapshot) = parse_screenshot_snapshot_value(&value) {
            if tool_name == "screenshot" {
                let mut state = self.state.lock();
                // A text-only result has no pixels, so staleness checks skip.
                state.last_screenshot_base64 = base64.map(str::to_string);
                state.last_screenshot = Some(snapshot.clone());
            }
            output.meta.insert(
                "poemai/screenshot".to_string(),
                json!({
                    "width": snapshot.width,
                    "height": snapshot.height,
                    "displayWidth": snapshot.display_width,
                    "displayHeight": snapshot.display_height,
                    "originX": snapshot.origin_x,
                    "originY": snapshot.origin_y,
                    "displayId": snapshot.display_id
                }),
            );
        }
        output
    }

    fn resolve_prepare_capture_output(
        &self,
        value: Value,
        auto_resolved: bool,
    ) -> ComputerUseResolvePrepareCaptureResult {
        let hidden = value
            .get("hidden")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        let resolved_display_id = value
            .get("resolvedDisplayId")
            .or_else(|| value.get("displayId"))
            .and_then(Value::as_i64);
        let capture_error = value
            .get("captureError")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let output = if capture_error.is_some() {
            ComputerUseToolCallOutput::text("")
        } else {
            self.screenshot_output(value, "screenshot")
        };
        ComputerUseResolvePrepareCaptureResult {
            output,
            hidden,
            resolved_display_id,
            capture_error,
            auto_resolved,
        }
    }

    fn display_payload(display_id: Option<i64>) -> Value {
        json!({ "displayId": display_id })
    }

    fn fresh_screenshot_for_validation(
        &self,
        selected_display_id: Option<i64>,
    ) -> Option<(String, ComputerUseScreenshotSnapshot)> {
        let mut payload = json!({
            "displayId": selected_display_id,
            "jpegQuality": COMPUTER_USE_SCREENSHOT_JPEG_QUALITY,
            "imageOnly": true
        });
        if let Some(display) = self.display_geometry(selected_display_id) {
            let (target_width, target_height) = computer_use_target_dims_from_geometry(&display);
            payload["targetWidth"] = json!(target_width);
            payload["targetHeight"] = json!(target_height);
        }
        let value = self.helper_result("screenshot", payload).ok()?;
        let base64 = value.get("base64")?.as_str()?.to_string();
        let snapshot = parse_screenshot_snapshot_value(&value)?;
        Some((base64, snapshot))
    }

    fn lock_path(&self) -> PathBuf {
        self.config
            .lock_path
            .clone()
            .unwrap_or_else(default_computer_use_lock_path)
    }

    fn lock_owner(&self) -> String {
        format!("pid:{}", std::process::id())
    }

    fn lock_file(&self) -> ComputerUsePythonBridgeLockFile {
        ComputerUsePythonBridgeLockFile {
            session_id: self.lock_owner(),
            pid: std::process::id(),
            acquired_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_millis())
                .unwrap_or_default(),
        }
    }

    fn read_lock_file(&self, path: &std::path::Path) -> Option<ComputerUsePythonBridgeLockFile> {
        let raw = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&raw).ok()
    }

    fn recover_stale_lock_if_needed(&self, path: &std::path::Path) {
        let Some(lock) = self.read_lock_file(path) else {
            let _ = remove_file(path);
            return;
        };
        if !is_process_running(lock.pid) {
            let _ = remove_file(path);
        }
    }

    fn permission_handler_unavailable(&self, tool_name: &str) -> ComputerUseToolCallOutput {
        ComputerUseToolCallOutput::error_text(
            "The in-app approval dialog is not available (the client did not offer elicitation). Reconnect Computer Use from Poem's plugin manager, then try again.",
            "feature_unavailable",
            tool_name,
        )
    }

    /// Asks through the client's own dialog (Poem's UI) when the host supports it. An explicit
    /// `POEMAI_COMPUTER_USE_PERMISSION_COMMAND` always wins, so scripted setups are unchanged.
    fn request_access_via_client(
        &self,
        request: &ComputerUseAccessRequest,
    ) -> Option<ComputerUseToolCallOutput> {
        if std::env::var_os(COMPUTER_USE_PERMISSION_COMMAND_ENV).is_some() {
            return None;
        }
        let payload =
            permission_request_payload(request, &self.os_permissions(), &request.screenshot_filtering);
        let response = crate::server_requests::ask_access(&payload)?;
        Some(permission_response_output(request, &response))
    }

    fn request_access_via_command(
        &self,
        command: &[String],
        request: &ComputerUseAccessRequest,
    ) -> ComputerUseToolCallOutput {
        let permissions = self.os_permissions();
        let payload =
            permission_request_payload(request, &permissions, &request.screenshot_filtering);
        match run_json_command_with_timeout(
            command,
            &payload,
            Some(self.current_process_cancellation()),
            COMPUTER_USE_PERMISSION_TIMEOUT,
        ) {
            Ok(response) => permission_response_output(request, &response),
            Err(error) => {
                ComputerUseToolCallOutput::error_text(error, "permission_denied", "request_access")
            }
        }
    }

    fn preview_hide_set_fallback(
        &self,
        allowed_bundle_ids: &[String],
    ) -> Vec<ComputerUseDetectedApp> {
        let Ok(value) = self.helper_result("list_running_apps", json!({})) else {
            return Vec::new();
        };
        preview_hide_set_from_running_apps(
            &value,
            allowed_bundle_ids,
            self.config.host_bundle_id.as_deref(),
        )
    }

    fn prepare_for_action_fallback(&self, allowed_bundle_ids: &[String]) -> Vec<String> {
        let allowed = allowed_bundle_ids
            .iter()
            .map(|bundle_id| bundle_id.to_ascii_lowercase())
            .collect::<std::collections::BTreeSet<_>>();
        let host = self
            .config
            .host_bundle_id
            .as_ref()
            .map(|bundle_id| bundle_id.to_ascii_lowercase());
        let Ok(value) = self.helper_result("list_running_apps", json!({})) else {
            return Vec::new();
        };
        let mut hidden = Vec::new();
        let Some(apps) = value.as_array() else {
            return hidden;
        };
        for app in apps {
            let Some(bundle_id) = app
                .get("bundleId")
                .or_else(|| app.get("bundle_id"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            let normalized = bundle_id.to_ascii_lowercase();
            if allowed.contains(&normalized) || host.as_deref() == Some(normalized.as_str()) {
                continue;
            }
            let script = format!(
                "tell application id \"{}\" to hide",
                escape_applescript_string(bundle_id)
            );
            if run_osascript(&script, Some(self.current_process_cancellation())).is_ok() {
                hidden.push(bundle_id.to_string());
            }
        }
        hidden
    }
}

impl ComputerUsePythonBridgeConfig {
    /// 是否配置了可阻塞等待 Next/Exit 的 teach overlay step command。
    pub fn teach_overlay_enabled(&self) -> bool {
        self.teach_step_command.is_some()
    }
}

impl Drop for ComputerUsePythonBridgeProvider {
    fn drop(&mut self) {
        let path = self.state.lock().lock_path.clone();
        if let Some(path) = path {
            let _ = remove_file(path);
        }
    }
}

/// 从显式环境变量读取 Python bridge 配置。
///
/// 只有同时设置 `POEMAI_COMPUTER_USE_PYTHON` 和 `POEMAI_COMPUTER_USE_HELPER` 才返回
///配置；缺任意一项时返回 None，让默认入口保持 not-wired。
pub fn computer_use_python_bridge_config_from_env() -> Option<ComputerUsePythonBridgeConfig> {
    let python = std::env::var_os(COMPUTER_USE_PYTHON_ENV)?;
    let helper = std::env::var_os(COMPUTER_USE_HELPER_ENV)?;
    let python = PathBuf::from(python);
    let helper = PathBuf::from(helper);
    let lock_path = std::env::var_os(COMPUTER_USE_LOCK_PATH_ENV).map(PathBuf::from);
    let host_bundle_id = std::env::var(COMPUTER_USE_HOST_BUNDLE_ID_ENV)
        .ok()
        .filter(|value| !value.is_empty());
    let auto_unhide_enabled = optional_bool_from_env(COMPUTER_USE_AUTO_UNHIDE_ENV);
    let user_denied_bundle_ids = string_list_from_env(COMPUTER_USE_USER_DENIED_BUNDLE_IDS_ENV);
    let teach_step_command = command_array_from_env(COMPUTER_USE_TEACH_STEP_COMMAND_ENV);
    let teach_working_command = command_array_from_env(COMPUTER_USE_TEACH_WORKING_COMMAND_ENV);
    let permission_command = command_array_from_env(COMPUTER_USE_PERMISSION_COMMAND_ENV);
    (!python.as_os_str().is_empty() && !helper.as_os_str().is_empty()).then_some(
        ComputerUsePythonBridgeConfig {
            python,
            helper,
            lock_path,
            host_bundle_id,
            auto_unhide_enabled,
            user_denied_bundle_ids,
            teach_step_command,
            teach_working_command,
            permission_command,
        },
    )
}

/// 默认 permission helper 脚本文件名（随发行包或 dev 布局放在 exe 旁 / 仓库 scripts 下）。
const COMPUTER_USE_PERMISSION_SCRIPT_FILE: &str = "computer-use-permission.ps1";

/// 纯函数：按优先级解析默认 permission 脚本。只返回已存在的文件。
/// 顺序：1) env 覆盖；2) `<exe_dir>/scripts/`；3) `<exe_dir>/`；4) `<cwd>/scripts/`。
pub fn resolve_permission_script(
    env_override: Option<std::ffi::OsString>,
    exe_dir: Option<&std::path::Path>,
    cwd: Option<&std::path::Path>,
) -> Option<PathBuf> {
    if let Some(value) = env_override {
        let path = PathBuf::from(value);
        if !path.as_os_str().is_empty() && path.is_file() {
            return Some(path);
        }
    }
    let name = std::path::Path::new(COMPUTER_USE_PERMISSION_SCRIPT_FILE);
    let candidates = [
        exe_dir.map(|dir| dir.join("scripts").join(name)),
        exe_dir.map(|dir| dir.join(name)),
        cwd.map(|dir| dir.join("scripts").join(name)),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|candidate| candidate.is_file())
}

/// 纯函数：cua 后端的 permission 命令计划。显式命令永远优先；未设置显式变量时才使用默认脚本。
/// 返回 (command, source)，source 为 `env-command` 或 `default-script`。
pub fn resolve_cua_permission_command(
    explicit: Option<Vec<String>>,
    explicit_var_set: bool,
    script: Option<&std::path::Path>,
) -> Option<(Vec<String>, &'static str)> {
    if let Some(command) = explicit {
        return Some((command, "env-command"));
    }
    if explicit_var_set {
        return None;
    }
    script.map(|script| {
        (
            vec![
                "powershell.exe".to_string(),
                "-NoProfile".to_string(),
                "-ExecutionPolicy".to_string(),
                "Bypass".to_string(),
                "-File".to_string(),
                script.to_string_lossy().into_owned(),
            ],
            "default-script",
        )
    })
}

/// 读取环境并计算 cua 后端的 permission 命令计划。
fn cua_permission_plan_from_env() -> Option<(Vec<String>, &'static str)> {
    let explicit_var_set = std::env::var_os(COMPUTER_USE_PERMISSION_COMMAND_ENV).is_some();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(std::path::Path::to_path_buf));
    let cwd = std::env::current_dir().ok();
    let script = resolve_permission_script(
        std::env::var_os(COMPUTER_USE_PERMISSION_SCRIPT_ENV),
        exe_dir.as_deref(),
        cwd.as_deref(),
    );
    resolve_cua_permission_command(
        command_array_from_env(COMPUTER_USE_PERMISSION_COMMAND_ENV),
        explicit_var_set,
        script.as_deref(),
    )
}

/// 读取当前环境的 Python bridge 注入状态。
pub fn computer_use_python_bridge_env_status() -> ComputerUsePythonBridgeEnvStatus {
    let python_present = std::env::var_os(COMPUTER_USE_PYTHON_ENV)
        .is_some_and(|value| !PathBuf::from(value).as_os_str().is_empty());
    let helper_present = std::env::var_os(COMPUTER_USE_HELPER_ENV)
        .is_some_and(|value| !PathBuf::from(value).as_os_str().is_empty());
    // The cua default only applies when cua-driver is the selected backend; Python bridge is unchanged.
    let permission_source = if command_array_from_env(COMPUTER_USE_PERMISSION_COMMAND_ENV).is_some()
    {
        "env-command"
    } else if resolve_cua_driver_exe().is_some()
        && cua_permission_plan_from_env().is_some_and(|(_, source)| source == "default-script")
    {
        "default-script"
    } else {
        "none"
    };
    let mut missing_required = Vec::new();
    if !python_present {
        missing_required.push(COMPUTER_USE_PYTHON_ENV);
    }
    if !helper_present {
        missing_required.push(COMPUTER_USE_HELPER_ENV);
    }
    ComputerUsePythonBridgeEnvStatus {
        configured: python_present && helper_present,
        missing_required,
        lock_configured: std::env::var_os(COMPUTER_USE_LOCK_PATH_ENV).is_some(),
        host_bundle_id_configured: std::env::var(COMPUTER_USE_HOST_BUNDLE_ID_ENV)
            .ok()
            .is_some_and(|value| !value.is_empty()),
        auto_unhide_configured: optional_bool_from_env(COMPUTER_USE_AUTO_UNHIDE_ENV).is_some(),
        user_denied_bundle_ids_configured: !string_list_from_env(
            COMPUTER_USE_USER_DENIED_BUNDLE_IDS_ENV,
        )
        .is_empty(),
        teach_step_configured: command_array_from_env(COMPUTER_USE_TEACH_STEP_COMMAND_ENV)
            .is_some(),
        teach_working_configured: command_array_from_env(COMPUTER_USE_TEACH_WORKING_COMMAND_ENV)
            .is_some(),
        permission_configured: permission_source != "none",
        permission_source,
    }
}

/// 选中的 computer-use 后端：优先 cua-driver，其次 Python bridge。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComputerUseProviderChoice {
    /// 已解析到的 cua-driver 可执行文件。
    CuaDriver(PathBuf),
    /// `POEMAI_COMPUTER_USE_PYTHON` + `POEMAI_COMPUTER_USE_HELPER` 配置。
    PythonBridge(ComputerUsePythonBridgeConfig),
}

impl ComputerUseProviderChoice {
    /// 稳定的后端标签，用于 doctor / capability 诊断。
    pub fn backend_label(&self) -> &'static str {
        match self {
            Self::CuaDriver(_) => "cua-driver",
            Self::PythonBridge(_) => "python-bridge",
        }
    }

    /// 带隔离模式的后端标签：`cua-driver(hidden-desktop)` 或 `cua-driver(window)`。
    /// Python bridge 与其它后端保持 [`ComputerUseProviderChoice::backend_label`] 的取值。
    pub fn backend_label_with_isolation(&self) -> String {
        match self {
            Self::CuaDriver(_) => cua_backend_label_from_env(),
            Self::PythonBridge(_) => self.backend_label().to_string(),
        }
    }

    /// 构造 provider，并按隔离模式决定 cua-driver 运行的位置。
    ///
    /// `HiddenDesktop` 只在 Windows 上生效：driver 与应用都在私有桌面上运行，desktop scope
    /// 被强制关闭。隐藏桌面或 driver 创建失败时返回 `Err`（调用方必须退出，不能回退到真实桌面）。
    /// 非 Windows 或 `Window` 隔离沿用原有的 StdioCuaTransport 路径。
    pub fn try_into_provider_with_isolation(
        self,
        isolation: crate::computer_use_cua::IsolationMode,
    ) -> Result<ComputerUsePythonBridgeProvider, String> {
        match (self, isolation) {
            (Self::CuaDriver(exe), crate::computer_use_cua::IsolationMode::HiddenDesktop) => {
                hidden_desktop_cua_provider(exe)
            }
            (choice, _) => Ok(choice.into_provider()),
        }
    }

    /// 构造对应的 desktop provider。
    pub fn into_provider(self) -> ComputerUsePythonBridgeProvider {
        match self {
            Self::CuaDriver(exe) => {
                let mut provider =
                    ComputerUsePythonBridgeProvider::with_cua_backend(CuaDriverBackend::new(exe));
                provider.config.permission_command =
                    cua_permission_plan_from_env().map(|(command, _)| command);
                provider
            }
            Self::PythonBridge(config) => ComputerUsePythonBridgeProvider::new(config),
        }
    }
}

/// cua-driver 后端标签，取决于 `POEMAI_COMPUTER_USE_ISOLATION`：`cua-driver(hidden-desktop)`、
/// `cua-driver(window)`，或 `cua-driver(invalid-isolation)`（未知值，provider 会拒绝启动）。
pub fn cua_backend_label_from_env() -> String {
    match crate::computer_use_cua::isolation_mode_from_env() {
        Ok(crate::computer_use_cua::IsolationMode::HiddenDesktop) => {
            "cua-driver(hidden-desktop)".to_string()
        }
        Ok(crate::computer_use_cua::IsolationMode::Window) => "cua-driver(window)".to_string(),
        Err(_) => "cua-driver(invalid-isolation)".to_string(),
    }
}

/// 构造运行在私有隐藏桌面上的 cua-driver provider（virtual screen 开启，desktop scope 关闭）。
///
/// 任何失败都返回 `Err`，调用方必须以非零退出，不得回退到真实桌面。
#[cfg(windows)]
fn hidden_desktop_cua_provider(exe: PathBuf) -> Result<ComputerUsePythonBridgeProvider, String> {
    hidden_desktop_cua_provider_with_desktop(exe).map(|(provider, _)| provider)
}

/// Same chain as `hidden_desktop_cua_provider`, also returning the hidden desktop. Tests use the
/// desktop to launch apps with arguments, which the bridge's `open_app` never passes.
#[cfg(windows)]
pub(crate) fn hidden_desktop_cua_provider_with_desktop(
    exe: PathBuf,
) -> Result<
    (
        ComputerUsePythonBridgeProvider,
        std::sync::Arc<crate::computer_use_vdesk::HiddenDesktop>,
    ),
    String,
> {
    let transport = crate::computer_use_vdesk::HiddenDesktopCuaTransport::new(exe.clone())
        .map_err(|error| {
            format!("hidden-desktop isolation could not start: {error}; refusing to use the real desktop")
        })?;
    let desktop = std::sync::Arc::clone(transport.desktop());
    // Always installed: the channel reads the host handler at each question and denies when none
    // is registered, so a handler registered after this provider is created still applies.
    desktop.set_untrusted_app_approver(std::sync::Arc::new(
        crate::untrusted_app_prompt::ChannelUntrustedAppApprover::new(),
    ));
    let launcher: std::sync::Arc<dyn crate::computer_use_cua::AppLauncher> = desktop.clone();
    let backend = CuaDriverBackend::with_transport(std::sync::Arc::new(transport))
        .with_hidden_desktop()
        .with_virtual_screen(true)
        // `with_transport` does not read the env, so the "text only" setting must be applied here.
        .with_screenshot_mode(crate::computer_use_cua::screenshot_mode_from_env())
        .with_app_launcher(launcher);
    let mut provider = ComputerUsePythonBridgeProvider::with_cua_backend(backend);
    provider.config.permission_command = cua_permission_plan_from_env().map(|(command, _)| command);
    Ok((provider, desktop))
}

/// 非 Windows 平台没有隐藏桌面：fail closed，不回退到真实桌面。
#[cfg(not(windows))]
fn hidden_desktop_cua_provider(_exe: PathBuf) -> Result<ComputerUsePythonBridgeProvider, String> {
    Err("hidden-desktop isolation is only supported on Windows; set POEMAI_COMPUTER_USE_ISOLATION=window to run with window isolation".to_string())
}

/// 按优先级选择 computer-use 后端：1) cua-driver 可执行文件；2) Python bridge 环境；3) None。
pub fn computer_use_provider_choice_from_env() -> Option<ComputerUseProviderChoice> {
    if let Some(exe) = resolve_cua_driver_exe() {
        return Some(ComputerUseProviderChoice::CuaDriver(exe));
    }
    computer_use_python_bridge_config_from_env().map(ComputerUseProviderChoice::PythonBridge)
}

/// 探测按优先级选中的后端；未配置任何后端时返回 not-configured 健康结果。
pub fn computer_use_provider_health_from_env() -> ComputerUsePythonBridgeHealth {
    computer_use_provider_choice_from_env().map_or_else(
        || ComputerUsePythonBridgeHealth {
            python_invocable: false,
            helper_is_file: false,
            protocol_ready: false,
            os_permissions: ComputerUseOsPermissions::default(),
            ready: false,
            error: Some("computer-use provider is not configured".to_string()),
        },
        |choice| choice.into_provider().health_check(),
    )
}

/// 将 cua-driver 健康结果映射为 bridge 健康结构。
fn bridge_health_from_cua(result: Result<CuaHealth, String>) -> ComputerUsePythonBridgeHealth {
    match result {
        Ok(health) => ComputerUsePythonBridgeHealth {
            python_invocable: true,
            helper_is_file: true,
            protocol_ready: health.ready,
            os_permissions: ComputerUseOsPermissions {
                accessibility: ComputerUseOsPermissionState::from_reported_bool(
                    health.accessibility,
                ),
                screen_recording: ComputerUseOsPermissionState::Unknown,
            },
            ready: health.ready,
            error: health.error,
        },
        Err(error) => ComputerUsePythonBridgeHealth {
            python_invocable: true,
            helper_is_file: true,
            protocol_ready: false,
            os_permissions: ComputerUseOsPermissions::default(),
            ready: false,
            error: Some(error),
        },
    }
}

/// Probe the environment-configured bridge for shared capability diagnostics.
pub fn computer_use_python_bridge_health_from_env() -> ComputerUsePythonBridgeHealth {
    computer_use_python_bridge_config_from_env().map_or_else(
        || ComputerUsePythonBridgeHealth {
            python_invocable: false,
            helper_is_file: false,
            protocol_ready: false,
            os_permissions: ComputerUseOsPermissions::default(),
            ready: false,
            error: Some("computer-use bridge is not configured".to_string()),
        },
        |config| ComputerUsePythonBridgeProvider::new(config).health_check(),
    )
}

impl ComputerUseDesktopProvider for ComputerUsePythonBridgeProvider {
    fn installed_apps_for_request(&self, requested: &[String]) -> Vec<ComputerUseInstalledApp> {
        let mut apps = self.installed_apps();
        // Hidden desktop: a requested app that is installed but not running yet is still
        // resolvable, because the hidden launcher starts it. Only requested names are added.
        if let Some(cua) = self.cua.as_ref().filter(|cua| cua.0.is_hidden_desktop()) {
            for name in requested {
                let name = name.trim();
                if name.is_empty() || apps.iter().any(|app| app.display_name.eq_ignore_ascii_case(name)) {
                    continue;
                }
                if let Some(path) = cua.0.resolve_app(name) {
                    apps.push(ComputerUseInstalledApp {
                        display_name: name.to_string(),
                        bundle_id: name.to_string(),
                        path: Some(path),
                        icon_data_url: None,
                    });
                }
            }
        }
        apps
    }

    fn cancel_pending_processes(&self) {
        ComputerUsePythonBridgeProvider::cancel_pending_processes(self);
    }

    fn set_granted_targets(&self, grants: &[ComputerUseAppGrant]) {
        if let Some(cua) = &self.cua {
            // Both the bundle id and the display name are identities the session uses for a
            // grant (see `merge_requested_apps_into_state`), so either one admits the window.
            cua.0.target_grants().replace(
                grants
                    .iter()
                    .flat_map(|grant| [grant.bundle_id.clone(), grant.display_name.clone()]),
            );
        }
    }

    fn begin_tool_request(&self) {
        ComputerUsePythonBridgeProvider::begin_tool_request(self);
    }

    fn platform(&self) -> ComputerUsePlatform {
        if cfg!(windows) {
            ComputerUsePlatform::Win32
        } else if cfg!(target_os = "macos") {
            ComputerUsePlatform::Darwin
        } else {
            ComputerUsePlatform::Other
        }
    }

    fn frontmost_app(&self) -> Option<ComputerUseDetectedApp> {
        self.helper_result("frontmost_app", json!({}))
            .ok()
            .and_then(detected_app_from_value)
    }

    fn app_under_point(&self, coordinate: ComputerUseCoordinate) -> Option<ComputerUseDetectedApp> {
        self.helper_result(
            "app_under_point",
            json!({"x": coordinate.x.round(), "y": coordinate.y.round()}),
        )
        .ok()
        .and_then(detected_app_from_value)
    }

    fn os_permissions(&self) -> ComputerUseOsPermissions {
        let value = match self.helper_result("check_permissions", json!({})) {
            Ok(value) => value,
            Err(error) => {
                // Keep the reason: `unknown` alone hides whether the driver was unreachable, timed
                // out, or answered with something unexpected.
                eprintln!("[computer-use] check_permissions failed; reporting unknown: {error}");
                return ComputerUseOsPermissions::default();
            }
        };
        ComputerUseOsPermissions {
            accessibility: ComputerUseOsPermissionState::from_reported_bool(
                value.get("accessibility").and_then(Value::as_bool),
            ),
            screen_recording: ComputerUseOsPermissionState::from_reported_bool(
                value
                    .get("screenRecording")
                    .or_else(|| value.get("screen_recording"))
                    .and_then(Value::as_bool),
            ),
        }
    }

    fn cu_lock_state(&self) -> Option<ComputerUseLockState> {
        let path = self.lock_path();
        let state = self.state.lock();
        if state.lock_path.as_ref() == Some(&path) {
            return Some(ComputerUseLockState {
                holder: state.lock_owner.clone(),
                is_self: true,
            });
        }
        drop(state);
        if path.exists() {
            self.recover_stale_lock_if_needed(&path);
        }
        if path.exists() {
            let holder = self
                .read_lock_file(&path)
                .map(|lock| lock.session_id)
                .or_else(|| Some("unknown".to_string()));
            Some(ComputerUseLockState {
                holder,
                is_self: false,
            })
        } else {
            Some(ComputerUseLockState {
                holder: None,
                is_self: false,
            })
        }
    }

    fn acquire_cu_lock(&self) -> Result<(), String> {
        let path = self.lock_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("failed to create lock directory: {error}"))?;
        }
        self.recover_stale_lock_if_needed(&path);
        let lock = self.lock_file();
        let owner = lock.session_id.clone();
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| format!("failed to acquire lock {}: {error}", path.display()))?;
        file.write_all(
            serde_json::to_string(&lock)
                .map_err(|error| format!("failed to encode lock owner: {error}"))?
                .as_bytes(),
        )
        .map_err(|error| format!("failed to write lock owner: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("failed to persist lock owner: {error}"))?;
        let mut state = self.state.lock();
        state.lock_owner = Some(owner);
        state.lock_path = Some(path);
        Ok(())
    }

    fn release_cu_lock(&self) -> Result<(), String> {
        let (path, owner) = {
            let mut state = self.state.lock();
            (state.lock_path.take(), state.lock_owner.take())
        };
        let Some(path) = path else {
            return Ok(());
        };
        let should_remove = match (self.read_lock_file(&path), owner.as_deref()) {
            (Some(lock), Some(owner)) => lock.session_id == owner,
            (None, _) => true,
            _ => false,
        };
        if should_remove {
            remove_file(&path)
                .map_err(|error| format!("failed to release lock {}: {error}", path.display()))?;
        }
        Ok(())
    }

    fn prepare_for_action(
        &self,
        allowed_bundle_ids: &[String],
        selected_display_id: Option<i64>,
    ) -> Result<Vec<String>, String> {
        let result = self.helper_result(
            "prepare_for_action",
            json!({
                "allowedBundleIds": allowed_bundle_ids,
                "displayId": selected_display_id
            }),
        );
        let hidden = result
            .ok()
            .and_then(|result| hidden_bundle_ids_from_value(&result))
            .unwrap_or_default();
        if !hidden.is_empty() {
            return Ok(hidden);
        }
        Ok(self.prepare_for_action_fallback(allowed_bundle_ids))
    }

    fn restore_hidden_apps(&self, bundle_ids: &[String]) -> Result<(), String> {
        if bundle_ids.is_empty() {
            return Ok(());
        }
        if self
            .helper_result("restore_hidden_apps", json!({ "bundleIds": bundle_ids }))
            .is_ok()
        {
            return Ok(());
        }
        if self
            .helper_result("unhide_apps", json!({ "bundleIds": bundle_ids }))
            .is_ok()
        {
            return Ok(());
        }
        for bundle_id in bundle_ids {
            let _ = run_osascript(
                &format!(
                    "tell application \"System Events\" to set visible of first process whose bundle identifier is \"{}\" to true",
                    escape_applescript_string(bundle_id)
                ),
                Some(self.current_process_cancellation()),
            );
        }
        Ok(())
    }

    fn read_clipboard_text(&self) -> Option<String> {
        self.helper_result("read_clipboard", json!({}))
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .or_else(read_clipboard_via_command)
    }

    fn write_clipboard_text(&self, text: &str) -> Result<(), String> {
        self.helper_result("write_clipboard", json!({ "text": text }))
            .map(|_| ())
            .or_else(|_| {
                write_clipboard_via_command(text, Some(self.current_process_cancellation()))
            })
    }

    fn display_geometry(&self, display_id: Option<i64>) -> Option<ComputerUseDisplayGeometry> {
        self.helper_result("get_display_size", Self::display_payload(display_id))
            .ok()
            .and_then(display_geometry_from_value)
    }

    fn list_displays(&self) -> Result<Vec<ComputerUseDisplayGeometry>, String> {
        let value = self.helper_result("list_displays", json!({}))?;
        Ok(value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|display| display_geometry_from_value(display.clone()))
            .collect())
    }

    fn installed_apps(&self) -> Vec<ComputerUseInstalledApp> {
        let Ok(value) = self.helper_result("list_installed_apps", json!({})) else {
            return Vec::new();
        };
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(installed_app_from_value)
            .collect()
    }

    fn list_running_apps(&self) -> Vec<ComputerUseDetectedApp> {
        let Ok(value) = self.helper_result("list_running_apps", json!({})) else {
            return Vec::new();
        };
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| detected_app_from_value(item.clone()))
            .collect()
    }

    fn user_denied_bundle_ids(&self) -> Vec<String> {
        let Ok(value) = self.helper_result("user_denied_bundle_ids", json!({})) else {
            return self.config.user_denied_bundle_ids.clone();
        };
        let denied = value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        if denied.is_empty() {
            self.config.user_denied_bundle_ids.clone()
        } else {
            denied
        }
    }

    fn preview_hide_set(
        &self,
        allowed_bundle_ids: &[String],
        selected_display_id: Option<i64>,
    ) -> Vec<ComputerUseDetectedApp> {
        let Ok(value) = self.helper_result(
            "preview_hide_set",
            json!({
                "allowedBundleIds": allowed_bundle_ids,
                "selectedDisplayId": selected_display_id
            }),
        ) else {
            return self.preview_hide_set_fallback(allowed_bundle_ids);
        };
        let preview = value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| detected_app_from_value(item.clone()))
            .collect::<Vec<_>>();
        if preview.is_empty() {
            self.preview_hide_set_fallback(allowed_bundle_ids)
        } else {
            preview
        }
    }

    fn auto_unhide_enabled(&self) -> Option<bool> {
        self.helper_result("auto_unhide_enabled", json!({}))
            .ok()
            .and_then(|value| {
                value
                    .as_bool()
                    .or_else(|| value.get("enabled").and_then(Value::as_bool))
            })
            .or(self.config.auto_unhide_enabled)
            .or(Some(true))
    }

    fn window_locations(&self, bundle_ids: &[String]) -> Vec<ComputerUseWindowLocation> {
        let Ok(value) =
            self.helper_result("find_window_displays", json!({"bundleIds": bundle_ids}))
        else {
            return Vec::new();
        };
        let displays_by_id = self
            .helper_result("list_displays", json!({}))
            .ok()
            .and_then(|value| value.as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|display| {
                let id = display
                    .get("displayId")
                    .or_else(|| display.get("id"))
                    .and_then(Value::as_i64)?;
                Some((
                    id,
                    ComputerUseWindowDisplay {
                        id,
                        label: display
                            .get("label")
                            .or_else(|| display.get("name"))
                            .and_then(Value::as_str)
                            .map(ToString::to_string),
                        is_primary: display
                            .get("isPrimary")
                            .or_else(|| display.get("is_primary"))
                            .and_then(Value::as_bool),
                    },
                ))
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(window_location_from_value)
            .map(|mut location| {
                for display in &mut location.displays {
                    if let Some(metadata) = displays_by_id.get(&display.id) {
                        display.label = metadata.label.clone();
                        display.is_primary = metadata.is_primary;
                    }
                }
                location
            })
            .collect()
    }

    fn resolve_prepare_capture(
        &self,
        allowed_bundle_ids: &[String],
        preferred_display_id: Option<i64>,
        auto_resolve: bool,
        do_hide: bool,
        save_to_disk: bool,
    ) -> Option<Result<ComputerUseResolvePrepareCaptureResult, String>> {
        let mut payload = json!({
            "allowedBundleIds": allowed_bundle_ids,
            "preferredDisplayId": preferred_display_id,
            "autoResolve": auto_resolve,
            "doHide": do_hide,
            "saveToDisk": save_to_disk,
            "jpegQuality": COMPUTER_USE_SCREENSHOT_JPEG_QUALITY
        });
        if let Some(display) = self.display_geometry(preferred_display_id) {
            let (target_width, target_height) = computer_use_target_dims_from_geometry(&display);
            payload["targetWidth"] = json!(target_width);
            payload["targetHeight"] = json!(target_height);
        }
        Some(
            self.helper_result("resolve_prepare_capture", payload)
                .map(|value| self.resolve_prepare_capture_output(value, auto_resolve)),
        )
    }

    fn validate_pixel_staleness(
        &self,
        coordinate: ComputerUseCoordinate,
        last_screenshot: Option<&ComputerUseScreenshotSnapshot>,
        selected_display_id: Option<i64>,
        _allowed_bundle_ids: &[String],
    ) -> ComputerUsePixelStalenessResult {
        let Some(last_screenshot) = last_screenshot else {
            return ComputerUsePixelStalenessResult::skipped_valid();
        };
        let (last_base64, remembered_snapshot) = {
            let state = self.state.lock();
            (
                state.last_screenshot_base64.clone(),
                state.last_screenshot.clone(),
            )
        };
        let Some(last_base64) = last_base64 else {
            return ComputerUsePixelStalenessResult::skipped_valid();
        };
        if remembered_snapshot.as_ref() != Some(last_screenshot) {
            return ComputerUsePixelStalenessResult::skipped_valid();
        }
        let Some((fresh_base64, fresh_snapshot)) =
            self.fresh_screenshot_for_validation(selected_display_id)
        else {
            return ComputerUsePixelStalenessResult::skipped_valid();
        };
        let x_percent = if last_screenshot.width > 0.0 {
            (coordinate.x / last_screenshot.width) * 100.0
        } else {
            return ComputerUsePixelStalenessResult::skipped_valid();
        };
        let y_percent = if last_screenshot.height > 0.0 {
            (coordinate.y / last_screenshot.height) * 100.0
        } else {
            return ComputerUsePixelStalenessResult::skipped_valid();
        };
        match compare_screenshot_patch_base64(
            &last_base64,
            &fresh_base64,
            fresh_snapshot.width as u32,
            fresh_snapshot.height as u32,
            x_percent,
            y_percent,
            9,
        ) {
            Some(true) => ComputerUsePixelStalenessResult {
                valid: true,
                skipped: false,
                warning: None,
            },
            Some(false) => ComputerUsePixelStalenessResult {
                valid: false,
                skipped: false,
                warning: Some(
                    "Screen content at the target location changed since the last screenshot. Take a new screenshot before clicking."
                        .to_string(),
                ),
            },
            None => ComputerUsePixelStalenessResult::skipped_valid(),
        }
    }

    fn request_access(&self, request: &ComputerUseAccessRequest) -> ComputerUseToolCallOutput {
        if let Some(output) = self.request_access_via_client(request) {
            return output;
        }
        // 默认的 PowerShell(Win32) 弹窗不再作为回退；只有用户显式设置了环境变量命令才使用。
        if std::env::var_os(COMPUTER_USE_PERMISSION_COMMAND_ENV).is_some() {
            if let Some(command) = &self.config.permission_command {
                return self.request_access_via_command(command, request);
            }
        }
        self.permission_handler_unavailable("request_access")
    }

    fn request_teach_access(
        &self,
        request: &ComputerUseAccessRequest,
    ) -> ComputerUseToolCallOutput {
        if let Some(output) = self.request_access_via_client(request) {
            return output;
        }
        // 默认的 PowerShell(Win32) 弹窗不再作为回退；只有用户显式设置了环境变量命令才使用。
        if std::env::var_os(COMPUTER_USE_PERMISSION_COMMAND_ENV).is_some() {
            if let Some(command) = &self.config.permission_command {
                return self.request_access_via_command(command, request);
            }
        }
        self.permission_handler_unavailable("request_teach_access")
    }

    fn request_teach_step(
        &self,
        step: &ComputerUseTeachStep,
    ) -> Result<ComputerUseTeachDecision, String> {
        let command = self
            .config
            .teach_step_command
            .as_ref()
            .ok_or_else(|| "teach overlay provider is not wired".to_string())?;
        let output = run_json_command(
            command,
            &teach_step_payload(step),
            Some(self.current_process_cancellation()),
        )?;
        match output
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "next" => Ok(ComputerUseTeachDecision::Next),
            "exit" => Ok(ComputerUseTeachDecision::Exit),
            other => Err(format!(
                "teach overlay command returned unsupported action `{other}`"
            )),
        }
    }

    fn notify_teach_step_working(&self) -> Result<(), String> {
        let Some(command) = &self.config.teach_working_command else {
            return Ok(());
        };
        run_json_command(
            command,
            &json!({"state": "working"}),
            Some(self.current_process_cancellation()),
        )
        .map(|_| ())
    }

    fn type_text_with_options(
        &self,
        text: &str,
        options: ComputerUseTypeOptions,
    ) -> ComputerUseToolCallOutput {
        if options.via_clipboard {
            let original = self.read_clipboard_text().unwrap_or_default();
            if let Err(error) = self.write_clipboard_text(text) {
                return ComputerUseToolCallOutput::error_text(error, "executor_threw", "type");
            }
            let paste = self.helper_result("key", json!({"keySequence": "cmd+v", "repeat": 1}));
            let restore = self.write_clipboard_text(&original);
            if let Err(error) = paste {
                return ComputerUseToolCallOutput::error_text(error, "executor_threw", "type");
            }
            if let Err(error) = restore {
                return ComputerUseToolCallOutput::error_text(error, "executor_threw", "type");
            }
            return ComputerUseToolCallOutput::text("Typed (via clipboard).");
        }

        for segment in type_text_transport_segments(text) {
            let result = match segment {
                ComputerUseTypeTransportSegment::Text(text) => {
                    self.helper_result("type", json!({ "text": text }))
                }
                ComputerUseTypeTransportSegment::Key(key) => {
                    self.helper_result("key", json!({"keySequence": key, "repeat": 1}))
                }
            };
            if let Err(error) = result {
                return ComputerUseToolCallOutput::error_text(error, "executor_threw", "type");
            }
        }
        ComputerUseToolCallOutput::text("Typed.")
    }

    fn perform_action(&self, action: &ComputerUseAction) -> ComputerUseToolCallOutput {
        match action {
            ComputerUseAction::Screenshot { save_to_disk } => self
                .screenshot_with_retry(*save_to_disk)
                .map_or_else(
                    |error| {
                        ComputerUseToolCallOutput::error_text(error, "executor_threw", "screenshot")
                    },
                    |value| self.screenshot_output(value, "screenshot"),
                ),
            ComputerUseAction::Zoom {
                region,
                save_to_disk,
            } => {
                let region_width = (region[2] - region[0]) as f64;
                let region_height = (region[3] - region[1]) as f64;
                let (target_width, target_height) = self
                    .display_geometry(None)
                    .map(|display| {
                        computer_use_target_dims_from_logical_size(
                            region_width,
                            region_height,
                            display.scale_factor,
                        )
                    })
                    .unwrap_or_else(|| {
                        (
                            region_width.round().max(1.0) as u32,
                            region_height.round().max(1.0) as u32,
                        )
                    });
                let payload = json!({
                    "x": region[0],
                    "y": region[1],
                    "width": region[2] - region[0],
                    "height": region[3] - region[1],
                    "saveToDisk": save_to_disk,
                    "targetWidth": target_width,
                    "targetHeight": target_height,
                    "jpegQuality": COMPUTER_USE_SCREENSHOT_JPEG_QUALITY
                });
                self.helper_result("zoom", payload).map_or_else(
                    |error| ComputerUseToolCallOutput::error_text(error, "executor_threw", "zoom"),
                    |value| self.screenshot_output(value, "zoom"),
                )
            }
            ComputerUseAction::Click {
                button,
                count,
                coordinate,
                modifiers,
            } => self.ok_helper(
                "click",
                json!({
                    "x": coordinate.x.round(),
                    "y": coordinate.y.round(),
                    "button": mouse_button_name(*button),
                    "count": count,
                    "modifiers": modifiers.as_deref().map(split_key_sequence)
                }),
                "Clicked.",
            ),
            ComputerUseAction::Type { text } => {
                self.type_text_with_options(text, ComputerUseTypeOptions::default())
            }
            ComputerUseAction::Key { text, repeat } => self
                .helper_result("key", json!({"keySequence": text, "repeat": repeat}))
                .map_or_else(
                    |error| ComputerUseToolCallOutput::error_text(error, "executor_threw", "key"),
                    |value| {
                        if value.get("unverified").and_then(Value::as_bool) == Some(true) {
                            ComputerUseToolCallOutput::text(
                                "Pressed key (sent; this shortcut changes no readable value, so take a screenshot to confirm it took effect).",
                            )
                        } else if value.get("route").and_then(Value::as_str) == Some("uia_set_value") {
                            ComputerUseToolCallOutput::text(
                                "Pressed key (the app dropped the key, so the text was applied through UI Automation and verified).",
                            )
                        } else {
                            ComputerUseToolCallOutput::text("Pressed key.")
                        }
                    },
                ),
            ComputerUseAction::Scroll {
                coordinate,
                direction,
                amount,
            } => {
                let (delta_x, delta_y) = scroll_delta(*direction, *amount);
                let helper_delta_y = -delta_y;
                self.ok_helper(
                    "scroll",
                    json!({
                        "x": coordinate.x.round(),
                        "y": coordinate.y.round(),
                        "deltaX": delta_x,
                        "deltaY": helper_delta_y
                    }),
                    "Scrolled.",
                )
            }
            ComputerUseAction::Drag {
                start_coordinate,
                coordinate,
            } => self.ok_helper(
                "drag",
                json!({
                    "from": start_coordinate.map(|point| json!({"x": point.x.round(), "y": point.y.round()})),
                    "to": {"x": coordinate.x.round(), "y": coordinate.y.round()}
                }),
                "Dragged.",
            ),
            ComputerUseAction::MouseMove { coordinate } => self.ok_helper(
                "move_mouse",
                json!({"x": coordinate.x.round(), "y": coordinate.y.round()}),
                "Moved mouse.",
            ),
            ComputerUseAction::OpenApplication { app, url } => {
                let payload = match url {
                    Some(url) => json!({"bundleId": app, "url": url}),
                    None => json!({"bundleId": app}),
                };
                match self.helper_result("open_app", payload) {
                    Err(error) => {
                        ComputerUseToolCallOutput::error_text(error, "executor_threw", "open_app")
                    }
                    // Keep compatibility with helpers that may still return a launch warning.
                    Ok(value) => match value.get("warning").and_then(Value::as_str) {
                        Some(warning) => ComputerUseToolCallOutput::text(format!(
                            "Opened \"{app}\". Warning: {warning}"
                        )),
                        None => ComputerUseToolCallOutput::text(format!("Opened \"{app}\".")),
                    },
                }
            }
            ComputerUseAction::SwitchDisplay { display } => {
                ComputerUseToolCallOutput::text(format!(
                    "Switched to monitor \"{display}\". Call screenshot to see it."
                ))
            }
            ComputerUseAction::ReadClipboard => self
                .read_clipboard_text()
                .map_or_else(
                    || {
                        ComputerUseToolCallOutput::error_text(
                            "clipboard provider is not wired",
                            "executor_threw",
                            "read_clipboard",
                        )
                    },
                    ComputerUseToolCallOutput::text,
                ),
            ComputerUseAction::WriteClipboard { text } => self
                .write_clipboard_text(text)
                .map_or_else(
                    |error| {
                        ComputerUseToolCallOutput::error_text(
                            error,
                            "executor_threw",
                            "write_clipboard",
                        )
                    },
                    |_| ComputerUseToolCallOutput::text("Clipboard updated."),
                ),
            ComputerUseAction::CursorPosition => self
                .helper_result("cursor_position", json!({}))
                .map_or_else(
                    |error| {
                        ComputerUseToolCallOutput::error_text(
                            error,
                            "executor_threw",
                            "cursor_position",
                        )
                    },
                    |value| ComputerUseToolCallOutput::text(value.to_string()),
                ),
            ComputerUseAction::HoldKey {
                text,
                duration_seconds,
            } => self.ok_helper(
                "hold_key",
                json!({
                    "keyNames": split_key_sequence(text),
                    "durationMs": (duration_seconds * 1000.0).round()
                }),
                "Held key.",
            ),
            ComputerUseAction::LeftMouseDown => {
                self.ok_helper("mouse_down", json!({}), "Mouse down.")
            }
            ComputerUseAction::LeftMouseUp => self.ok_helper("mouse_up", json!({}), "Mouse up."),
            ComputerUseAction::Wait { duration_seconds } => {
                wait_for_duration(*duration_seconds);
                ComputerUseToolCallOutput::text(format!("Waited {duration_seconds}s."))
            }
            ComputerUseAction::Batch { .. }
            | ComputerUseAction::TeachStep(_)
            | ComputerUseAction::TeachBatch { .. }
            | ComputerUseAction::ListGrantedApplications => ComputerUseToolCallOutput::error_text(
                "Composite computer-use actions must be expanded by ComputerUseSessionRuntime before provider dispatch.",
                "bad_args",
                "computer-use",
            ),
        }
    }
}

fn detected_app_from_value(value: Value) -> Option<ComputerUseDetectedApp> {
    if value.is_null() {
        return None;
    }
    let bundle_id = value
        .get("bundleId")
        .or_else(|| value.get("bundle_id"))
        .and_then(Value::as_str)?
        .to_string();
    let display_name = value
        .get("displayName")
        .or_else(|| value.get("display_name"))
        .or_else(|| value.get("name"))
        .and_then(Value::as_str)
        .unwrap_or(&bundle_id)
        .to_string();
    Some(ComputerUseDetectedApp {
        display_name,
        bundle_id,
    })
}

fn installed_app_from_value(value: &Value) -> Option<ComputerUseInstalledApp> {
    Some(ComputerUseInstalledApp {
        display_name: value
            .get("displayName")
            .or_else(|| value.get("display_name"))
            .or_else(|| value.get("name"))
            .and_then(Value::as_str)?
            .to_string(),
        bundle_id: value
            .get("bundleId")
            .or_else(|| value.get("bundle_id"))
            .and_then(Value::as_str)?
            .to_string(),
        path: value
            .get("path")
            .and_then(Value::as_str)
            .map(ToString::to_string),
        icon_data_url: value
            .get("iconDataUrl")
            .or_else(|| value.get("icon_data_url"))
            .and_then(Value::as_str)
            .map(ToString::to_string),
    })
}

fn window_location_from_value(value: &Value) -> Option<ComputerUseWindowLocation> {
    let displays = if let Some(displays) = value.get("displays").and_then(Value::as_array) {
        displays
            .iter()
            .filter_map(|display| {
                Some(ComputerUseWindowDisplay {
                    id: display.get("id")?.as_i64()?,
                    label: display
                        .get("label")
                        .and_then(Value::as_str)
                        .map(ToString::to_string),
                    is_primary: display
                        .get("isPrimary")
                        .or_else(|| display.get("is_primary"))
                        .and_then(Value::as_bool),
                })
            })
            .collect::<Vec<_>>()
    } else {
        value
            .get("displayIds")
            .or_else(|| value.get("display_ids"))?
            .as_array()?
            .iter()
            .filter_map(|display_id| {
                Some(ComputerUseWindowDisplay {
                    id: display_id.as_i64()?,
                    label: None,
                    is_primary: None,
                })
            })
            .collect::<Vec<_>>()
    };
    Some(ComputerUseWindowLocation {
        display_name: value
            .get("displayName")
            .or_else(|| value.get("display_name"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        bundle_id: value
            .get("bundleId")
            .or_else(|| value.get("bundle_id"))
            .and_then(Value::as_str)?
            .to_string(),
        displays,
    })
}

fn preview_hide_set_from_running_apps(
    value: &Value,
    allowed_bundle_ids: &[String],
    host_bundle_id: Option<&str>,
) -> Vec<ComputerUseDetectedApp> {
    let allowed = allowed_bundle_ids
        .iter()
        .map(|bundle_id| bundle_id.to_ascii_lowercase())
        .collect::<std::collections::BTreeSet<_>>();
    let host = host_bundle_id.map(|bundle_id| bundle_id.to_ascii_lowercase());
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|app| {
            let bundle_id = app
                .get("bundleId")
                .or_else(|| app.get("bundle_id"))
                .and_then(Value::as_str)?;
            let normalized = bundle_id.to_ascii_lowercase();
            if allowed.contains(&normalized) || host.as_deref() == Some(normalized.as_str()) {
                return None;
            }
            let display_name = app
                .get("displayName")
                .or_else(|| app.get("display_name"))
                .and_then(Value::as_str)
                .unwrap_or(bundle_id);
            Some(ComputerUseDetectedApp {
                display_name: display_name.to_string(),
                bundle_id: bundle_id.to_string(),
            })
        })
        .collect()
}

fn hidden_bundle_ids_from_value(value: &Value) -> Option<Vec<String>> {
    let hidden = value
        .as_array()
        .or_else(|| value.get("hidden").and_then(Value::as_array))
        .or_else(|| value.get("bundleIds").and_then(Value::as_array))
        .or_else(|| value.get("bundle_ids").and_then(Value::as_array))?;
    Some(
        hidden
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
    )
}

fn display_geometry_from_value(value: Value) -> Option<ComputerUseDisplayGeometry> {
    Some(ComputerUseDisplayGeometry {
        display_id: value
            .get("displayId")
            .or_else(|| value.get("display_id"))
            .or_else(|| value.get("id"))
            .and_then(Value::as_i64),
        name: value
            .get("label")
            .or_else(|| value.get("name"))
            .and_then(Value::as_str)
            .map(str::to_string),
        width: value.get("width")?.as_f64()?,
        height: value.get("height")?.as_f64()?,
        scale_factor: value
            .get("scaleFactor")
            .or_else(|| value.get("scale_factor"))
            .and_then(Value::as_f64)
            .unwrap_or(1.0),
        origin_x: value
            .get("originX")
            .or_else(|| value.get("origin_x"))
            .and_then(Value::as_f64)
            .unwrap_or_default(),
        origin_y: value
            .get("originY")
            .or_else(|| value.get("origin_y"))
            .and_then(Value::as_f64)
            .unwrap_or_default(),
    })
}

fn compare_screenshot_patch_base64(
    last_base64: &str,
    fresh_base64: &str,
    fresh_width: u32,
    fresh_height: u32,
    x_percent: f64,
    y_percent: f64,
    grid_size: u32,
) -> Option<bool> {
    let rect = compute_pixel_staleness_crop_rect(
        fresh_width,
        fresh_height,
        x_percent,
        y_percent,
        grid_size,
    )?;
    let last_patch = crop_raw_patch_from_base64(last_base64, rect)?;
    let fresh_patch = crop_raw_patch_from_base64(fresh_base64, rect)?;
    Some(last_patch == fresh_patch)
}

fn compute_pixel_staleness_crop_rect(
    image_width: u32,
    image_height: u32,
    x_percent: f64,
    y_percent: f64,
    grid_size: u32,
) -> Option<(u32, u32, u32, u32)> {
    if image_width == 0 || image_height == 0 || grid_size == 0 {
        return None;
    }
    let clamped_x = x_percent.clamp(0.0, 100.0);
    let clamped_y = y_percent.clamp(0.0, 100.0);
    let center_x = ((clamped_x / 100.0) * f64::from(image_width)).round() as u32;
    let center_y = ((clamped_y / 100.0) * f64::from(image_height)).round() as u32;
    let half_grid = grid_size / 2;
    let crop_x = center_x.saturating_sub(half_grid).min(image_width);
    let crop_y = center_y.saturating_sub(half_grid).min(image_height);
    let crop_width = grid_size.min(image_width.saturating_sub(crop_x));
    let crop_height = grid_size.min(image_height.saturating_sub(crop_y));
    (crop_width > 0 && crop_height > 0).then_some((crop_x, crop_y, crop_width, crop_height))
}

fn crop_raw_patch_from_base64(jpeg_base64: &str, rect: (u32, u32, u32, u32)) -> Option<Vec<u8>> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(jpeg_base64)
        .ok()?;
    let image = image::load_from_memory(&bytes).ok()?.to_rgba8();
    let (x, y, width, height) = rect;
    if x.checked_add(width)? > image.width() || y.checked_add(height)? > image.height() {
        return None;
    }
    let mut patch = Vec::with_capacity((width * height * 4) as usize);
    for row in y..(y + height) {
        for col in x..(x + width) {
            patch.extend_from_slice(&image.get_pixel(col, row).0);
        }
    }
    Some(patch)
}

#[cfg(target_os = "macos")]
fn read_clipboard_via_command() -> Option<String> {
    ControlledProcessExecutor
        .execute(
            controlled_process_request("pbpaste", "computer_use_clipboard_read", None)
                .with_timeout(COMPUTER_USE_HEALTH_TIMEOUT),
        )
        .ok()
        .filter(|output| output.exit_code == Some(0) && !output.timed_out)
        .map(|output| String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(not(target_os = "macos"))]
fn read_clipboard_via_command() -> Option<String> {
    None
}

#[cfg(target_os = "macos")]
fn write_clipboard_via_command(
    text: &str,
    cancellation_token: Option<ShellCancellationToken>,
) -> Result<(), String> {
    let output = ControlledProcessExecutor
        .execute(
            controlled_process_request(
                "pbcopy",
                "computer_use_clipboard_write",
                cancellation_token,
            )
            .with_stdin(text.as_bytes().to_vec())
            .with_timeout(COMPUTER_USE_HEALTH_TIMEOUT),
        )
        .map_err(|error| format!("failed to run pbcopy: {error}"))?;
    if output.exit_code == Some(0) && !output.timed_out {
        Ok(())
    } else {
        Err(format!(
            "pbcopy failed: exit={:?} timed_out={}",
            output.exit_code, output.timed_out
        ))
    }
}

#[cfg(not(target_os = "macos"))]
fn write_clipboard_via_command(
    _text: &str,
    _cancellation_token: Option<ShellCancellationToken>,
) -> Result<(), String> {
    Err("clipboard fallback (pbcopy) is not supported on this platform".to_string())
}

fn command_array_from_env(name: &str) -> Option<Vec<String>> {
    let raw = std::env::var(name).ok()?;
    let command = serde_json::from_str::<Vec<String>>(&raw).ok()?;
    (!command.is_empty() && command.iter().all(|part| !part.is_empty())).then_some(command)
}

fn optional_bool_from_env(name: &str) -> Option<bool> {
    let value = std::env::var(name).ok()?;
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn string_list_from_env(name: &str) -> Vec<String> {
    let Ok(raw) = std::env::var(name) else {
        return Vec::new();
    };
    parse_string_list(&raw)
}

fn parse_string_list(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw)
        .unwrap_or_else(|_| raw.split(',').map(str::to_string).collect())
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect()
}

fn teach_step_payload(step: &ComputerUseTeachStep) -> Value {
    json!({
        "explanation": step.explanation,
        "nextPreview": step.next_preview,
        "anchorLogical": step.anchor.map(|anchor| json!({"x": anchor.x, "y": anchor.y}))
    })
}

fn run_json_command(
    command: &[String],
    payload: &Value,
    cancellation_token: Option<ShellCancellationToken>,
) -> Result<Value, String> {
    run_json_command_with_timeout(command, payload, cancellation_token, COMPUTER_USE_HELPER_TIMEOUT)
}

fn run_json_command_with_timeout(
    command: &[String],
    payload: &Value,
    cancellation_token: Option<ShellCancellationToken>,
    timeout: Duration,
) -> Result<Value, String> {
    let (program, args) = command
        .split_first()
        .ok_or_else(|| "command array is empty".to_string())?;
    let output = ControlledProcessExecutor
        .execute(
            controlled_process_request(program, "computer_use_json_command", cancellation_token)
                .with_args(args.iter().map(String::as_str))
                .with_stdin(payload.to_string().into_bytes())
                .with_timeout(timeout),
        )
        .map_err(|error| format!("failed to run command `{program}`: {error}"))?;
    if output.timed_out {
        return Err(format!(
            "command `{program}` timed out after {} ms",
            timeout.as_millis()
        ));
    }
    if output.exit_code != Some(0) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(if stderr.trim().is_empty() {
            format!("command `{program}` exited with {:?}", output.exit_code)
        } else {
            stderr.trim().to_string()
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    if stdout.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(stdout.trim())
        .map_err(|error| format!("command `{program}` returned invalid JSON: {error}"))
}

fn default_computer_use_lock_path() -> PathBuf {
    std::env::temp_dir().join("poemai-computer-use.lock")
}

#[cfg(not(target_os = "macos"))]
fn run_osascript(
    _script: &str,
    _cancellation_token: Option<ShellCancellationToken>,
) -> Result<String, String> {
    Err("osascript (AppleScript) is not supported on this platform".to_string())
}

#[cfg(target_os = "macos")]
fn run_osascript(
    script: &str,
    cancellation_token: Option<ShellCancellationToken>,
) -> Result<String, String> {
    let output = ControlledProcessExecutor
        .execute(
            controlled_process_request("osascript", "computer_use_osascript", cancellation_token)
                .with_args(["-e", script])
                .with_timeout(COMPUTER_USE_HELPER_TIMEOUT),
        )
        .map_err(|error| format!("failed to run osascript: {error}"))?;
    if output.exit_code == Some(0) && !output.timed_out {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn escape_applescript_string(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn controlled_process_request(
    program: impl Into<PathBuf>,
    execution_label: impl Into<String>,
    cancellation_token: Option<ShellCancellationToken>,
) -> ControlledProcessRequest {
    let mut request = ControlledProcessRequest::new(program).with_execution_label(execution_label);
    if let Some(cancellation_token) = cancellation_token {
        request = request.with_cancellation_token(cancellation_token);
    }
    request
}

fn is_process_running(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    #[cfg(windows)]
    {
        let request = controlled_process_request("tasklist", "computer_use_process_probe", None)
            .with_args(["/FI".to_string(), format!("PID eq {pid}")])
            .with_timeout(Duration::from_secs(2))
            .with_max_output_bytes(64 * 1024);
        ControlledProcessExecutor
            .execute(request)
            .ok()
            .filter(|output| output.exit_code == Some(0))
            .map(|output| String::from_utf8_lossy(&output.stdout).contains(&pid.to_string()))
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        let request = controlled_process_request("kill", "computer_use_process_probe", None)
            .with_args(["-0".to_string(), pid.to_string()])
            .with_timeout(Duration::from_secs(2))
            .with_max_output_bytes(4 * 1024);
        ControlledProcessExecutor
            .execute(request)
            .ok()
            .map(|output| output.exit_code == Some(0))
            .unwrap_or(false)
    }
}

fn mouse_button_name(button: ComputerUseMouseButton) -> &'static str {
    match button {
        ComputerUseMouseButton::Left => "left",
        ComputerUseMouseButton::Right => "right",
        ComputerUseMouseButton::Middle => "middle",
    }
}

fn scroll_delta(direction: ComputerUseScrollDirection, amount: u32) -> (i64, i64) {
    let amount = i64::from(amount);
    match direction {
        ComputerUseScrollDirection::Up => (0, -amount),
        ComputerUseScrollDirection::Down => (0, amount),
        ComputerUseScrollDirection::Left => (-amount, 0),
        ComputerUseScrollDirection::Right => (amount, 0),
    }
}

fn split_key_sequence(text: &str) -> Vec<String> {
    text.split('+')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ComputerUseTypeTransportSegment {
    Text(String),
    Key(&'static str),
}

fn type_text_transport_segments(text: &str) -> Vec<ComputerUseTypeTransportSegment> {
    let mut segments = Vec::new();
    let mut buffer = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let key = match ch {
            '\n' => Some("return"),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                Some("return")
            }
            '\t' => Some("tab"),
            _ => None,
        };
        if let Some(key) = key {
            if !buffer.is_empty() {
                segments.push(ComputerUseTypeTransportSegment::Text(std::mem::take(
                    &mut buffer,
                )));
            }
            segments.push(ComputerUseTypeTransportSegment::Key(key));
        } else {
            buffer.push(ch);
        }
    }
    if !buffer.is_empty() {
        segments.push(ComputerUseTypeTransportSegment::Text(buffer));
    }
    segments
}

fn input_action_kind(action: &ComputerUseAction) -> Option<ComputerUseActionKind> {
    match action {
        ComputerUseAction::MouseMove { .. } => Some(ComputerUseActionKind::MousePosition),
        ComputerUseAction::Click {
            button, modifiers, ..
        } => {
            if *button == ComputerUseMouseButton::Left
                && modifiers.as_deref().unwrap_or("").is_empty()
            {
                Some(ComputerUseActionKind::Mouse)
            } else {
                Some(ComputerUseActionKind::MouseFull)
            }
        }
        ComputerUseAction::Scroll { .. }
        | ComputerUseAction::LeftMouseDown
        | ComputerUseAction::LeftMouseUp => Some(ComputerUseActionKind::Mouse),
        ComputerUseAction::Drag { .. } => Some(ComputerUseActionKind::Mouse),
        ComputerUseAction::Type { .. }
        | ComputerUseAction::Key { .. }
        | ComputerUseAction::HoldKey { .. } => Some(ComputerUseActionKind::Keyboard),
        _ => None,
    }
}

fn action_releases_held_mouse(action: &ComputerUseAction) -> bool {
    matches!(
        action,
        ComputerUseAction::Click { .. } | ComputerUseAction::Drag { .. }
    )
}

fn action_gate_kinds_for_state(
    action: &ComputerUseAction,
    mouse_button_held: bool,
    mouse_moved_since_down: bool,
) -> Option<(ComputerUseActionKind, Option<ComputerUseActionKind>)> {
    let base = input_action_kind(action)?;
    if !mouse_button_held {
        let hit_kind = if matches!(
            action,
            ComputerUseAction::MouseMove { .. } | ComputerUseAction::Drag { .. }
        ) {
            None
        } else {
            hit_test_coordinate(action).map(|_| base)
        };
        return Some((base, hit_kind));
    }
    match action {
        ComputerUseAction::Drag { .. } => Some((base, None)),
        ComputerUseAction::MouseMove { .. } => Some((
            ComputerUseActionKind::Mouse,
            Some(ComputerUseActionKind::MouseFull),
        )),
        ComputerUseAction::Scroll { .. } => Some((
            ComputerUseActionKind::Mouse,
            Some(ComputerUseActionKind::MouseFull),
        )),
        ComputerUseAction::LeftMouseUp => {
            let hit_kind = if mouse_moved_since_down {
                ComputerUseActionKind::MouseFull
            } else {
                ComputerUseActionKind::Mouse
            };
            Some((ComputerUseActionKind::Mouse, Some(hit_kind)))
        }
        _ => Some((base, hit_test_coordinate(action).map(|_| base))),
    }
}

fn hit_test_coordinate(action: &ComputerUseAction) -> Option<ComputerUseCoordinate> {
    match action {
        ComputerUseAction::Click { coordinate, .. }
        | ComputerUseAction::Scroll { coordinate, .. }
        | ComputerUseAction::MouseMove { coordinate }
        | ComputerUseAction::Drag { coordinate, .. } => Some(*coordinate),
        _ => None,
    }
}

fn tier_satisfies(tier: ComputerUseAppTier, action_kind: ComputerUseActionKind) -> bool {
    match action_kind {
        ComputerUseActionKind::MousePosition => true,
        ComputerUseActionKind::Mouse => {
            matches!(tier, ComputerUseAppTier::Click | ComputerUseAppTier::Full)
        }
        ComputerUseActionKind::MouseFull | ComputerUseActionKind::Keyboard => {
            matches!(tier, ComputerUseAppTier::Full)
        }
    }
}

fn grant_tier_for_app(
    grants: &[ComputerUseAppGrant],
    app: &ComputerUseDetectedApp,
) -> Option<ComputerUseAppTier> {
    // Windows reports a running app as its executable (`Notepad.exe`); a grant is the display
    // name (`Notepad`). A trailing `.exe` on the app name is the only tolerated difference.
    let app_stem = bare_executable_stem(&app.display_name);
    grants
        .iter()
        .find(|grant| {
            grant.bundle_id == app.bundle_id
                || grant.display_name.eq_ignore_ascii_case(&app.display_name)
                || app_stem
                    .as_deref()
                    .is_some_and(|stem| grant.display_name.eq_ignore_ascii_case(stem))
        })
        .map(|grant| ComputerUseAppTier::from_str(&grant.tier))
}

fn validate_frontmost_tier(
    grants: &[ComputerUseAppGrant],
    frontmost: Option<ComputerUseDetectedApp>,
    action_kind: ComputerUseActionKind,
    tool_name: &str,
) -> Option<ComputerUseToolCallOutput> {
    let frontmost = frontmost?;
    let Some(tier) = grant_tier_for_app(grants, &frontmost) else {
        return Some(ComputerUseToolCallOutput::error_text(
            format!(
                "\"{}\" is not in the allowed applications and is currently in front. Take a new screenshot before acting.",
                frontmost.display_name
            ),
            "app_not_granted",
            tool_name,
        ));
    };
    if tier_satisfies(tier, action_kind) {
        return None;
    }
    Some(ComputerUseToolCallOutput::error_text(
        tier_insufficient_message(&frontmost.display_name, tier, action_kind),
        "tier_insufficient",
        tool_name,
    ))
}

fn validate_hit_test_tier(
    grants: &[ComputerUseAppGrant],
    target: Option<ComputerUseDetectedApp>,
    action_kind: ComputerUseActionKind,
    tool_name: &str,
) -> Option<ComputerUseToolCallOutput> {
    let target = target?;
    let Some(tier) = grant_tier_for_app(grants, &target) else {
        return Some(ComputerUseToolCallOutput::error_text(
            format!(
                "Click at these coordinates would land on \"{}\", which is not in the allowed applications. Take a fresh screenshot.",
                target.display_name
            ),
            "app_not_granted",
            tool_name,
        ));
    };
    if tier_satisfies(tier, action_kind) {
        return None;
    }
    Some(ComputerUseToolCallOutput::error_text(
        tier_insufficient_message(&target.display_name, tier, action_kind),
        "tier_insufficient",
        tool_name,
    ))
}

fn tier_insufficient_message(
    display_name: &str,
    tier: ComputerUseAppTier,
    action_kind: ComputerUseActionKind,
) -> String {
    match (tier, action_kind) {
        (ComputerUseAppTier::Read, _) => format!(
            "\"{display_name}\" is granted at tier \"read\"; screenshots are allowed, but clicks and typing are blocked."
        ),
        (ComputerUseAppTier::Click, ComputerUseActionKind::Keyboard) => format!(
            "\"{display_name}\" is granted at tier \"click\"; typing, key presses, and paste require tier \"full\"."
        ),
        (ComputerUseAppTier::Click, ComputerUseActionKind::MouseFull) => format!(
            "\"{display_name}\" is granted at tier \"click\"; right-click, middle-click, drag, and clicks with modifier keys require tier \"full\"."
        ),
        _ => format!(
            "\"{display_name}\" grant tier \"{}\" is insufficient for this action.",
            tier.as_str()
        ),
    }
}

fn missing_grant_flag_message(
    action: &ComputerUseAction,
    flags: ComputerUseGrantFlags,
    platform: ComputerUsePlatform,
) -> Option<&'static str> {
    match action {
        ComputerUseAction::ReadClipboard if !flags.clipboard_read => {
            Some("read_clipboard requires the clipboardRead grant from request_access.")
        }
        ComputerUseAction::WriteClipboard { .. } if !flags.clipboard_write => {
            Some("write_clipboard requires the clipboardWrite grant from request_access.")
        }
        ComputerUseAction::Click {
            modifiers: Some(text),
            ..
        }
        | ComputerUseAction::Key { text, .. }
        | ComputerUseAction::HoldKey { text, .. }
            if !flags.system_key_combos && is_system_key_combo(text, platform) =>
        {
            Some(
                "This is a system-level shortcut. Request the systemKeyCombos grant via request_access to use it.",
            )
        }
        _ => None,
    }
}

/// 旧 TS `keyBlocklist.ts` 的 Rust parity：规范化 modifier alias，并按平台拦截系统快捷键。
pub fn is_system_key_combo(sequence: &str, platform: ComputerUsePlatform) -> bool {
    let (modifiers, keys) = partition_key_sequence(sequence);
    let prefix = if modifiers.is_empty() {
        String::new()
    } else {
        format!("{}+", modifiers.join("+"))
    };
    let candidates = if keys.is_empty() {
        vec![modifiers.join("+")]
    } else {
        keys.into_iter()
            .map(|key| format!("{prefix}{key}"))
            .collect::<Vec<_>>()
    };
    candidates
        .iter()
        .any(|candidate| blocked_system_key_combo(candidate, platform))
}

fn partition_key_sequence(sequence: &str) -> (Vec<String>, Vec<String>) {
    let mut modifiers = Vec::<String>::new();
    let mut keys = Vec::<String>::new();
    for part in sequence
        .split('+')
        .map(|part| part.trim().to_ascii_lowercase())
        .filter(|part| !part.is_empty())
    {
        if let Some(canonical) = canonical_modifier(&part) {
            if !modifiers.iter().any(|existing| existing == canonical) {
                modifiers.push(canonical.to_string());
            }
        } else {
            keys.push(part);
        }
    }
    modifiers.sort_by_key(|modifier| match modifier.as_str() {
        "ctrl" => 0,
        "alt" => 1,
        "shift" => 2,
        "meta" => 3,
        _ => 4,
    });
    (modifiers, keys)
}

fn canonical_modifier(part: &str) -> Option<&'static str> {
    match part {
        "meta" | "super" | "command" | "cmd" | "windows" | "win" => Some("meta"),
        "ctrl" | "control" | "lctrl" | "lcontrol" | "rctrl" | "rcontrol" => Some("ctrl"),
        "shift" | "lshift" | "rshift" => Some("shift"),
        "alt" | "option" => Some("alt"),
        _ => None,
    }
}

fn blocked_system_key_combo(candidate: &str, platform: ComputerUsePlatform) -> bool {
    const DARWIN: &[&str] = &[
        "meta+q",
        "shift+meta+q",
        "alt+meta+escape",
        "meta+tab",
        "meta+space",
        "ctrl+meta+q",
    ];
    const WIN32: &[&str] = &["ctrl+alt+delete", "alt+f4", "alt+tab", "meta+l", "meta+d"];
    match platform {
        ComputerUsePlatform::Darwin => DARWIN.contains(&candidate),
        ComputerUsePlatform::Win32 => WIN32.contains(&candidate),
        ComputerUsePlatform::Other => DARWIN.contains(&candidate) || WIN32.contains(&candidate),
    }
}

/// 解析 MCP tools/call 请求为结构化请求。
pub fn parse_computer_use_tool_request(
    name: &str,
    arguments: &Value,
    capabilities: &ComputerUseRuntimeCapabilities,
) -> Result<ComputerUseToolRequest, String> {
    match name {
        "request_access" => Ok(ComputerUseToolRequest::Access(parse_access_request(
            arguments, false,
        )?)),
        "request_teach_access" => {
            if !capabilities.teach_mode {
                return Err(
                    "request_teach_access is unavailable because teach mode is disabled."
                        .to_string(),
                );
            }
            Ok(ComputerUseToolRequest::Access(parse_access_request(
                arguments, true,
            )?))
        }
        "teach_step" => {
            if !capabilities.teach_mode {
                return Err("teach_step is unavailable because teach mode is disabled.".to_string());
            }
            Ok(ComputerUseToolRequest::Action(
                ComputerUseAction::TeachStep(parse_teach_step(arguments, "teach_step")?),
            ))
        }
        "teach_batch" => {
            if !capabilities.teach_mode {
                return Err(
                    "teach_batch is unavailable because teach mode is disabled.".to_string()
                );
            }
            let object = as_object(arguments)?;
            let steps = required_array(object, "steps")?;
            if steps.is_empty() {
                return Err("steps must contain at least one item.".to_string());
            }
            let mut parsed = Vec::with_capacity(steps.len());
            for (index, step) in steps.iter().enumerate() {
                parsed.push(parse_teach_step(step, &format!("steps[{index}]"))?);
            }
            Ok(ComputerUseToolRequest::Action(
                ComputerUseAction::TeachBatch { steps: parsed },
            ))
        }
        _ => Ok(ComputerUseToolRequest::Action(parse_computer_use_action(
            name, arguments, false,
        )?)),
    }
}

fn parse_access_request(
    arguments: &Value,
    teach_mode: bool,
) -> Result<ComputerUseAccessRequest, String> {
    let object = as_object(arguments)?;
    let apps = required_string_array(object, "apps")?;
    if apps.is_empty() {
        return Err("apps must contain at least one application.".to_string());
    }
    let reason = required_string(object, "reason")?;
    if reason.trim().is_empty() {
        return Err("reason must not be empty.".to_string());
    }
    let flags = if teach_mode {
        ComputerUseGrantFlags::default()
    } else {
        ComputerUseGrantFlags {
            clipboard_read: optional_bool(object, "clipboardRead")?,
            clipboard_write: optional_bool(object, "clipboardWrite")?,
            system_key_combos: optional_bool(object, "systemKeyCombos")?,
        }
    };
    Ok(ComputerUseAccessRequest::parsed(
        apps, reason, flags, teach_mode,
    ))
}

fn parse_teach_step(arguments: &Value, label: &str) -> Result<ComputerUseTeachStep, String> {
    let object = as_object(arguments).map_err(|error| format!("{label}: {error}"))?;
    let explanation =
        required_string(object, "explanation").map_err(|error| format!("{label}.{error}"))?;
    let next_preview =
        required_string(object, "next_preview").map_err(|error| format!("{label}.{error}"))?;
    let actions_value = object
        .get("actions")
        .ok_or_else(|| format!("{label}.actions is required"))?;
    let actions_array = actions_value
        .as_array()
        .ok_or_else(|| format!("{label}.actions must be an array"))?;
    let mut actions = Vec::with_capacity(actions_array.len());
    for (index, action) in actions_array.iter().enumerate() {
        let action_name = action
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{label}.actions[{index}].action must be a string"))?;
        actions.push(
            parse_computer_use_action(action_name, action, true)
                .map_err(|error| format!("{label}.actions[{index}]: {error}"))?,
        );
    }
    Ok(ComputerUseTeachStep {
        explanation,
        next_preview,
        anchor: optional_coordinate(object, "anchor")?,
        actions,
    })
}

fn parse_computer_use_action(
    name: &str,
    arguments: &Value,
    batch_item: bool,
) -> Result<ComputerUseAction, String> {
    let object = as_object(arguments)?;
    match name {
        "screenshot" => Ok(ComputerUseAction::Screenshot {
            save_to_disk: optional_bool(object, "save_to_disk")?,
        }),
        "zoom" => Ok(ComputerUseAction::Zoom {
            region: required_region(object, "region")?,
            save_to_disk: optional_bool(object, "save_to_disk")?,
        }),
        "left_click" => parse_click(object, ComputerUseMouseButton::Left, 1),
        "double_click" => parse_click(object, ComputerUseMouseButton::Left, 2),
        "triple_click" => parse_click(object, ComputerUseMouseButton::Left, 3),
        "right_click" => parse_click(object, ComputerUseMouseButton::Right, 1),
        "middle_click" => parse_click(object, ComputerUseMouseButton::Middle, 1),
        "type" => Ok(ComputerUseAction::Type {
            text: required_string(object, "text")?,
        }),
        "key" => Ok(ComputerUseAction::Key {
            text: required_string(object, "text")?,
            repeat: optional_u32_range(object, "repeat", 1, 100)?.unwrap_or(1),
        }),
        "scroll" => Ok(ComputerUseAction::Scroll {
            coordinate: required_coordinate(object, "coordinate")?,
            direction: required_scroll_direction(object, "scroll_direction")?,
            amount: optional_u32_range(object, "scroll_amount", 0, 100)?
                .ok_or_else(|| "scroll_amount is required".to_string())?,
        }),
        "left_click_drag" => Ok(ComputerUseAction::Drag {
            start_coordinate: optional_coordinate(object, "start_coordinate")?,
            coordinate: required_coordinate(object, "coordinate")?,
        }),
        "mouse_move" => Ok(ComputerUseAction::MouseMove {
            coordinate: required_coordinate(object, "coordinate")?,
        }),
        "open_application" if !batch_item => Ok(ComputerUseAction::OpenApplication {
            app: required_string(object, "app")?,
            url: optional_string(object, "url")?,
        }),
        "switch_display" if !batch_item => Ok(ComputerUseAction::SwitchDisplay {
            display: required_string(object, "display")?,
        }),
        "list_granted_applications" if !batch_item => {
            Ok(ComputerUseAction::ListGrantedApplications)
        }
        "read_clipboard" if !batch_item => Ok(ComputerUseAction::ReadClipboard),
        "write_clipboard" if !batch_item => Ok(ComputerUseAction::WriteClipboard {
            text: required_string(object, "text")?,
        }),
        "wait" => Ok(ComputerUseAction::Wait {
            duration_seconds: required_number_range(object, "duration", 0.0, 100.0)?,
        }),
        "cursor_position" => Ok(ComputerUseAction::CursorPosition),
        "hold_key" => Ok(ComputerUseAction::HoldKey {
            text: required_string(object, "text")?,
            duration_seconds: required_number_range(object, "duration", 0.0, 100.0)?,
        }),
        "left_mouse_down" => Ok(ComputerUseAction::LeftMouseDown),
        "left_mouse_up" => Ok(ComputerUseAction::LeftMouseUp),
        "computer_batch" if !batch_item => {
            let actions = required_array(object, "actions")?;
            if actions.is_empty() {
                return Err("actions must contain at least one item.".to_string());
            }
            let mut parsed = Vec::with_capacity(actions.len());
            for (index, action) in actions.iter().enumerate() {
                let action_name = action
                    .get("action")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("actions[{index}].action must be a string"))?;
                parsed.push(
                    parse_computer_use_action(action_name, action, true)
                        .map_err(|error| format!("actions[{index}]: {error}"))?,
                );
            }
            Ok(ComputerUseAction::Batch { actions: parsed })
        }
        "request_access" | "request_teach_access" | "teach_step" | "teach_batch" => {
            Err(format!("{name} is not allowed inside action arrays."))
        }
        other => Err(format!("Unknown tool \"{other}\".")),
    }
}

fn parse_click(
    object: &serde_json::Map<String, Value>,
    button: ComputerUseMouseButton,
    count: u8,
) -> Result<ComputerUseAction, String> {
    Ok(ComputerUseAction::Click {
        button,
        count,
        coordinate: required_coordinate(object, "coordinate")?,
        modifiers: optional_string(object, "text")?,
    })
}

fn as_object(value: &Value) -> Result<&serde_json::Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| "arguments must be an object".to_string())
}

fn required_array<'a>(
    object: &'a serde_json::Map<String, Value>,
    key: &str,
) -> Result<&'a Vec<Value>, String> {
    object
        .get(key)
        .ok_or_else(|| format!("{key} is required"))?
        .as_array()
        .ok_or_else(|| format!("{key} must be an array"))
}

fn required_string_array(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Vec<String>, String> {
    required_array(object, key)?
        .iter()
        .enumerate()
        .map(|(index, value)| {
            value
                .as_str()
                .map(|item| item.to_string())
                .ok_or_else(|| format!("{key}[{index}] must be a string"))
        })
        .collect()
}

/// Accepts only plain http(s) URLs, so the value can never become a browser flag or a local path.
fn validate_open_url(url: &str) -> Result<String, String> {
    if url.trim().chars().any(|c| c.is_control()) || url.trim_matches(' ').len() != url.trim().len() {
        return Err("url contains control characters; remove them".to_string());
    }
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("url must start with http:// or https://".to_string());
    }
    if url.len() > 2048 || url.chars().any(|c| c.is_control() || c.is_whitespace() || c == '"') {
        return Err("url contains whitespace, quotes or control characters; percent-encode it".to_string());
    }
    Ok(url.to_string())
}

fn required_string(object: &serde_json::Map<String, Value>, key: &str) -> Result<String, String> {
    object
        .get(key)
        .ok_or_else(|| format!("{key} is required"))?
        .as_str()
        .map(|value| value.to_string())
        .ok_or_else(|| format!("{key} must be a string"))
}

fn optional_string(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<String>, String> {
    object
        .get(key)
        .map(|value| {
            value
                .as_str()
                .map(|value| value.to_string())
                .ok_or_else(|| format!("{key} must be a string"))
        })
        .transpose()
}

fn optional_bool(object: &serde_json::Map<String, Value>, key: &str) -> Result<bool, String> {
    object
        .get(key)
        .map(|value| {
            value
                .as_bool()
                .ok_or_else(|| format!("{key} must be a boolean"))
        })
        .transpose()
        .map(|value| value.unwrap_or(false))
}

fn required_coordinate(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<ComputerUseCoordinate, String> {
    optional_coordinate(object, key)?.ok_or_else(|| format!("{key} is required"))
}

fn optional_coordinate(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<ComputerUseCoordinate>, String> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    let array = value
        .as_array()
        .ok_or_else(|| format!("{key} must be an array of length 2"))?;
    if array.len() != 2 {
        return Err(format!("{key} must be an array of length 2"));
    }
    let x = finite_non_negative_number(&array[0], &format!("{key}[0]"))?;
    let y = finite_non_negative_number(&array[1], &format!("{key}[1]"))?;
    Ok(Some(ComputerUseCoordinate { x, y }))
}

fn required_region(object: &serde_json::Map<String, Value>, key: &str) -> Result<[i64; 4], String> {
    let value = object
        .get(key)
        .ok_or_else(|| format!("{key} is required"))?;
    let array = value
        .as_array()
        .ok_or_else(|| format!("{key} must be an array of 4 integers"))?;
    if array.len() != 4 {
        return Err(format!("{key} must be an array of 4 integers"));
    }
    let mut region = [0_i64; 4];
    for (index, value) in array.iter().enumerate() {
        region[index] = value
            .as_i64()
            .ok_or_else(|| format!("{key}[{index}] must be an integer"))?;
        if region[index] < 0 {
            return Err(format!("{key}[{index}] must be non-negative"));
        }
    }
    Ok(region)
}

fn required_scroll_direction(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<ComputerUseScrollDirection, String> {
    match required_string(object, key)?.as_str() {
        "up" => Ok(ComputerUseScrollDirection::Up),
        "down" => Ok(ComputerUseScrollDirection::Down),
        "left" => Ok(ComputerUseScrollDirection::Left),
        "right" => Ok(ComputerUseScrollDirection::Right),
        other => Err(format!("{key} has unsupported value \"{other}\"")),
    }
}

fn optional_u32_range(
    object: &serde_json::Map<String, Value>,
    key: &str,
    min: u32,
    max: u32,
) -> Result<Option<u32>, String> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    let Some(number) = value.as_u64() else {
        return Err(format!("{key} must be an integer"));
    };
    let number = u32::try_from(number).map_err(|_| format!("{key} is out of range"))?;
    if number < min || number > max {
        return Err(format!("{key} must be between {min} and {max}"));
    }
    Ok(Some(number))
}

fn required_number_range(
    object: &serde_json::Map<String, Value>,
    key: &str,
    min: f64,
    max: f64,
) -> Result<f64, String> {
    let value = object
        .get(key)
        .ok_or_else(|| format!("{key} is required"))?;
    let number = finite_non_negative_number(value, key)?;
    if number < min || number > max {
        return Err(format!("{key} must be between {min} and {max}"));
    }
    Ok(number)
}

fn finite_non_negative_number(value: &Value, label: &str) -> Result<f64, String> {
    let Some(number) = value.as_f64() else {
        return Err(format!("{label} must be a finite number"));
    };
    if !number.is_finite() || number < 0.0 {
        return Err(format!("{label} must be a finite non-negative number"));
    }
    Ok(number)
}

/// 默认未接线 runtime。
#[derive(Debug, Default, Clone, Copy)]
pub struct NotWiredComputerUseRuntime;

impl ComputerUseRuntime for NotWiredComputerUseRuntime {
    fn call_tool(&self, name: &str, _arguments: &Value) -> ComputerUseToolCallOutput {
        ComputerUseToolCallOutput::error_text(COMPUTER_USE_NOT_WIRED_MESSAGE, "not-wired", name)
    }
}

/// 运行 Computer Use MCP 的 stdio JSON-RPC 循环。
///
/// `reader` 提供 MCP client 写入的 newline-delimited JSON-RPC 消息。
/// `writer` 接收每个有 id 请求的 JSON-RPC response。
/// 该函数不会访问桌面、不会启动浏览器、不会读取剪贴板，也不会写入配置。
pub fn run_computer_use_mcp_stdio_loop<R, W>(reader: R, writer: W) -> Result<(), String>
where
    R: BufRead,
    W: Write + Send,
{
    run_computer_use_mcp_stdio_loop_with_runtime(reader, writer, &NotWiredComputerUseRuntime)
}

/// 使用注入 runtime 运行 Computer Use MCP 的 stdio JSON-RPC 循环。
pub fn run_computer_use_mcp_stdio_loop_with_runtime<R, W>(
    reader: R,
    writer: W,
    runtime: &dyn ComputerUseRuntime,
) -> Result<(), String>
where
    R: BufRead,
    W: Write + Send,
{
    run_computer_use_mcp_stdio_loop_with_server_requests(
        reader,
        writer,
        runtime,
        &ServerRequestHub::new(),
    )
}

/// 使用注入 runtime 与 server-request hub 运行 stdio 循环。
///
/// hub 让工具线程可以向客户端发 request（如 `elicitation/create`），客户端的应答由本循环
/// 直接投递给 hub，不经过 `tools/call` 的忙碌门。
pub fn run_computer_use_mcp_stdio_loop_with_server_requests<R, W>(
    reader: R,
    writer: W,
    runtime: &dyn ComputerUseRuntime,
    hub: &ServerRequestHub,
) -> Result<(), String>
where
    R: BufRead,
    W: Write + Send,
{
    let (response_tx, response_rx) = std::sync::mpsc::sync_channel::<OutboundMessage>(16);
    let (writer_error_tx, writer_error_rx) = std::sync::mpsc::sync_channel::<String>(1);
    std::thread::scope(|scope| -> Result<(), String> {
        // Dropped when this closure returns, before the scope joins its threads.
        let _attachment = hub.attach(response_tx.clone());
        scope.spawn(move || {
            let mut writer = writer;
            for message in response_rx {
                if let Err(error) = write_computer_use_mcp_response(&mut writer, &message) {
                    let _ = writer_error_tx.send(error);
                    break;
                }
            }
        });
        for line_result in reader.lines() {
            let line = line_result.map_err(|error| {
                t_with_params(
                    "mcp.computerUseStdinReadFailed",
                    &[("error", &error.to_string())],
                )
            })?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let message: McpJsonRpcMessage = serde_json::from_str(trimmed).map_err(|error| {
                t_with_params(
                    "mcp.computerUseJsonRpcParseFailed",
                    &[("error", &error.to_string())],
                )
            })?;
            // A client answer to one of our server requests: no method, id plus result or error.
            // Delivered here, before the tools/call busy gate, so it can never be refused as busy.
            if let McpJsonRpcMessage::Response(response) = message {
                hub.deliver_response(response);
                continue;
            }
            if let McpJsonRpcMessage::Request(request) = message {
                if request.method == "initialize" {
                    hub.record_initialize_params(request.params.as_ref());
                }
                if request.method == "tools/call" {
                    let request_id = request.id.clone();
                    match runtime.begin_tool_request(&request_id) {
                        Ok(()) => {
                            let response_tx = response_tx.clone();
                            scope.spawn(move || {
                                // Released explicitly, *before* the response is sent. A client that
                                // issues its next call the moment it reads this answer would
                                // otherwise race the guard's drop and get "another request is
                                // active". The guard still covers a panic on the way out.
                                let mut request_guard =
                                    Some(ComputerUseRequestGuard::new(runtime, request_id));
                                let response_id = request.id.clone();
                                let response =
                                    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                                        || dispatch_computer_use_mcp_request(request, runtime),
                                    )) {
                                        Ok(response) => response,
                                        Err(_) => McpJsonRpcWireResponse::ok(
                                            response_id,
                                            ComputerUseToolCallOutput::error_text(
                                                "computer-use worker panicked",
                                                "computer_use_worker_panic",
                                                "tools/call",
                                            )
                                            .into_mcp_result(),
                                        ),
                                    };
                                drop(request_guard.take());
                                let _ = response_tx.send(OutboundMessage::Response(response));
                            });
                        }
                        Err(error) => {
                            response_tx
                                .send(OutboundMessage::Response(computer_use_request_busy_response(
                                    request.id, error,
                                )))
                                .map_err(|_| t("mcp.computerUseStdoutWriterStopped").to_string())?;
                        }
                    }
                    continue;
                }
                if let Some(response) =
                    handle_computer_use_mcp_message(McpJsonRpcMessage::Request(request), runtime)
                {
                    response_tx
                        .send(OutboundMessage::Response(response))
                        .map_err(|_| t("mcp.computerUseStdoutWriterStopped").to_string())?;
                }
                continue;
            }
            if let Some(response) = handle_computer_use_mcp_message(message, runtime) {
                response_tx
                    .send(OutboundMessage::Response(response))
                    .map_err(|_| t("mcp.computerUseStdoutWriterStopped").to_string())?;
            }
        }
        drop(response_tx);
        Ok(())
    })?;
    match writer_error_rx.try_recv() {
        Ok(error) => Err(error),
        Err(std::sync::mpsc::TryRecvError::Empty)
        | Err(std::sync::mpsc::TryRecvError::Disconnected) => Ok(()),
    }
}

fn write_computer_use_mcp_response<W: Write, T: Serialize>(
    writer: &mut W,
    response: &T,
) -> Result<(), String> {
    let response_json = serde_json::to_string(response).map_err(|error| {
        t_with_params(
            "mcp.computerUseResponseSerializeFailed",
            &[("error", &error.to_string())],
        )
    })?;
    writer
        .write_all(response_json.as_bytes())
        .map_err(|error| {
            t_with_params(
                "mcp.computerUseStdoutWriteFailed",
                &[("error", &error.to_string())],
            )
        })?;
    writer.write_all(b"\n").map_err(|error| {
        t_with_params(
            "mcp.computerUseStdoutNewlineFailed",
            &[("error", &error.to_string())],
        )
    })?;
    writer.flush().map_err(|error| {
        t_with_params(
            "mcp.computerUseStdoutFlushFailed",
            &[("error", &error.to_string())],
        )
    })
}

/// 处理一行 Computer Use MCP JSON-RPC 消息。
///
/// `line` 是单行 JSON-RPC 文本；返回值为可写回的响应。
/// JSON-RPC notification 没有 id，因此按协议不返回 response。
pub fn handle_computer_use_mcp_json_line(
    line: &str,
) -> Result<Option<McpJsonRpcWireResponse>, String> {
    handle_computer_use_mcp_json_line_with_runtime(line, &NotWiredComputerUseRuntime)
}

/// 使用注入 runtime 处理一行 Computer Use MCP JSON-RPC 消息。
pub fn handle_computer_use_mcp_json_line_with_runtime(
    line: &str,
    runtime: &dyn ComputerUseRuntime,
) -> Result<Option<McpJsonRpcWireResponse>, String> {
    let message: McpJsonRpcMessage = serde_json::from_str(line).map_err(|error| {
        t_with_params(
            "mcp.computerUseJsonRpcParseFailed",
            &[("error", &error.to_string())],
        )
    })?;
    Ok(handle_computer_use_mcp_message(message, runtime))
}

fn handle_computer_use_mcp_message(
    message: McpJsonRpcMessage,
    runtime: &dyn ComputerUseRuntime,
) -> Option<McpJsonRpcWireResponse> {
    match message {
        McpJsonRpcMessage::Request(request) => {
            Some(handle_computer_use_mcp_request(request, runtime))
        }
        McpJsonRpcMessage::Notification(notification) => {
            if notification.method == "notifications/cancelled" {
                if let Some(request_id) = notification
                    .params
                    .as_ref()
                    .and_then(|params| params.get("requestId"))
                    .cloned()
                    .and_then(|value| serde_json::from_value::<McpJsonRpcId>(value).ok())
                {
                    runtime.cancel_tool_request(&request_id);
                }
            }
            None
        }
        McpJsonRpcMessage::Response(_) => None,
    }
}

/// 分发 Computer Use MCP JSON-RPC request。
///
/// `request` 是已经解析的请求；返回值是标准 JSON-RPC response。
fn handle_computer_use_mcp_request(
    request: McpJsonRpcWireRequest,
    runtime: &dyn ComputerUseRuntime,
) -> McpJsonRpcWireResponse {
    if request.method != "tools/call" {
        return dispatch_computer_use_mcp_request(request, runtime);
    }
    let request_id = request.id.clone();
    if let Err(error) = runtime.begin_tool_request(&request_id) {
        return computer_use_request_busy_response(request.id, error);
    }
    let _request_guard = ComputerUseRequestGuard::new(runtime, request_id);
    let response = dispatch_computer_use_mcp_request(request, runtime);
    response
}

fn computer_use_request_busy_response(
    request_id: McpJsonRpcId,
    error: impl Into<String>,
) -> McpJsonRpcWireResponse {
    McpJsonRpcWireResponse::ok(
        request_id,
        ComputerUseToolCallOutput::error_text(error.into(), "computer_use_busy", "tools/call")
            .into_mcp_result(),
    )
}

fn dispatch_computer_use_mcp_request(
    request: McpJsonRpcWireRequest,
    runtime: &dyn ComputerUseRuntime,
) -> McpJsonRpcWireResponse {
    match request.method.as_str() {
        "initialize" => McpJsonRpcWireResponse::ok(
            request.id,
            json!({
                "protocolVersion": request
                    .params
                    .as_ref()
                    .and_then(|params| params.get("protocolVersion"))
                    .cloned()
                    .unwrap_or_else(|| json!("2025-06-18")),
                "serverInfo": {
                    "name": COMPUTER_USE_MCP_SERVER_NAME,
                    "version": COMPUTER_USE_MCP_SERVER_VERSION
                },
                "instructions": COMPUTER_USE_INSTRUCTIONS,
                "capabilities": {
                    "tools": {},
                    "logging": {}
                }
            }),
        ),
        "tools/list" => McpJsonRpcWireResponse::ok(
            request.id,
            json!({ "tools": computer_use_tools(&runtime.capabilities()) }),
        ),
        "tools/call" => {
            let tool_name = request
                .params
                .as_ref()
                .and_then(|params| params.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("<unknown>");
            let arguments = request
                .params
                .as_ref()
                .and_then(|params| params.get("arguments"))
                .cloned()
                .unwrap_or_else(|| json!({}));
            let mut result = runtime.call_tool(tool_name, &arguments);
            if let Err(error) = runtime.finish_turn() {
                result = ComputerUseToolCallOutput::error_text(
                    format!("computer-use turn cleanup failed: {error}"),
                    "turn_cleanup_failed",
                    tool_name,
                );
            }
            McpJsonRpcWireResponse::ok(request.id, result.into_mcp_result())
        }
        other => McpJsonRpcWireResponse::error(
            request.id,
            -32601,
            t_with_params("mcp.computerUseUnsupportedMethod", &[("method", other)]),
        ),
    }
}

/// 构造当前 Rust 可暴露的 Computer Use 工具列表。
///
/// 返回值按旧版 `buildComputerUseTools(..., "pixels")` 的核心工具名和 schema 形状组织。
/// 未接入真实 desktop provider 时返回空列表，避免模型看见调用后必然失败的工具。
pub fn computer_use_tools(capabilities: &ComputerUseRuntimeCapabilities) -> Vec<Value> {
    if !capabilities.desktop_provider {
        return Vec::new();
    }

    let installed_apps_hint = if capabilities.installed_apps.is_empty() {
        String::new()
    } else {
        format!(
            " Known applications: {}.",
            capabilities.installed_apps.join(", ")
        )
    };
    let request_access_tool = tool(
        "request_access",
        &format!(
            "Request user permission to control applications for this session.{installed_apps_hint}"
        ),
        json!({
            "type": "object",
            "properties": {
                "apps": {"type": "array", "items": {"type": "string"}},
                "reason": {"type": "string"},
                "clipboardRead": {"type": "boolean"},
                "clipboardWrite": {"type": "boolean"},
                "systemKeyCombos": {"type": "boolean"}
            },
            "required": ["apps", "reason"]
        }),
    );
    if !capabilities.os_permissions.all_granted() {
        let mut tools = vec![request_access_tool];
        if capabilities.teach_mode {
            tools.push(teach_mode_tools(&installed_apps_hint).remove(0));
        }
        return tools;
    }
    let text_note = if capabilities.screenshot_image_disabled {
        " This provider returns NO image: the result is a text list of the visible UI elements, each as `[index] role \"name\" at (x, y)`. Pass the (x, y) of the element you want to the click, scroll and drag tools. Take a new screenshot after every action to see what changed."
    } else {
        " The result may also include a text list of the visible UI elements with their click coordinates."
    };
    let screenshot_desc = if capabilities.screenshot_filtering {
        "Take a screenshot of the selected display. Non-allowlisted applications are hidden before capture when the provider can do so; input actions targeting ungranted apps are rejected."
    } else {
        "Take a screenshot of the selected display. Screenshots are not filtered on this provider; input actions targeting ungranted apps are rejected."
    };
    let screenshot_desc = format!("{screenshot_desc}{text_note}");
    let mut tools = vec![
        request_access_tool,
        tool(
            "screenshot",
            &screenshot_desc,
            json!({
                "type": "object",
                "properties": {
                    "save_to_disk": {"type": "boolean"}
                },
                "required": []
            }),
        ),
        tool(
            "zoom",
            "Take a higher-resolution screenshot of a region from the last full-screen screenshot.",
            json!({
                "type": "object",
                "properties": {
                    "region": {"type": "array", "items": {"type": "integer"}, "minItems": 4, "maxItems": 4},
                    "save_to_disk": {"type": "boolean"}
                },
                "required": ["region"]
            }),
        ),
        coordinate_tool("left_click", "Left-click at the given coordinates."),
        coordinate_tool("double_click", "Double-click at the given coordinates."),
        coordinate_tool("triple_click", "Triple-click at the given coordinates."),
        coordinate_tool("right_click", "Right-click at the given coordinates."),
        coordinate_tool("middle_click", "Middle-click at the given coordinates."),
        coordinate_tool("mouse_move", "Move the mouse to the given coordinates."),
        tool(
            "left_click_drag",
            "Drag from a start coordinate to an end coordinate.",
            json!({
                "type": "object",
                "properties": {
                    "start_coordinate": coordinate_schema(),
                    "coordinate": coordinate_schema()
                },
                "required": ["coordinate"]
            }),
        ),
        tool(
            "scroll",
            "Scroll at coordinates.",
            json!({
                "type": "object",
                "properties": {
                    "coordinate": coordinate_schema(),
                    "scroll_direction": {"type": "string", "enum": ["up", "down", "left", "right"]},
                    "scroll_amount": {"type": "integer", "minimum": 0, "maximum": 100},
                    "text": {"type": "string"}
                },
                "required": ["coordinate", "scroll_direction", "scroll_amount"]
            }),
        ),
        tool(
            "open_application",
            "Bring an allowed application to the front, launching it if necessary. The application must first be approved with request_access; approvals last only for the current session and are cleared when Poem restarts.",
            json!({
                "type": "object",
                "properties": {"app": {"type": "string"}, "url": {"type": "string", "description": "Optional http(s) URL. Only for browsers: the page opens at launch, so no typing or key presses are needed."}},
                "required": ["app"]
            }),
        ),
        tool(
            "switch_display",
            "Switch which monitor subsequent screenshots capture, or pass \"auto\" to return to automatic selection.",
            json!({
                "type": "object",
                "properties": {"display": {"type": "string"}},
                "required": ["display"]
            }),
        ),
        tool(
            "list_granted_applications",
            "List the applications currently in the session allowlist, plus active grant flags and coordinate mode.",
            json!({"type": "object", "properties": {}, "required": []}),
        ),
        tool(
            "read_clipboard",
            "Read the current clipboard contents as text. Requires the clipboardRead grant.",
            json!({"type": "object", "properties": {}, "required": []}),
        ),
        tool(
            "write_clipboard",
            "Write text to the clipboard. Requires the clipboardWrite grant.",
            json!({
                "type": "object",
                "properties": {"text": {"type": "string"}},
                "required": ["text"]
            }),
        ),
        tool(
            "wait",
            "Wait for a specified duration in seconds.",
            json!({
                "type": "object",
                "properties": {"duration": {"type": "number", "minimum": 0, "maximum": 100}},
                "required": ["duration"]
            }),
        ),
        tool(
            "type",
            "Type text into the frontmost allowed application.",
            json!({
                "type": "object",
                "properties": {"text": {"type": "string"}},
                "required": ["text"]
            }),
        ),
        tool(
            "key",
            "Press a key or key combination.",
            json!({
                "type": "object",
                "properties": {
                    "text": {"type": "string"},
                    "repeat": {"type": "integer", "minimum": 1, "maximum": 100}
                },
                "required": ["text"]
            }),
        ),
        tool(
            "hold_key",
            "Press and hold a key or key combination for a duration, then release.",
            json!({
                "type": "object",
                "properties": {
                    "text": {"type": "string"},
                    "duration": {"type": "number"}
                },
                "required": ["text", "duration"]
            }),
        ),
        tool(
            "cursor_position",
            "Return the current cursor position.",
            json!({"type": "object", "properties": {}, "required": []}),
        ),
        tool(
            "left_mouse_down",
            "Press the left mouse button at the current cursor position and leave it held.",
            json!({"type": "object", "properties": {}, "required": []}),
        ),
        tool(
            "left_mouse_up",
            "Release the left mouse button at the current cursor position.",
            json!({"type": "object", "properties": {}, "required": []}),
        ),
        tool(
            "computer_batch",
            "Execute a sequence of computer-use actions in one tool call.",
            json!({
                "type": "object",
                "properties": {
                    "actions": {
                        "type": "array",
                        "minItems": 1,
                        "items": batch_action_item_schema()
                    }
                },
                "required": ["actions"]
            }),
        ),
    ];
    if capabilities.teach_mode {
        tools.extend(teach_mode_tools(&installed_apps_hint));
    }
    if capabilities.screenshot_image_disabled {
        // Zoom crops pixels; without an image there is nothing to crop.
        tools.retain(|tool| tool.get("name").and_then(Value::as_str) != Some("zoom"));
    }
    tools
}

fn teach_mode_tools(installed_apps_hint: &str) -> Vec<Value> {
    vec![
        tool(
            "request_teach_access",
            &format!(
                "Request teach-mode access when the user wants to learn a workflow. Same app allowlist semantics as request_access.{installed_apps_hint}"
            ),
            json!({
                "type": "object",
                "properties": {
                    "apps": {"type": "array", "items": {"type": "string"}},
                    "reason": {"type": "string"}
                },
                "required": ["apps", "reason"]
            }),
        ),
        tool(
            "teach_step",
            "Show one teach-mode tooltip, optionally execute actions, and return the post-step state.",
            teach_step_schema(),
        ),
        tool(
            "teach_batch",
            "Queue multiple teach-mode steps in one call.",
            json!({
                "type": "object",
                "properties": {
                    "steps": {
                        "type": "array",
                        "items": teach_step_schema()
                    }
                },
                "required": ["steps"]
            }),
        ),
    ]
}

fn teach_step_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "explanation": {"type": "string"},
            "anchor": coordinate_schema(),
            "actions": {
                "type": "array",
                "items": batch_action_item_schema()
            },
            "next_preview": {
                "type": "string"
            }
        },
        "required": ["explanation", "next_preview", "actions"]
    })
}

fn batch_action_item_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": {
                "type": "string",
                "enum": [
                    "key",
                    "type",
                    "mouse_move",
                    "left_click",
                    "left_click_drag",
                    "right_click",
                    "middle_click",
                    "double_click",
                    "triple_click",
                    "scroll",
                    "hold_key",
                    "screenshot",
                    "cursor_position",
                    "left_mouse_down",
                    "left_mouse_up",
                    "wait"
                ]
            },
            "coordinate": coordinate_schema(),
            "start_coordinate": coordinate_schema(),
            "text": {"type": "string"},
            "scroll_direction": {"type": "string", "enum": ["up", "down", "left", "right"]},
            "scroll_amount": {"type": "integer", "minimum": 0, "maximum": 100},
            "duration": {"type": "number", "minimum": 0, "maximum": 100},
            "repeat": {"type": "integer", "minimum": 1, "maximum": 100}
        },
        "required": ["action"]
    })
}

/// 构造带坐标参数的工具。
fn coordinate_tool(name: &str, description: &str) -> Value {
    tool(
        name,
        description,
        json!({
            "type": "object",
            "properties": {
                "coordinate": coordinate_schema(),
                "text": {"type": "string"}
            },
            "required": ["coordinate"]
        }),
    )
}

/// 构造 MCP tool 对象。
fn tool(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema
    })
}

/// 构造像素坐标 schema。
fn coordinate_schema() -> Value {
    json!({
        "type": "array",
        "items": {"type": "number"},
        "minItems": 2,
        "maxItems": 2,
        "description": "(x, y): Horizontal and vertical pixel positions read directly from the most recent screenshot image."
    })
}

#[cfg(test)]
mod tests {
    use super::{
        COMPUTER_USE_NOT_WIRED_MESSAGE, effective_os_permissions, permissions_satisfy_gate, ComputerUseAccessRequest, ComputerUseAction,
        ComputerUseAppGrant, ComputerUseAppTier, ComputerUseCoordinate, ComputerUseDesktopProvider,
        ComputerUseDetectedApp, ComputerUseDisplayGeometry, ComputerUseInstalledApp,
        ComputerUseLockState, ComputerUseMouseButton, ComputerUseOsPermissionState,
        ComputerUseOsPermissions, ComputerUsePixelStalenessResult, ComputerUsePlatform,
        ComputerUseResolvePrepareCaptureResult, ComputerUseRuntime, ComputerUseRuntimeCapabilities,
        ComputerUseScreenshotSnapshot, ComputerUseSessionRuntime, ComputerUseSessionState,
        ComputerUseTeachDecision, ComputerUseToolCallOutput, ComputerUseWindowDisplay,
        ComputerUseWindowLocation, McpJsonRpcId, handle_computer_use_mcp_json_line,
        handle_computer_use_mcp_json_line_with_runtime, is_system_key_combo,
        parse_computer_use_tool_request, run_computer_use_mcp_stdio_loop,
        run_computer_use_mcp_stdio_loop_with_runtime, scale_computer_use_coordinate,
    };
    use base64::Engine as _;
    use crate::host_shim::OutboundAuditChannel;
    use serde_json::Value;
    use std::io::{Cursor, Read, Write};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    };

    fn computer_use_audit_test_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn production_session_state_recovers_after_lock_poisoning() {
        let runtime = ComputerUseSessionRuntime::new((), ComputerUseRuntimeCapabilities::default());
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _state = runtime.state.0.lock().expect("initial state lock");
            panic!("poison Computer Use state");
        }));

        assert_eq!(runtime.session_state(), ComputerUseSessionState::default());
    }

    struct ChannelReader {
        receiver: mpsc::Receiver<Vec<u8>>,
        current: Cursor<Vec<u8>>,
    }

    impl Read for ChannelReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            loop {
                let read = self.current.read(buffer)?;
                if read > 0 {
                    return Ok(read);
                }
                match self.receiver.recv() {
                    Ok(bytes) => self.current = Cursor::new(bytes),
                    Err(_) => return Ok(0),
                }
            }
        }
    }

    #[derive(Clone, Default)]
    struct SharedWriter(Arc<Mutex<Vec<u8>>>);

    impl Write for SharedWriter {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buffer);
            Ok(buffer.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct UnreportedOsPermissionsProvider;

    impl ComputerUseDesktopProvider for UnreportedOsPermissionsProvider {
        fn request_access(&self, _request: &ComputerUseAccessRequest) -> ComputerUseToolCallOutput {
            ComputerUseToolCallOutput::error_text(
                "permission provider unavailable",
                "permission_denied",
                "request_access",
            )
        }

        fn perform_action(&self, _action: &ComputerUseAction) -> ComputerUseToolCallOutput {
            ComputerUseToolCallOutput::text("must not execute")
        }
    }

    struct EnvVarGuard {
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl EnvVarGuard {
        fn computer_use() -> Self {
            let keys = vec![
                super::COMPUTER_USE_PYTHON_ENV,
                super::COMPUTER_USE_HELPER_ENV,
                super::COMPUTER_USE_LOCK_PATH_ENV,
                super::COMPUTER_USE_HOST_BUNDLE_ID_ENV,
                super::COMPUTER_USE_AUTO_UNHIDE_ENV,
                super::COMPUTER_USE_USER_DENIED_BUNDLE_IDS_ENV,
                super::COMPUTER_USE_TEACH_STEP_COMMAND_ENV,
                super::COMPUTER_USE_TEACH_WORKING_COMMAND_ENV,
                super::COMPUTER_USE_PERMISSION_COMMAND_ENV,
            ];
            let saved = keys
                .into_iter()
                .map(|key| (key, std::env::var_os(key)))
                .collect::<Vec<_>>();
            for (key, _) in &saved {
                Self::remove(key);
            }
            Self { saved }
        }

        fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) {
            // 使用此辅助函数的测试持有 `computer_use_env_lock`，因此环境变量修改是序列化的。
            unsafe { std::env::set_var(key, value) };
        }

        fn remove(key: &'static str) {
            // 使用此辅助函数的测试持有 `computer_use_env_lock`，因此环境变量修改是序列化的。
            unsafe { std::env::remove_var(key) };
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            for (key, value) in &self.saved {
                match value {
                    Some(value) => EnvVarGuard::set(key, value),
                    None => EnvVarGuard::remove(key),
                }
            }
        }
    }

    fn computer_use_env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    #[derive(Default)]
    struct FixtureComputerUseRuntime {
        calls: Mutex<Vec<(String, Value)>>,
        capabilities: ComputerUseRuntimeCapabilities,
        active_request: Mutex<Option<McpJsonRpcId>>,
    }

    #[derive(Default)]
    struct BlockingComputerUseRuntime {
        cancelled: AtomicBool,
        successful_cancels: AtomicUsize,
        active_request: Mutex<Option<McpJsonRpcId>>,
    }

    #[derive(Default)]
    struct PanicComputerUseRuntime {
        active_request: Mutex<Option<McpJsonRpcId>>,
    }

    impl ComputerUseRuntime for PanicComputerUseRuntime {
        fn call_tool(&self, _name: &str, _arguments: &Value) -> ComputerUseToolCallOutput {
            panic!("fixture tool panic");
        }

        fn begin_tool_request(&self, request_id: &McpJsonRpcId) -> Result<(), String> {
            let mut active = self.active_request.lock().unwrap();
            if active.is_some() {
                return Err("request remained active".to_string());
            }
            *active = Some(request_id.clone());
            Ok(())
        }

        fn finish_tool_request(&self, request_id: &McpJsonRpcId) {
            let mut active = self.active_request.lock().unwrap();
            if active.as_ref() == Some(request_id) {
                *active = None;
            }
        }
    }

    impl ComputerUseRuntime for BlockingComputerUseRuntime {
        fn call_tool(&self, name: &str, _arguments: &Value) -> ComputerUseToolCallOutput {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
            while !self.cancelled.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            if self.cancelled.load(Ordering::Acquire) {
                ComputerUseToolCallOutput::text(format!("cancelled:{name}"))
            } else {
                ComputerUseToolCallOutput::error_text("cancel deadline missed", "timeout", name)
            }
        }

        fn cancel_pending_processes(&self) {
            self.cancelled.store(true, Ordering::Release);
        }

        fn begin_tool_request(&self, request_id: &McpJsonRpcId) -> Result<(), String> {
            let mut active = self.active_request.lock().unwrap();
            if active.is_some() {
                return Err("computer-use request already active".to_string());
            }
            self.cancelled.store(false, Ordering::Release);
            *active = Some(request_id.clone());
            Ok(())
        }

        fn cancel_tool_request(&self, request_id: &McpJsonRpcId) -> bool {
            if self.active_request.lock().unwrap().as_ref() != Some(request_id) {
                return false;
            }
            self.successful_cancels.fetch_add(1, Ordering::AcqRel);
            self.cancel_pending_processes();
            true
        }

        fn finish_tool_request(&self, request_id: &McpJsonRpcId) {
            let mut active = self.active_request.lock().unwrap();
            if active.as_ref() == Some(request_id) {
                *active = None;
            }
        }
    }

    impl ComputerUseRuntime for FixtureComputerUseRuntime {
        fn capabilities(&self) -> ComputerUseRuntimeCapabilities {
            self.capabilities.clone()
        }

        fn call_tool(&self, name: &str, arguments: &Value) -> ComputerUseToolCallOutput {
            self.calls
                .lock()
                .unwrap()
                .push((name.to_string(), arguments.clone()));
            let mut output = ComputerUseToolCallOutput::text(format!("runtime:{name}"));
            output.meta.insert(
                "poemai/computerUseStatus".to_string(),
                Value::String("executed".to_string()),
            );
            output.meta.insert(
                "poemai/toolName".to_string(),
                Value::String(name.to_string()),
            );
            output
        }

        fn finish_turn(&self) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap()
                .push(("finish_turn".to_string(), serde_json::json!({})));
            Ok(())
        }

        fn cancel_pending_processes(&self) {
            self.calls.lock().unwrap().push((
                "cancel_pending_processes".to_string(),
                serde_json::json!({}),
            ));
        }

        fn begin_tool_request(&self, request_id: &McpJsonRpcId) -> Result<(), String> {
            let mut active = self.active_request.lock().unwrap();
            if active.is_some() {
                return Err("fixture request already active".to_string());
            }
            *active = Some(request_id.clone());
            Ok(())
        }

        fn cancel_tool_request(&self, request_id: &McpJsonRpcId) -> bool {
            if self.active_request.lock().unwrap().as_ref() != Some(request_id) {
                return false;
            }
            self.cancel_pending_processes();
            true
        }

        fn finish_tool_request(&self, request_id: &McpJsonRpcId) {
            let mut active = self.active_request.lock().unwrap();
            if active.as_ref() == Some(request_id) {
                *active = None;
            }
        }
    }

    struct FixtureDesktopProvider {
        access_requests: Mutex<Vec<ComputerUseAccessRequest>>,
        actions: Mutex<Vec<ComputerUseAction>>,
        type_calls: Mutex<Vec<(String, super::ComputerUseTypeOptions)>>,
        platform: ComputerUsePlatform,
        frontmost: Option<ComputerUseDetectedApp>,
        app_under_point: Option<ComputerUseDetectedApp>,
        os_permissions: ComputerUseOsPermissions,
        lock_state: Option<ComputerUseLockState>,
        acquire_lock_result: Option<String>,
        prepare_result: Result<Vec<String>, String>,
        prepare_calls: Mutex<u32>,
        clipboard: Mutex<String>,
        display_geometry: Option<ComputerUseDisplayGeometry>,
        displays: Vec<ComputerUseDisplayGeometry>,
        installed_apps: Vec<ComputerUseInstalledApp>,
        running_apps: Vec<ComputerUseDetectedApp>,
        user_denied_bundle_ids: Vec<String>,
        preview_hide_set: Vec<ComputerUseDetectedApp>,
        auto_unhide_enabled: Option<bool>,
        window_locations: Vec<ComputerUseWindowLocation>,
        resolve_prepare_capture_result:
            Option<Result<ComputerUseResolvePrepareCaptureResult, String>>,
        resolve_prepare_capture_calls: Mutex<Vec<(Vec<String>, Option<i64>, bool, bool, bool)>>,
        restore_hidden_calls: Mutex<Vec<Vec<String>>>,
        teach_decisions: Mutex<Vec<Result<ComputerUseTeachDecision, String>>>,
        teach_working_calls: Mutex<u32>,
        pixel_staleness_result: Option<ComputerUsePixelStalenessResult>,
        cursor_position: ComputerUseCoordinate,
        /// Every `set_granted_targets` call, as the list of granted bundle ids it received.
        granted_target_calls: Mutex<Vec<Vec<String>>>,
        /// Text returned by `request_access`; `None` returns the plain `access-granted` text.
        access_output_text: Option<String>,
    }

    impl Default for FixtureDesktopProvider {
        fn default() -> Self {
            Self {
                access_requests: Mutex::new(Vec::new()),
                actions: Mutex::new(Vec::new()),
                type_calls: Mutex::new(Vec::new()),
                platform: ComputerUsePlatform::Other,
                frontmost: None,
                app_under_point: None,
                os_permissions: ComputerUseOsPermissions {
                    accessibility: ComputerUseOsPermissionState::Granted,
                    screen_recording: ComputerUseOsPermissionState::Granted,
                },
                lock_state: None,
                acquire_lock_result: None,
                prepare_result: Ok(Vec::new()),
                prepare_calls: Mutex::new(0),
                clipboard: Mutex::new(String::new()),
                display_geometry: None,
                displays: Vec::new(),
                installed_apps: Vec::new(),
                running_apps: Vec::new(),
                user_denied_bundle_ids: Vec::new(),
                preview_hide_set: Vec::new(),
                auto_unhide_enabled: None,
                window_locations: Vec::new(),
                resolve_prepare_capture_result: None,
                resolve_prepare_capture_calls: Mutex::new(Vec::new()),
                restore_hidden_calls: Mutex::new(Vec::new()),
                teach_decisions: Mutex::new(Vec::new()),
                teach_working_calls: Mutex::new(0),
                pixel_staleness_result: None,
                cursor_position: ComputerUseCoordinate { x: 10.0, y: 20.0 },
                granted_target_calls: Mutex::new(Vec::new()),
                access_output_text: None,
            }
        }
    }

    impl ComputerUseDesktopProvider for FixtureDesktopProvider {
        fn platform(&self) -> ComputerUsePlatform {
            self.platform
        }

        fn frontmost_app(&self) -> Option<ComputerUseDetectedApp> {
            self.frontmost.clone()
        }

        fn app_under_point(
            &self,
            _coordinate: super::ComputerUseCoordinate,
        ) -> Option<ComputerUseDetectedApp> {
            self.app_under_point.clone()
        }

        fn os_permissions(&self) -> ComputerUseOsPermissions {
            self.os_permissions
        }

        fn cu_lock_state(&self) -> Option<ComputerUseLockState> {
            self.lock_state.clone()
        }

        fn acquire_cu_lock(&self) -> Result<(), String> {
            self.acquire_lock_result.clone().map_or(Ok(()), Err)
        }

        fn prepare_for_action(
            &self,
            _allowed_bundle_ids: &[String],
            _selected_display_id: Option<i64>,
        ) -> Result<Vec<String>, String> {
            *self.prepare_calls.lock().unwrap() += 1;
            self.prepare_result.clone()
        }

        fn read_clipboard_text(&self) -> Option<String> {
            Some(self.clipboard.lock().unwrap().clone())
        }

        fn write_clipboard_text(&self, text: &str) -> Result<(), String> {
            *self.clipboard.lock().unwrap() = text.to_string();
            Ok(())
        }

        fn display_geometry(&self, _display_id: Option<i64>) -> Option<ComputerUseDisplayGeometry> {
            self.display_geometry.clone()
        }

        fn list_displays(&self) -> Result<Vec<ComputerUseDisplayGeometry>, String> {
            Ok(self.displays.clone())
        }

        fn installed_apps(&self) -> Vec<ComputerUseInstalledApp> {
            self.installed_apps.clone()
        }

        fn list_running_apps(&self) -> Vec<ComputerUseDetectedApp> {
            self.running_apps.clone()
        }

        fn user_denied_bundle_ids(&self) -> Vec<String> {
            self.user_denied_bundle_ids.clone()
        }

        fn preview_hide_set(
            &self,
            _allowed_bundle_ids: &[String],
            _selected_display_id: Option<i64>,
        ) -> Vec<ComputerUseDetectedApp> {
            self.preview_hide_set.clone()
        }

        fn auto_unhide_enabled(&self) -> Option<bool> {
            self.auto_unhide_enabled
        }

        fn window_locations(&self, _bundle_ids: &[String]) -> Vec<ComputerUseWindowLocation> {
            self.window_locations.clone()
        }

        fn resolve_prepare_capture(
            &self,
            allowed_bundle_ids: &[String],
            preferred_display_id: Option<i64>,
            auto_resolve: bool,
            do_hide: bool,
            save_to_disk: bool,
        ) -> Option<Result<ComputerUseResolvePrepareCaptureResult, String>> {
            self.resolve_prepare_capture_calls.lock().unwrap().push((
                allowed_bundle_ids.to_vec(),
                preferred_display_id,
                auto_resolve,
                do_hide,
                save_to_disk,
            ));
            self.resolve_prepare_capture_result.clone()
        }

        fn restore_hidden_apps(&self, bundle_ids: &[String]) -> Result<(), String> {
            self.restore_hidden_calls
                .lock()
                .unwrap()
                .push(bundle_ids.to_vec());
            Ok(())
        }

        fn validate_pixel_staleness(
            &self,
            _coordinate: super::ComputerUseCoordinate,
            _last_screenshot: Option<&ComputerUseScreenshotSnapshot>,
            _selected_display_id: Option<i64>,
            _allowed_bundle_ids: &[String],
        ) -> ComputerUsePixelStalenessResult {
            self.pixel_staleness_result
                .clone()
                .unwrap_or_else(ComputerUsePixelStalenessResult::skipped_valid)
        }

        fn request_access(&self, request: &ComputerUseAccessRequest) -> ComputerUseToolCallOutput {
            self.access_requests.lock().unwrap().push(request.clone());
            ComputerUseToolCallOutput::text(
                self.access_output_text
                    .clone()
                    .unwrap_or_else(|| "access-granted".to_string()),
            )
        }

        fn set_granted_targets(&self, grants: &[ComputerUseAppGrant]) {
            self.granted_target_calls
                .lock()
                .unwrap()
                .push(grants.iter().map(|grant| grant.bundle_id.clone()).collect());
        }

        fn request_teach_step(
            &self,
            _step: &super::ComputerUseTeachStep,
        ) -> Result<ComputerUseTeachDecision, String> {
            self.teach_decisions
                .lock()
                .unwrap()
                .pop()
                .unwrap_or(Ok(ComputerUseTeachDecision::Next))
        }

        fn notify_teach_step_working(&self) -> Result<(), String> {
            *self.teach_working_calls.lock().unwrap() += 1;
            Ok(())
        }

        fn type_text_with_options(
            &self,
            text: &str,
            options: super::ComputerUseTypeOptions,
        ) -> ComputerUseToolCallOutput {
            self.type_calls
                .lock()
                .unwrap()
                .push((text.to_string(), options));
            ComputerUseToolCallOutput::text("Typed.")
        }

        fn perform_action(&self, action: &ComputerUseAction) -> ComputerUseToolCallOutput {
            self.actions.lock().unwrap().push(action.clone());
            if matches!(action, ComputerUseAction::Screenshot { .. }) {
                let mut output = ComputerUseToolCallOutput {
                    content: vec![
                        serde_json::json!({"type": "image", "data": "fixture", "mimeType": "image/jpeg"}),
                    ],
                    is_error: false,
                    meta: serde_json::Map::new(),
                };
                output.meta.insert(
                    "poemai/screenshot".to_string(),
                    serde_json::json!({
                        "width": 200.0,
                        "height": 100.0,
                        "displayWidth": 1000.0,
                        "displayHeight": 500.0,
                        "originX": 0.0,
                        "originY": 0.0,
                        "displayId": 2
                    }),
                );
                return output;
            }
            if matches!(action, ComputerUseAction::CursorPosition) {
                return ComputerUseToolCallOutput::text(
                    serde_json::json!({
                        "x": self.cursor_position.x,
                        "y": self.cursor_position.y
                    })
                    .to_string(),
                );
            }
            if matches!(action, ComputerUseAction::ReadClipboard) {
                return ComputerUseToolCallOutput::text(self.clipboard.lock().unwrap().clone());
            }
            if let ComputerUseAction::WriteClipboard { text } = action {
                *self.clipboard.lock().unwrap() = text.clone();
                return ComputerUseToolCallOutput::text("Clipboard updated.");
            }
            ComputerUseToolCallOutput::text("action-ok")
        }
    }

    fn detected_app(name: &str) -> ComputerUseDetectedApp {
        ComputerUseDetectedApp {
            display_name: name.to_string(),
            bundle_id: name.to_string(),
        }
    }

    fn state_with_grant(name: &str, tier: ComputerUseAppTier) -> ComputerUseSessionState {
        ComputerUseSessionState {
            allowed_apps: vec![ComputerUseAppGrant {
                display_name: name.to_string(),
                bundle_id: name.to_string(),
                tier: tier.as_str().to_string(),
            }],
            flags: super::ComputerUseGrantFlags::default(),
            teach_mode_active: false,
            ..Default::default()
        }
    }

    /// 校验 initialize 返回 MCP serverInfo 和 tools capability。
    #[test]
    fn computer_use_mcp_initialize_returns_server_info() {
        let response = handle_computer_use_mcp_json_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
        )
        .unwrap()
        .unwrap();
        let result = response.result.unwrap();
        assert_eq!(result["serverInfo"]["name"], "computer-use");
        assert_eq!(result["capabilities"]["tools"], serde_json::json!({}));
    }

    /// 未接入 desktop provider 时，不向模型暴露必然失败的 Computer Use 工具。
    #[test]
    fn computer_use_mcp_hides_tools_without_desktop_provider() {
        let response = handle_computer_use_mcp_json_line(
            r#"{"jsonrpc":"2.0","id":"tools","method":"tools/list","params":{}}"#,
        )
        .unwrap()
        .unwrap();
        let result = response.result.unwrap();
        let tools = result["tools"].as_array().unwrap();
        assert!(tools.is_empty());
    }

    /// 校验 teach mode capability 会暴露 teach-mode 工具。
    #[test]
    fn computer_use_mcp_lists_teach_tools_when_runtime_capability_enabled() {
        let runtime = FixtureComputerUseRuntime {
            capabilities: ComputerUseRuntimeCapabilities {
                teach_mode: true,
                installed_apps: vec!["Code".to_string(), "Chrome".to_string()],
                desktop_provider: true,
                os_permissions: ComputerUseOsPermissions {
                    accessibility: ComputerUseOsPermissionState::Granted,
                    screen_recording: ComputerUseOsPermissionState::Granted,
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let response = handle_computer_use_mcp_json_line_with_runtime(
            r#"{"jsonrpc":"2.0","id":"tools","method":"tools/list","params":{}}"#,
            &runtime,
        )
        .unwrap()
        .unwrap();
        let result = response.result.unwrap();
        let tools = result["tools"].as_array().unwrap();
        let names = tools
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect::<Vec<_>>();

        assert!(names.contains(&"request_teach_access"));
        assert!(names.contains(&"teach_step"));
        assert!(names.contains(&"teach_batch"));
        let teach_step = tools
            .iter()
            .find(|tool| tool["name"] == "teach_step")
            .unwrap();
        assert_eq!(
            teach_step["inputSchema"]["required"],
            serde_json::json!(["explanation", "next_preview", "actions"])
        );
        let request_access = tools
            .iter()
            .find(|tool| tool["name"] == "request_access")
            .unwrap();
        assert!(
            request_access["description"]
                .as_str()
                .unwrap()
                .contains("Code, Chrome")
        );
    }

    /// 校验 tools/list 描述会反映真实 desktop provider capability，不再误报 not-wired。
    #[test]
    fn computer_use_mcp_lists_desktop_provider_screenshot_description() {
        let runtime = FixtureComputerUseRuntime {
            capabilities: ComputerUseRuntimeCapabilities {
                desktop_provider: true,
                screenshot_filtering: true,
                os_permissions: ComputerUseOsPermissions {
                    accessibility: ComputerUseOsPermissionState::Granted,
                    screen_recording: ComputerUseOsPermissionState::Granted,
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let response = handle_computer_use_mcp_json_line_with_runtime(
            r#"{"jsonrpc":"2.0","id":"tools","method":"tools/list","params":{}}"#,
            &runtime,
        )
        .unwrap()
        .unwrap();
        let result = response.result.unwrap();
        let screenshot = result["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "screenshot")
            .unwrap();
        let description = screenshot["description"].as_str().unwrap();
        assert!(description.contains("selected display"));
        assert!(description.contains("Non-allowlisted applications"));
        assert!(!description.contains("not wired"));
    }

    #[test]
    fn computer_use_mcp_lists_only_access_tools_before_os_permissions_are_granted() {
        let runtime = FixtureComputerUseRuntime {
            capabilities: ComputerUseRuntimeCapabilities {
                teach_mode: true,
                desktop_provider: true,
                os_permissions: ComputerUseOsPermissions {
                    accessibility: ComputerUseOsPermissionState::Denied,
                    screen_recording: ComputerUseOsPermissionState::Unknown,
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let response = handle_computer_use_mcp_json_line_with_runtime(
            r#"{"jsonrpc":"2.0","id":"tools","method":"tools/list","params":{}}"#,
            &runtime,
        )
        .unwrap()
        .unwrap();
        let result = response.result.unwrap();
        let names = result["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["request_access", "request_teach_access"]);
    }

    /// 校验 tools/call 不执行桌面动作，只返回旧版 not-wired 错误。
    #[test]
    fn computer_use_mcp_call_returns_not_wired_error() {
        let response = handle_computer_use_mcp_json_line(
            r#"{"jsonrpc":"2.0","id":"call","method":"tools/call","params":{"name":"screenshot","arguments":{}}}"#,
        )
        .unwrap()
        .unwrap();
        let result = response.result.unwrap();
        assert_eq!(result["isError"], true);
        assert_eq!(result["content"][0]["text"], COMPUTER_USE_NOT_WIRED_MESSAGE);
        assert_eq!(result["_meta"]["poemai/computerUseStatus"], "not-wired");
        assert_eq!(result["_meta"]["poemai/toolName"], "screenshot");
    }

    /// 校验注入 runtime 后 tools/call 会进入真实分发路径。
    #[test]
    fn computer_use_mcp_call_dispatches_to_injected_runtime() {
        let runtime = FixtureComputerUseRuntime::default();
        let response = handle_computer_use_mcp_json_line_with_runtime(
            r#"{"jsonrpc":"2.0","id":"call","method":"tools/call","params":{"name":"key","arguments":{"text":"Enter","repeat":2}}}"#,
            &runtime,
        )
        .unwrap()
        .unwrap();
        let result = response.result.unwrap();

        assert_eq!(result["isError"], false);
        assert_eq!(result["content"][0]["text"], "runtime:key");
        assert_eq!(result["_meta"]["poemai/computerUseStatus"], "executed");
        let calls = runtime.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, "key");
        assert_eq!(calls[0].1["text"], "Enter");
        assert_eq!(calls[0].1["repeat"], 2);
        assert_eq!(calls[1].0, "finish_turn");
    }

    /// 校验带 runtime 的 stdio loop 同样进入注入 runtime。
    #[test]
    fn computer_use_mcp_stdio_loop_with_runtime_dispatches_tool_calls() {
        let runtime = FixtureComputerUseRuntime::default();
        let input = Cursor::new(
            concat!(
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"screenshot","arguments":{"save_to_disk":true}}}"#,
                "\n",
            )
            .as_bytes(),
        );
        let mut output = Vec::new();
        run_computer_use_mcp_stdio_loop_with_runtime(input, &mut output, &runtime).unwrap();
        let line = String::from_utf8(output).unwrap();
        let response = serde_json::from_str::<Value>(line.trim()).unwrap();

        assert_eq!(
            response["result"]["content"][0]["text"],
            "runtime:screenshot"
        );
        let calls = runtime.calls.lock().unwrap();
        assert_eq!(calls[0].0, "screenshot");
        assert_eq!(calls[0].1["save_to_disk"], true);
        assert_eq!(calls[1].0, "finish_turn");
    }

    #[test]
    fn computer_use_mcp_stdio_consumes_cancel_while_tool_call_is_running() {
        let runtime = BlockingComputerUseRuntime::default();
        let input = Cursor::new(
            concat!(
                r#"{"jsonrpc":"2.0","id":"call-1","method":"tools/call","params":{"name":"screenshot","arguments":{}}}"#,
                "\n",
                r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"call-1"}}"#,
                "\n",
            )
            .as_bytes(),
        );
        let mut output = Vec::new();
        let started = std::time::Instant::now();

        run_computer_use_mcp_stdio_loop_with_runtime(input, &mut output, &runtime).unwrap();

        assert!(started.elapsed() < std::time::Duration::from_millis(400));
        let response: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(response["id"], "call-1");
        assert_eq!(
            response["result"]["content"][0]["text"],
            "cancelled:screenshot"
        );
    }

    #[test]
    fn computer_use_mcp_stdio_writes_response_before_input_eof() {
        let (input_tx, input_rx) = mpsc::channel();
        let writer = SharedWriter::default();
        let output = writer.0.clone();
        let server = std::thread::spawn(move || {
            let runtime = FixtureComputerUseRuntime::default();
            let reader = std::io::BufReader::new(ChannelReader {
                receiver: input_rx,
                current: Cursor::new(Vec::new()),
            });
            run_computer_use_mcp_stdio_loop_with_runtime(reader, writer, &runtime)
        });
        input_tx
            .send(
                concat!(
                    r#"{"jsonrpc":"2.0","id":"call-live","method":"tools/call","params":{"name":"screenshot","arguments":{}}}"#,
                    "\n",
                )
                .as_bytes()
                .to_vec(),
            )
            .unwrap();

        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        while output.lock().unwrap().is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let response = output.lock().unwrap().clone();
        assert!(!response.is_empty(), "response was delayed until input EOF");
        let response: Value = serde_json::from_slice(&response).unwrap();
        assert_eq!(response["id"], "call-live");

        drop(input_tx);
        server.join().unwrap().unwrap();
    }

    #[test]
    fn computer_use_mcp_cancel_notification_cancels_runtime_processes() {
        let runtime = FixtureComputerUseRuntime::default();
        runtime
            .begin_tool_request(&McpJsonRpcId::from("call-1"))
            .unwrap();
        let unknown = handle_computer_use_mcp_json_line_with_runtime(
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"other-call"}}"#,
            &runtime,
        )
        .unwrap();
        assert!(unknown.is_none());
        assert!(runtime.calls.lock().unwrap().is_empty());

        let response = handle_computer_use_mcp_json_line_with_runtime(
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"call-1","reason":"user stop"}}"#,
            &runtime,
        )
        .unwrap();

        assert!(response.is_none());
        let calls = runtime.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "cancel_pending_processes");
    }

    #[test]
    fn computer_use_mcp_rejects_concurrent_tool_call_and_cancels_only_active_id() {
        let runtime = BlockingComputerUseRuntime::default();
        let input = Cursor::new(
            concat!(
                r#"{"jsonrpc":"2.0","id":"call-1","method":"tools/call","params":{"name":"screenshot","arguments":{}}}"#,
                "\n",
                r#"{"jsonrpc":"2.0","id":"call-2","method":"tools/call","params":{"name":"left_click","arguments":{"coordinate":[1,2]}}}"#,
                "\n",
                r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"unknown"}}"#,
                "\n",
                r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"call-1"}}"#,
                "\n",
            )
            .as_bytes(),
        );
        let mut output = Vec::new();

        run_computer_use_mcp_stdio_loop_with_runtime(input, &mut output, &runtime).unwrap();

        let responses = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        let active = responses
            .iter()
            .find(|response| response["id"] == "call-1")
            .unwrap();
        let busy = responses
            .iter()
            .find(|response| response["id"] == "call-2")
            .unwrap();
        assert_eq!(
            active["result"]["content"][0]["text"],
            "cancelled:screenshot"
        );
        assert_eq!(busy["result"]["isError"], true);
        assert_eq!(
            busy["result"]["_meta"]["poemai/computerUseStatus"],
            "computer_use_busy"
        );
        assert_eq!(runtime.successful_cancels.load(Ordering::Acquire), 1);
    }

    #[test]
    fn computer_use_request_guard_releases_active_id_after_panic() {
        let runtime = PanicComputerUseRuntime::default();
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = handle_computer_use_mcp_json_line_with_runtime(
                r#"{"jsonrpc":"2.0","id":"panic-call","method":"tools/call","params":{"name":"screenshot","arguments":{}}}"#,
                &runtime,
            );
        }));

        assert!(panic.is_err());
        runtime
            .begin_tool_request(&McpJsonRpcId::from("next-call"))
            .unwrap();
    }

    #[test]
    fn computer_use_stdio_converts_worker_panic_to_tool_error() {
        let runtime = PanicComputerUseRuntime::default();
        let input = Cursor::new(
            concat!(
                r#"{"jsonrpc":"2.0","id":"panic-call","method":"tools/call","params":{"name":"screenshot","arguments":{}}}"#,
                "\n",
                r#"{"jsonrpc":"2.0","id":"initialize-after-panic","method":"initialize","params":{}}"#,
                "\n",
            )
            .as_bytes(),
        );
        let mut output = Vec::new();

        run_computer_use_mcp_stdio_loop_with_runtime(input, &mut output, &runtime).unwrap();

        let responses = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        let panic_response = responses
            .iter()
            .find(|response| response["id"] == "panic-call")
            .unwrap();
        assert_eq!(panic_response["result"]["isError"], true);
        assert_eq!(
            panic_response["result"]["_meta"]["poemai/computerUseStatus"],
            "computer_use_worker_panic"
        );
        assert!(
            responses
                .iter()
                .any(|response| response["id"] == "initialize-after-panic")
        );
        runtime
            .begin_tool_request(&McpJsonRpcId::from("next-call"))
            .unwrap();
    }

    /// 校验 stdio loop 可以处理多行 JSON-RPC 并忽略 notification。
    #[test]
    fn computer_use_mcp_stdio_loop_writes_line_delimited_responses() {
        let input = Cursor::new(
            concat!(
                r#"{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}"#,
                "\n",
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
                "\n",
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"left_click","arguments":{"coordinate":[1,2]}}}"#,
                "\n",
            )
            .as_bytes(),
        );
        let mut output = Vec::new();
        run_computer_use_mcp_stdio_loop(input, &mut output).unwrap();
        let lines = String::from_utf8(output).unwrap();
        let responses = lines
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(responses.len(), 2);
        assert_eq!(responses[0]["id"], 1);
        assert_eq!(responses[1]["id"], 2);
        assert_eq!(responses[1]["result"]["isError"], true);
    }

    /// 校验 parser 把 batch JSON 解析为结构化动作，并拒绝非 batchable 工具。
    #[test]
    fn computer_use_parser_accepts_batch_actions_and_rejects_access_inside_batch() {
        let parsed = parse_computer_use_tool_request(
            "computer_batch",
            &serde_json::json!({
                "actions": [
                    {"action":"left_click","coordinate":[10,20]},
                    {"action":"type","text":"hello"},
                    {"action":"wait","duration":0.5}
                ]
            }),
            &ComputerUseRuntimeCapabilities::default(),
        )
        .unwrap();
        let super::ComputerUseToolRequest::Action(ComputerUseAction::Batch { actions }) = parsed
        else {
            panic!("expected batch action")
        };
        assert_eq!(actions.len(), 3);
        assert!(matches!(
            actions[0],
            ComputerUseAction::Click {
                button: ComputerUseMouseButton::Left,
                count: 1,
                ..
            }
        ));

        let error = parse_computer_use_tool_request(
            "computer_batch",
            &serde_json::json!({
                "actions": [{"action":"request_access","apps":["Code"],"reason":"x"}]
            }),
            &ComputerUseRuntimeCapabilities::default(),
        )
        .unwrap_err();
        assert!(error.contains("request_access is not allowed"));
    }

    /// 校验 teach 工具 capability gating 和 TS 必填字段。
    #[test]
    fn computer_use_parser_gates_teach_mode_and_requires_next_preview_actions() {
        let disabled = parse_computer_use_tool_request(
            "teach_step",
            &serde_json::json!({"explanation":"A","next_preview":"B","actions":[]}),
            &ComputerUseRuntimeCapabilities::default(),
        )
        .unwrap_err();
        assert!(disabled.contains("teach mode is disabled"));

        let missing = parse_computer_use_tool_request(
            "teach_step",
            &serde_json::json!({"explanation":"A"}),
            &ComputerUseRuntimeCapabilities {
                teach_mode: true,
                installed_apps: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(missing.contains("next_preview"));

        let parsed = parse_computer_use_tool_request(
            "teach_step",
            &serde_json::json!({
                "explanation":"Click the create button.",
                "next_preview":"Next: I will click Create.",
                "anchor":[1,2],
                "actions":[{"action":"left_click","coordinate":[3,4]}]
            }),
            &ComputerUseRuntimeCapabilities {
                teach_mode: true,
                installed_apps: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(matches!(
            parsed,
            super::ComputerUseToolRequest::Action(ComputerUseAction::TeachStep(_))
        ));
    }

    /// 校验 session runtime 保持 fail-closed：未授权前不向 provider 发送桌面动作。
    #[test]
    fn computer_use_session_runtime_requires_allowlist_before_actions() {
        let runtime = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider::default(),
            ComputerUseRuntimeCapabilities::default(),
        );
        let output = runtime.call_tool("screenshot", &serde_json::json!({}));
        assert!(output.is_error);
        assert_eq!(output.meta["poemai/computerUseStatus"], "allowlist_empty");
        assert!(runtime.provider.actions.lock().unwrap().is_empty());
    }

    #[test]
    fn empty_allowlist_message_names_the_app_and_explains_the_session_lifetime() {
        let runtime = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider::default(),
            ComputerUseRuntimeCapabilities::default(),
        );
        let output = runtime.call_tool("open_application", &serde_json::json!({"app": "calc.exe"}));
        assert!(output.is_error);
        assert_eq!(output.meta["poemai/computerUseStatus"], "allowlist_empty");
        let text = output.content[0]["text"].as_str().unwrap();
        assert!(text.contains("request_access"), "{text}");
        assert!(text.contains("calc.exe"), "{text}");
        assert!(text.contains("restart"), "{text}");
        assert!(runtime.provider.actions.lock().unwrap().is_empty());
    }

    #[test]
    fn empty_allowlist_message_without_an_app_still_gives_guidance() {
        let runtime = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider::default(),
            ComputerUseRuntimeCapabilities::default(),
        );
        let output = runtime.call_tool("screenshot", &serde_json::json!({}));
        let text = output.content[0]["text"].as_str().unwrap();
        assert!(text.contains("request_access"), "{text}");
        assert!(text.contains("restart"), "{text}");
    }

    /// 校验 request_access 会更新 per-session allowlist 和 grant flags，后续动作才分发。
    #[test]
    fn computer_use_session_runtime_tracks_access_and_dispatches_after_grant() {
        let runtime = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider::default(),
            ComputerUseRuntimeCapabilities::default(),
        );
        let access = runtime.call_tool(
            "request_access",
            &serde_json::json!({
                "apps":["Code"],
                "reason":"edit files",
                "clipboardRead":true,
                "systemKeyCombos":true
            }),
        );
        assert!(!access.is_error);
        let state = runtime.session_state();
        assert_eq!(state.allowed_apps[0].display_name, "Code");
        assert!(state.flags.clipboard_read);
        assert!(!state.flags.clipboard_write);
        assert!(state.flags.system_key_combos);

        let click = runtime.call_tool("left_click", &serde_json::json!({"coordinate":[10,20]}));
        assert!(!click.is_error);
        let actions = runtime.provider.actions.lock().unwrap();
        assert_eq!(actions.len(), 1);
        assert!(matches!(
            actions[0],
            ComputerUseAction::Click {
                button: ComputerUseMouseButton::Left,
                count: 1,
                ..
            }
        ));
    }

    /// Every change to the session allowlist must push the full grant list to the provider.
    #[test]
    fn allowlist_changes_push_full_grant_list_to_provider() {
        let _lock = computer_use_audit_test_lock();
        let runtime = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider::default(),
            ComputerUseRuntimeCapabilities::default(),
        );
        assert_eq!(
            runtime.provider.granted_target_calls.lock().unwrap().as_slice(),
            &[] as &[Vec<String>],
            "a fresh runtime with no grants pushes nothing until an allowlist change"
        );

        // Plain-text access output takes the fallback merge path (request.apps).
        let output = runtime.call_tool("request_access", &serde_json::json!({"apps": ["Notepad"], "reason": "t"}));
        assert!(!output.is_error);
        assert_eq!(runtime.session_state().allowed_apps.len(), 1);
        {
            let calls = runtime.provider.granted_target_calls.lock().unwrap();
            assert_eq!(calls.last().map(Vec::as_slice), Some(["Notepad".to_string()].as_slice()));
        }
    }

    /// JSON `granted` output takes the structured merge path; the pushed list reflects it.
    #[test]
    fn json_granted_output_pushes_granted_bundle_ids_to_provider() {
        let _lock = computer_use_audit_test_lock();
        let provider = FixtureDesktopProvider {
            access_output_text: Some(
                serde_json::json!({
                    "granted": [{"bundleId": "Notepad", "displayName": "Notepad", "tier": "full"}],
                    "denied": [],
                    "flags": {}
                })
                .to_string(),
            ),
            ..Default::default()
        };
        let runtime = ComputerUseSessionRuntime::new(provider, ComputerUseRuntimeCapabilities::default());
        let output = runtime.call_tool("request_access", &serde_json::json!({"apps": ["Notepad"], "reason": "t"}));
        assert!(!output.is_error);
        let calls = runtime.provider.granted_target_calls.lock().unwrap();
        assert_eq!(calls.last().map(Vec::as_slice), Some(["Notepad".to_string()].as_slice()));
    }

    /// A pre-seeded session pushes its grants to the provider at construction.
    #[test]
    fn seeded_session_grants_reach_provider_at_construction() {
        let seeded = ComputerUseSessionState {
            allowed_apps: vec![ComputerUseAppGrant {
                display_name: "Calc".to_string(),
                bundle_id: "Calculator".to_string(),
                tier: "full".to_string(),
            }],
            ..Default::default()
        };
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider::default(),
            ComputerUseRuntimeCapabilities::default(),
            seeded,
        );
        assert_eq!(
            runtime.provider.granted_target_calls.lock().unwrap().as_slice(),
            &[vec!["Calculator".to_string()]],
            "the seeded grants must reach the provider at construction"
        );
    }

    /// 校验 runtime 在调用 provider 前按旧 buildAccessRequest 语义解析、分区 request_access。
    #[test]
    fn computer_use_session_runtime_enriches_access_request_for_provider() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                installed_apps: vec![
                    ComputerUseInstalledApp {
                        display_name: "Google Chrome".to_string(),
                        bundle_id: "com.google.Chrome".to_string(),
                        path: Some("/Applications/Google Chrome.app".to_string()),
                        icon_data_url: Some("data:image/png;base64,abc".to_string()),
                    },
                    ComputerUseInstalledApp {
                        display_name: "Blocked App".to_string(),
                        bundle_id: "com.example.Blocked".to_string(),
                        path: None,
                        icon_data_url: None,
                    },
                    ComputerUseInstalledApp {
                        display_name: "Slack".to_string(),
                        bundle_id: "com.tinyspeck.slackmacgap".to_string(),
                        path: None,
                        icon_data_url: None,
                    },
                ],
                user_denied_bundle_ids: vec!["com.example.Blocked".to_string()],
                preview_hide_set: vec![detected_app("com.example.Hidden")],
                auto_unhide_enabled: Some(true),
                window_locations: vec![ComputerUseWindowLocation {
                    display_name: "Google Chrome".to_string(),
                    bundle_id: "com.google.Chrome".to_string(),
                    displays: vec![ComputerUseWindowDisplay {
                        id: 1,
                        label: Some("Main".to_string()),
                        is_primary: Some(true),
                    }],
                }],
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                allowed_apps: vec![ComputerUseAppGrant {
                    display_name: "Slack".to_string(),
                    bundle_id: "com.tinyspeck.slackmacgap".to_string(),
                    tier: "full".to_string(),
                }],
                ..Default::default()
            },
        );

        let output = runtime.call_tool(
            "request_access",
            &serde_json::json!({
                "apps": ["Google Chrome", "Slack", "Blocked App", "Spotify"],
                "reason": "test"
            }),
        );
        assert!(!output.is_error);
        let requests = runtime.provider.access_requests.lock().unwrap();
        let request = requests.last().unwrap();
        assert_eq!(request.apps_for_dialog.len(), 1);
        assert_eq!(
            request.apps_for_dialog[0]
                .resolved
                .as_ref()
                .unwrap()
                .bundle_id,
            "com.google.Chrome"
        );
        assert_eq!(request.apps_for_dialog[0].proposed_tier, "full");
        assert_eq!(
            request.skip_dialog_grants[0].bundle_id,
            "com.tinyspeck.slackmacgap"
        );
        assert_eq!(
            request.user_denied[0].bundle_id.as_deref(),
            Some("com.example.Blocked")
        );
        assert!(
            request
                .policy_denied
                .iter()
                .any(|app| app.display_name == "Spotify")
        );
        assert_eq!(request.will_hide[0].bundle_id, "com.example.Hidden");
        assert_eq!(request.auto_unhide_enabled, Some(true));
        assert_eq!(request.window_locations[0].bundle_id, "com.google.Chrome");
    }

    /// 校验 installed-app resolver 确认不存在的 app 会作为 not_installed denied 返回。
    #[test]
    fn computer_use_session_runtime_reports_unresolved_apps_as_not_installed() {
        let runtime = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider {
                installed_apps: vec![ComputerUseInstalledApp {
                    display_name: "Slack".to_string(),
                    bundle_id: "com.tinyspeck.slackmacgap".to_string(),
                    path: None,
                    icon_data_url: None,
                }],
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
        );
        let output = runtime.call_tool(
            "request_access",
            &serde_json::json!({
                "apps": ["MissingApp", "com.example.Missing"],
                "reason": "test"
            }),
        );
        assert!(!output.is_error);
        assert!(runtime.provider.access_requests.lock().unwrap().is_empty());
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(value["notInstalled"].as_array().unwrap().len(), 2);
        assert_eq!(value["notInstalled"][0]["reason"], "not_installed");
        assert_eq!(value["notInstalled"][1]["bundleId"], "com.example.Missing");
    }

    /// 校验 request_teach_access 无可授权 app 时短路，不弹空 approval dialog。
    #[test]
    fn computer_use_session_runtime_short_circuits_empty_teach_access_request() {
        let runtime = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider {
                installed_apps: vec![ComputerUseInstalledApp {
                    display_name: "Slack".to_string(),
                    bundle_id: "com.tinyspeck.slackmacgap".to_string(),
                    path: None,
                    icon_data_url: None,
                }],
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities {
                teach_mode: true,
                ..Default::default()
            },
        );
        let output = runtime.call_tool(
            "request_teach_access",
            &serde_json::json!({
                "apps": ["MissingApp"],
                "reason": "teach"
            }),
        );
        assert!(!output.is_error);
        assert!(runtime.provider.access_requests.lock().unwrap().is_empty());
        assert!(!runtime.session_state().teach_mode_active);
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(value["teachModeActive"], false);
        assert_eq!(value["notInstalled"][0]["requestedName"], "MissingApp");
    }

    /// 校验普通 request_access 已授权且无新 flags 时跳过 permission handler。
    #[test]
    fn computer_use_session_runtime_skips_regular_access_dialog_when_idempotent() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                installed_apps: vec![ComputerUseInstalledApp {
                    display_name: "Slack".to_string(),
                    bundle_id: "com.tinyspeck.slackmacgap".to_string(),
                    path: None,
                    icon_data_url: None,
                }],
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                allowed_apps: vec![ComputerUseAppGrant {
                    display_name: "Slack".to_string(),
                    bundle_id: "com.tinyspeck.slackmacgap".to_string(),
                    tier: "full".to_string(),
                }],
                ..Default::default()
            },
        );
        let output = runtime.call_tool(
            "request_access",
            &serde_json::json!({
                "apps": ["Slack"],
                "reason": "again"
            }),
        );
        assert!(!output.is_error);
        assert!(runtime.provider.access_requests.lock().unwrap().is_empty());
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(value["granted"][0]["bundleId"], "com.tinyspeck.slackmacgap");
    }

    /// 校验普通 request_access 即使 app 已授权，只要请求新 grant flags 仍会调用 permission handler。
    #[test]
    fn computer_use_session_runtime_requests_dialog_for_new_access_flags() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                installed_apps: vec![ComputerUseInstalledApp {
                    display_name: "Slack".to_string(),
                    bundle_id: "com.tinyspeck.slackmacgap".to_string(),
                    path: None,
                    icon_data_url: None,
                }],
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                allowed_apps: vec![ComputerUseAppGrant {
                    display_name: "Slack".to_string(),
                    bundle_id: "com.tinyspeck.slackmacgap".to_string(),
                    tier: "full".to_string(),
                }],
                ..Default::default()
            },
        );
        let output = runtime.call_tool(
            "request_access",
            &serde_json::json!({
                "apps": ["Slack"],
                "reason": "clipboard",
                "clipboardRead": true
            }),
        );
        assert!(!output.is_error);
        assert_eq!(runtime.provider.access_requests.lock().unwrap().len(), 1);
    }

    /// 校验 app resolver 对齐旧 TS：display name 只做全等匹配，不做 substring 误匹配。
    #[test]
    fn computer_use_session_runtime_does_not_substring_match_installed_apps() {
        let runtime = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider {
                installed_apps: vec![ComputerUseInstalledApp {
                    display_name: "Google Chrome".to_string(),
                    bundle_id: "com.google.Chrome".to_string(),
                    path: None,
                    icon_data_url: None,
                }],
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
        );
        let output = runtime.call_tool(
            "request_access",
            &serde_json::json!({
                "apps": ["Chrome"],
                "reason": "test"
            }),
        );
        assert!(!output.is_error);
        assert!(runtime.provider.access_requests.lock().unwrap().is_empty());
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(value["notInstalled"][0]["requestedName"], "Chrome");
    }

    /// 校验 list_granted_applications 由 session runtime 直接返回状态快照。
    #[test]
    fn computer_use_session_runtime_lists_grants_without_provider_action() {
        let runtime = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider::default(),
            ComputerUseRuntimeCapabilities::default(),
        );
        runtime.call_tool(
            "request_access",
            &serde_json::json!({"apps":["Code"],"reason":"inspect","clipboardWrite":true}),
        );
        let output = runtime.call_tool("list_granted_applications", &serde_json::json!({}));
        assert!(!output.is_error);
        let text = output.content[0]["text"].as_str().unwrap();
        let value = serde_json::from_str::<Value>(text).unwrap();
        assert_eq!(value["allowedApps"][0]["display_name"], "Code");
        assert_eq!(value["grantFlags"]["clipboard_write"], true);
        assert_eq!(value["desktopProvider"], false);
        assert_eq!(value["screenshotFiltering"], "none");
        assert!(runtime.provider.actions.lock().unwrap().is_empty());
    }

    /// 校验 wait 真实等待且不需要 allowlist/provider 输入 gate。
    #[test]
    fn computer_use_session_runtime_wait_sleeps_without_allowlist() {
        let runtime = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider::default(),
            ComputerUseRuntimeCapabilities::default(),
        );
        let started = std::time::Instant::now();
        let output = runtime.call_tool("wait", &serde_json::json!({"duration":0.02}));
        assert!(!output.is_error);
        assert!(started.elapsed() >= std::time::Duration::from_millis(15));
        assert_eq!(output.content[0]["text"], "Waited 0.02s.");
        assert!(runtime.provider.actions.lock().unwrap().is_empty());
    }

    /// 校验 computer_batch 内部 wait 也真实等待，并且不落到 provider 占位动作。
    #[test]
    fn computer_use_session_runtime_batch_wait_sleeps_without_provider_action() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Code")),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );
        let started = std::time::Instant::now();
        let output = runtime.call_tool(
            "computer_batch",
            &serde_json::json!({"actions":[{"action":"wait","duration":0.02}]}),
        );
        assert!(!output.is_error);
        assert!(started.elapsed() >= std::time::Duration::from_millis(15));
        let text = output.content[0]["text"].as_str().unwrap();
        assert!(text.contains("Waited 0.02s."));
        assert!(runtime.provider.actions.lock().unwrap().is_empty());
    }

    /// 校验剪贴板工具需要 request_access 中独立 grant flag。
    #[test]
    fn computer_use_session_runtime_enforces_clipboard_grant_flags() {
        let runtime = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider::default(),
            ComputerUseRuntimeCapabilities::default(),
        );
        runtime.call_tool(
            "request_access",
            &serde_json::json!({"apps":["Code"],"reason":"inspect"}),
        );

        let read = runtime.call_tool("read_clipboard", &serde_json::json!({}));
        assert!(read.is_error);
        assert_eq!(read.meta["poemai/computerUseStatus"], "grant_flag_required");

        let write = runtime.call_tool("write_clipboard", &serde_json::json!({"text":"x"}));
        assert!(write.is_error);
        assert_eq!(
            write.meta["poemai/computerUseStatus"],
            "grant_flag_required"
        );
        assert!(runtime.provider.actions.lock().unwrap().is_empty());

        runtime.call_tool(
            "request_access",
            &serde_json::json!({
                "apps":["Code"],
                "reason":"clipboard",
                "clipboardRead":true,
                "clipboardWrite":true
            }),
        );
        let ok = runtime.call_tool("write_clipboard", &serde_json::json!({"text":"x"}));
        assert!(!ok.is_error);
        assert_eq!(runtime.provider.actions.lock().unwrap().len(), 1);
    }

    /// 校验 read_clipboard 也执行 click-tier clipboard guard，读取到应用可见的空剪贴板。
    #[test]
    fn computer_use_session_runtime_read_clipboard_syncs_click_tier_guard() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Terminal")),
                clipboard: Mutex::new("queued paste".to_string()),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                flags: super::ComputerUseGrantFlags {
                    clipboard_read: true,
                    ..Default::default()
                },
                ..state_with_grant("Terminal", ComputerUseAppTier::Click)
            },
        );
        let output = runtime.call_tool("read_clipboard", &serde_json::json!({}));
        assert!(!output.is_error);
        assert_eq!(output.content[0]["text"], "");
        assert_eq!(
            runtime.session_state().clipboard_stash.as_deref(),
            Some("queued paste")
        );
    }

    /// 校验 write_clipboard 不能在 click-tier 前台时作为 UI Paste 绕过通道。
    #[test]
    fn computer_use_session_runtime_blocks_write_clipboard_for_click_tier_frontmost() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Terminal")),
                clipboard: Mutex::new("user text".to_string()),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                flags: super::ComputerUseGrantFlags {
                    clipboard_write: true,
                    ..Default::default()
                },
                ..state_with_grant("Terminal", ComputerUseAppTier::Click)
            },
        );
        let output = runtime.call_tool("write_clipboard", &serde_json::json!({"text":"payload"}));
        assert!(output.is_error);
        assert_eq!(output.meta["poemai/computerUseStatus"], "tier_insufficient");
        assert_eq!(
            runtime.provider.clipboard.lock().unwrap().as_str(),
            "user text"
        );
        assert!(runtime.provider.actions.lock().unwrap().is_empty());
    }

    /// 校验系统级快捷键 blocklist 与旧 TS alias 语义一致。
    #[test]
    fn computer_use_system_key_combo_detects_aliases_and_suffix_bypass() {
        assert!(is_system_key_combo(
            "command+q",
            ComputerUsePlatform::Darwin
        ));
        assert!(is_system_key_combo(
            "cmd+option+escape",
            ComputerUsePlatform::Darwin
        ));
        assert!(is_system_key_combo("cmd+q+a", ComputerUsePlatform::Darwin));
        assert!(is_system_key_combo("win+l", ComputerUsePlatform::Win32));
        assert!(is_system_key_combo(
            "ctrl+alt+delete",
            ComputerUsePlatform::Win32
        ));
        assert!(!is_system_key_combo(
            "cmd+shift",
            ComputerUsePlatform::Darwin
        ));
        assert!(!is_system_key_combo("ctrl+c", ComputerUsePlatform::Win32));
    }

    /// 校验 key/hold_key 在未申请 systemKeyCombos 时被 session runtime 阻断。
    #[test]
    fn computer_use_session_runtime_enforces_system_key_grant() {
        let runtime = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider {
                platform: ComputerUsePlatform::Darwin,
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
        );
        runtime.call_tool(
            "request_access",
            &serde_json::json!({"apps":["Code"],"reason":"shortcuts"}),
        );

        let blocked = runtime.call_tool("key", &serde_json::json!({"text":"cmd+q"}));
        assert!(blocked.is_error);
        assert_eq!(
            blocked.meta["poemai/computerUseStatus"],
            "grant_flag_required"
        );
        assert!(runtime.provider.actions.lock().unwrap().is_empty());

        runtime.call_tool(
            "request_access",
            &serde_json::json!({
                "apps":["Code"],
                "reason":"shortcuts",
                "systemKeyCombos":true
            }),
        );
        let allowed = runtime.call_tool(
            "hold_key",
            &serde_json::json!({"text":"cmd+q","duration":0.1}),
        );
        assert!(!allowed.is_error);
        assert_eq!(runtime.provider.actions.lock().unwrap().len(), 1);
    }

    /// 校验带 modifier 的 click 如果会触发系统快捷键，也需要 systemKeyCombos grant。
    #[test]
    fn computer_use_session_runtime_enforces_system_key_grant_for_click_modifiers() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                platform: ComputerUsePlatform::Darwin,
                frontmost: Some(detected_app("Code")),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );
        let blocked = runtime.call_tool(
            "left_click",
            &serde_json::json!({"coordinate":[1,2],"text":"cmd+q"}),
        );
        assert!(blocked.is_error);
        assert_eq!(
            blocked.meta["poemai/computerUseStatus"],
            "grant_flag_required"
        );
        assert!(runtime.provider.actions.lock().unwrap().is_empty());
    }

    /// 校验多行 type 在具备 clipboardWrite grant 时走 clipboard paste transport。
    #[test]
    fn computer_use_session_runtime_type_uses_clipboard_transport_for_multiline() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Code")),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                flags: super::ComputerUseGrantFlags {
                    clipboard_write: true,
                    ..Default::default()
                },
                ..state_with_grant("Code", ComputerUseAppTier::Full)
            },
        );
        let output = runtime.call_tool("type", &serde_json::json!({"text":"one\ntwo"}));
        assert!(!output.is_error);
        let calls = runtime.provider.type_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "one\ntwo");
        assert!(calls[0].1.via_clipboard);
        assert!(runtime.provider.actions.lock().unwrap().is_empty());
    }

    /// 校验普通单字符 type 仍走直接文本输入 transport。
    #[test]
    fn computer_use_session_runtime_type_single_char_uses_direct_transport() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Code")),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                flags: super::ComputerUseGrantFlags {
                    clipboard_write: true,
                    ..Default::default()
                },
                ..state_with_grant("Code", ComputerUseAppTier::Full)
            },
        );
        let output = runtime.call_tool("type", &serde_json::json!({"text":"x"}));
        assert!(!output.is_error);
        let calls = runtime.provider.type_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "x");
        assert!(!calls[0].1.via_clipboard);
    }

    /// 校验 Rust adapter 对齐旧 TS：直接输入时将换行/Tab 分派成 key。
    #[test]
    fn computer_use_type_transport_segments_control_characters() {
        assert_eq!(
            super::type_text_transport_segments("a\r\nb\n\tc"),
            vec![
                super::ComputerUseTypeTransportSegment::Text("a".to_string()),
                super::ComputerUseTypeTransportSegment::Key("return"),
                super::ComputerUseTypeTransportSegment::Text("b".to_string()),
                super::ComputerUseTypeTransportSegment::Key("return"),
                super::ComputerUseTypeTransportSegment::Key("tab"),
                super::ComputerUseTypeTransportSegment::Text("c".to_string()),
            ]
        );
    }

    /// 校验 batch 内部动作逐步执行 grant gate：先记录已完成动作，再在失败项停止。
    #[test]
    fn computer_use_session_runtime_enforces_grants_inside_batch() {
        let runtime = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider {
                platform: ComputerUsePlatform::Darwin,
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
        );
        runtime.call_tool(
            "request_access",
            &serde_json::json!({"apps":["Code"],"reason":"batch"}),
        );

        let blocked = runtime.call_tool(
            "computer_batch",
            &serde_json::json!({
                "actions":[
                    {"action":"left_click","coordinate":[1,2]},
                    {"action":"key","text":"cmd+q"}
                ]
            }),
        );
        assert!(!blocked.is_error);
        let value: Value =
            serde_json::from_str(blocked.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(value["completed"].as_array().unwrap().len(), 1);
        assert_eq!(value["failed"]["index"], 1);
        assert!(
            value["failed"]["output"]
                .as_str()
                .unwrap()
                .contains("system-level shortcut")
        );
        assert_eq!(value["remaining"], 0);
        assert_eq!(runtime.provider.actions.lock().unwrap().len(), 1);
        assert_eq!(*runtime.provider.prepare_calls.lock().unwrap(), 1);
    }

    /// 校验 computer_batch 只 prepare 一次，内部跳过 pixel staleness，且中途 screenshot 不更新 lastScreenshot。
    #[test]
    fn computer_use_session_runtime_batch_skips_per_action_prepare_pixel_and_screenshot_state() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                prepare_result: Ok(vec!["com.example.Hidden".to_string()]),
                pixel_staleness_result: Some(ComputerUsePixelStalenessResult {
                    valid: false,
                    skipped: false,
                    warning: Some("changed".to_string()),
                }),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                last_screenshot: Some(ComputerUseScreenshotSnapshot {
                    width: 200.0,
                    height: 100.0,
                    display_width: 1000.0,
                    display_height: 500.0,
                    origin_x: 0.0,
                    origin_y: 0.0,
                    display_id: Some(99),
                }),
                ..state_with_grant("Code", ComputerUseAppTier::Full)
            },
        );
        let output = runtime.call_tool(
            "computer_batch",
            &serde_json::json!({
                "actions":[
                    {"action":"left_click","coordinate":[1,2]},
                    {"action":"screenshot"}
                ]
            }),
        );
        assert!(!output.is_error);
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(value["completed"].as_array().unwrap().len(), 2);
        assert_eq!(*runtime.provider.prepare_calls.lock().unwrap(), 1);
        assert_eq!(runtime.provider.actions.lock().unwrap().len(), 2);
        assert_eq!(
            runtime.session_state().last_screenshot.unwrap().display_id,
            Some(99)
        );
        assert_eq!(
            runtime.session_state().hidden_apps,
            vec!["com.example.Hidden".to_string()]
        );
    }

    /// 校验 frontmost tier gate：read-tier 阻断点击，click-tier 允许普通左键但阻断键盘。
    #[test]
    fn computer_use_session_runtime_enforces_frontmost_tier_gate() {
        let read_runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Browser")),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Browser", ComputerUseAppTier::Read),
        );
        let read_block =
            read_runtime.call_tool("left_click", &serde_json::json!({"coordinate":[10,20]}));
        assert!(read_block.is_error);
        assert_eq!(
            read_block.meta["poemai/computerUseStatus"],
            "tier_insufficient"
        );
        assert!(read_runtime.provider.actions.lock().unwrap().is_empty());

        let click_runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Terminal")),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Terminal", ComputerUseAppTier::Click),
        );
        let plain_click =
            click_runtime.call_tool("left_click", &serde_json::json!({"coordinate":[10,20]}));
        assert!(!plain_click.is_error);
        let key_block = click_runtime.call_tool("type", &serde_json::json!({"text":"rm -rf /"}));
        assert!(key_block.is_error);
        assert_eq!(
            key_block.meta["poemai/computerUseStatus"],
            "tier_insufficient"
        );
        assert_eq!(click_runtime.provider.actions.lock().unwrap().len(), 1);
    }

    /// 校验 right/middle/modifier click 需要 full tier。
    #[test]
    fn computer_use_session_runtime_requires_full_tier_for_mouse_full_actions() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Terminal")),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Terminal", ComputerUseAppTier::Click),
        );
        let right_click =
            runtime.call_tool("right_click", &serde_json::json!({"coordinate":[10,20]}));
        assert!(right_click.is_error);
        assert_eq!(
            right_click.meta["poemai/computerUseStatus"],
            "tier_insufficient"
        );
        let modified_left = runtime.call_tool(
            "left_click",
            &serde_json::json!({"coordinate":[10,20],"text":"shift"}),
        );
        assert!(modified_left.is_error);
        assert!(runtime.provider.actions.lock().unwrap().is_empty());
    }

    /// 校验 hit-test gate：点击落点如果属于未授权或低 tier app，会在 provider 执行前阻断。
    #[test]
    fn computer_use_session_runtime_enforces_hit_test_gate() {
        let blocked_runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Code")),
                app_under_point: Some(detected_app("Browser")),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );
        let blocked =
            blocked_runtime.call_tool("left_click", &serde_json::json!({"coordinate":[10,20]}));
        assert!(blocked.is_error);
        assert_eq!(blocked.meta["poemai/computerUseStatus"], "app_not_granted");
        assert!(blocked_runtime.provider.actions.lock().unwrap().is_empty());

        let tier_runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Code")),
                app_under_point: Some(detected_app("Browser")),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                allowed_apps: vec![
                    ComputerUseAppGrant {
                        display_name: "Code".to_string(),
                        bundle_id: "Code".to_string(),
                        tier: "full".to_string(),
                    },
                    ComputerUseAppGrant {
                        display_name: "Browser".to_string(),
                        bundle_id: "Browser".to_string(),
                        tier: "read".to_string(),
                    },
                ],
                ..Default::default()
            },
        );
        let tier_block =
            tier_runtime.call_tool("left_click", &serde_json::json!({"coordinate":[10,20]}));
        assert!(tier_block.is_error);
        assert_eq!(
            tier_block.meta["poemai/computerUseStatus"],
            "tier_insufficient"
        );
        assert!(tier_runtime.provider.actions.lock().unwrap().is_empty());
    }

    /// 校验 OS/TCC gate 在非 permission/list 工具前 fail-closed。
    #[test]
    fn computer_use_session_runtime_enforces_os_permission_gate() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                os_permissions: ComputerUseOsPermissions {
                    accessibility: ComputerUseOsPermissionState::Denied,
                    screen_recording: ComputerUseOsPermissionState::Granted,
                },
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );
        let output = runtime.call_tool("screenshot", &serde_json::json!({}));
        assert!(output.is_error);
        assert_eq!(output.meta["poemai/computerUseStatus"], "tcc_not_granted");
        assert!(runtime.provider.actions.lock().unwrap().is_empty());

        let grants = runtime.call_tool("list_granted_applications", &serde_json::json!({}));
        assert!(!grants.is_error);
    }

    #[test]
    fn windows_does_not_block_tools_when_the_permission_status_is_unknown() {
        // Windows has no Accessibility / Screen Recording grant; `unknown` is only a missing answer.
        let unknown = ComputerUseOsPermissions::default();
        assert!(permissions_satisfy_gate(&unknown, ComputerUsePlatform::Win32));
        assert!(effective_os_permissions(unknown, ComputerUsePlatform::Win32).all_granted());
    }

    #[test]
    fn windows_still_blocks_when_the_permission_is_explicitly_denied() {
        let denied = ComputerUseOsPermissions {
            accessibility: ComputerUseOsPermissionState::Denied,
            screen_recording: ComputerUseOsPermissionState::Unknown,
        };
        assert!(!permissions_satisfy_gate(&denied, ComputerUsePlatform::Win32));
    }

    #[test]
    fn macos_and_unknown_platforms_stay_fail_closed_on_unknown_permissions() {
        let unknown = ComputerUseOsPermissions::default();
        assert!(!permissions_satisfy_gate(&unknown, ComputerUsePlatform::Darwin));
        assert!(!permissions_satisfy_gate(&unknown, ComputerUsePlatform::Other));
    }

    #[test]
    fn windows_runtime_runs_a_tool_when_permissions_are_unreported() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                platform: ComputerUsePlatform::Win32,
                os_permissions: ComputerUseOsPermissions::default(),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );
        let output = runtime.call_tool("screenshot", &serde_json::json!({}));
        assert_ne!(
            output.meta.get("poemai/computerUseStatus").and_then(|value| value.as_str()),
            Some("tcc_not_granted"),
            "{output:?}"
        );
    }

    #[test]
    fn computer_use_provider_without_os_permission_implementation_is_denied() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            UnreportedOsPermissionsProvider,
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );
        let output = runtime.call_tool("screenshot", &serde_json::json!({}));
        assert!(output.is_error);
        assert_eq!(output.meta["poemai/computerUseStatus"], "tcc_not_granted");
        assert!(
            output.content[0]["text"]
                .as_str()
                .unwrap()
                .contains("accessibility=unknown, screenRecording=unknown")
        );
    }

    #[test]
    fn computer_use_os_permission_states_are_explicit_and_fail_closed() {
        assert_eq!(
            ComputerUseOsPermissionState::from_reported_bool(None),
            ComputerUseOsPermissionState::Unknown
        );
        assert_eq!(
            ComputerUseOsPermissionState::from_reported_bool(Some(false)),
            ComputerUseOsPermissionState::Denied
        );
        assert_eq!(
            ComputerUseOsPermissionState::from_reported_bool(Some(true)),
            ComputerUseOsPermissionState::Granted
        );
        assert!(!ComputerUseOsPermissions::default().all_granted());
        assert!(
            !ComputerUseOsPermissions {
                accessibility: ComputerUseOsPermissionState::Unknown,
                screen_recording: ComputerUseOsPermissionState::Granted,
            }
            .all_granted()
        );
        assert!(
            ComputerUseOsPermissions {
                accessibility: ComputerUseOsPermissionState::Granted,
                screen_recording: ComputerUseOsPermissionState::Granted,
            }
            .all_granted()
        );
    }

    #[test]
    fn computer_use_calls_record_success_and_denial_without_sensitive_arguments() {
        let _lock = computer_use_audit_test_lock();
        crate::host_shim::clear_outbound_audit();
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                os_permissions: ComputerUseOsPermissions {
                    accessibility: ComputerUseOsPermissionState::Denied,
                    screen_recording: ComputerUseOsPermissionState::Denied,
                },
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );

        let success = runtime.call_tool("list_granted_applications", &serde_json::json!({}));
        assert!(!success.is_error);
        let denied = runtime.call_tool("type", &serde_json::json!({"text":"secret-value"}));
        assert!(denied.is_error);

        let events = crate::host_shim::outbound_audit_snapshot()
            .into_iter()
            .filter(|event| event.channel == OutboundAuditChannel::Computer)
            .collect::<Vec<_>>();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].target, "list_granted_applications");
        assert_eq!(events[0].outcome, "success");
        assert_eq!(events[1].target, "type");
        assert_eq!(events[1].outcome, "denied_or_error");
        assert!(events.iter().all(|event| {
            let detail = event.detail.as_deref().unwrap_or_default();
            detail.contains("accessibility=denied") && detail.contains("screen_recording=denied")
        }));
        assert!(events.iter().all(|event| {
            !event
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("secret-value")
        }));
    }

    /// 校验全局 CU lock：被其它 session 持有时阻断，空闲时非 defer 工具会 acquire。
    #[test]
    fn computer_use_session_runtime_enforces_and_acquires_cu_lock() {
        let blocked = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                lock_state: Some(ComputerUseLockState {
                    holder: Some("session-2".to_string()),
                    is_self: false,
                }),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );
        let output = blocked.call_tool("screenshot", &serde_json::json!({}));
        assert!(output.is_error);
        assert_eq!(output.meta["poemai/computerUseStatus"], "cu_lock_held");
        assert!(blocked.provider.actions.lock().unwrap().is_empty());

        let acquired = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                lock_state: Some(ComputerUseLockState {
                    holder: None,
                    is_self: false,
                }),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );
        let output = acquired.call_tool("screenshot", &serde_json::json!({}));
        assert!(!output.is_error);
        assert!(acquired.session_state().cu_lock_acquired);
    }

    /// 校验 request_access 只检查 lock 不 acquire；request_teach_access 会 acquire。
    #[test]
    fn computer_use_session_runtime_gates_access_tools_with_cu_lock() {
        let blocked = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider {
                lock_state: Some(ComputerUseLockState {
                    holder: Some("session-2".to_string()),
                    is_self: false,
                }),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
        );
        let output = blocked.call_tool(
            "request_access",
            &serde_json::json!({"apps":["Code"],"reason":"inspect"}),
        );
        assert!(output.is_error);
        assert_eq!(output.meta["poemai/computerUseStatus"], "cu_lock_held");
        assert!(blocked.provider.access_requests.lock().unwrap().is_empty());

        let access = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider {
                lock_state: Some(ComputerUseLockState {
                    holder: None,
                    is_self: false,
                }),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
        );
        let output = access.call_tool(
            "request_access",
            &serde_json::json!({"apps":["Code"],"reason":"inspect"}),
        );
        assert!(!output.is_error);
        assert!(!access.session_state().cu_lock_acquired);

        let teach = ComputerUseSessionRuntime::new(
            FixtureDesktopProvider {
                lock_state: Some(ComputerUseLockState {
                    holder: None,
                    is_self: false,
                }),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities {
                teach_mode: true,
                ..Default::default()
            },
        );
        let output = teach.call_tool(
            "request_teach_access",
            &serde_json::json!({"apps":["Code"],"reason":"teach"}),
        );
        assert!(!output.is_error);
        assert!(teach.session_state().cu_lock_acquired);
    }

    /// 校验 switch_display 对齐旧 TS：支持 label 解析、auto 解除 pin、单显示器时报错。
    #[test]
    fn computer_use_session_runtime_switch_display_resolves_labels() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                displays: vec![
                    ComputerUseDisplayGeometry {
                        display_id: Some(1),
                        name: Some("Studio Display".to_string()),
                        width: 1000.0,
                        height: 800.0,
                        ..Default::default()
                    },
                    ComputerUseDisplayGeometry {
                        display_id: Some(2),
                        name: Some("Sidecar".to_string()),
                        width: 900.0,
                        height: 700.0,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );

        let output = runtime.call_tool("switch_display", &serde_json::json!({"display":"Sidecar"}));
        assert!(!output.is_error);
        assert_eq!(runtime.session_state().selected_display_id, Some(2));
        assert!(runtime.session_state().display_pinned_by_model);

        let output = runtime.call_tool("switch_display", &serde_json::json!({"display":"auto"}));
        assert!(!output.is_error);
        assert_eq!(runtime.session_state().selected_display_id, None);
        assert!(!runtime.session_state().display_pinned_by_model);

        let single = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                displays: vec![ComputerUseDisplayGeometry {
                    display_id: Some(1),
                    name: Some("Only".to_string()),
                    width: 1000.0,
                    height: 800.0,
                    ..Default::default()
                }],
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );
        let output = single.call_tool("switch_display", &serde_json::json!({"display":"Only"}));
        assert!(output.is_error);
        assert_eq!(output.meta["poemai/computerUseStatus"], "bad_args");
    }

    /// 校验 prepareForAction 在输入动作前运行，并记录被隐藏 app。
    #[test]
    fn computer_use_session_runtime_runs_prepare_for_input_actions() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                prepare_result: Ok(vec!["com.example.hidden".to_string()]),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );
        let output = runtime.call_tool("left_click", &serde_json::json!({"coordinate":[1,2]}));
        assert!(!output.is_error);
        assert_eq!(
            runtime.session_state().hidden_apps,
            vec!["com.example.hidden".to_string()]
        );

        let failing = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                prepare_result: Err("native bridge down".to_string()),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );
        let output = failing.call_tool("left_click", &serde_json::json!({"coordinate":[1,2]}));
        assert!(output.is_error);
        assert_eq!(output.meta["poemai/computerUseStatus"], "executor_threw");
        assert!(failing.provider.actions.lock().unwrap().is_empty());
    }

    /// 校验 click-tier 输入动作触发 clipboard guard stash + clear。
    #[test]
    fn computer_use_session_runtime_stashes_and_clears_clipboard_for_click_tier() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Terminal")),
                clipboard: Mutex::new("dangerous paste".to_string()),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Terminal", ComputerUseAppTier::Click),
        );
        let output = runtime.call_tool("left_click", &serde_json::json!({"coordinate":[1,2]}));
        assert!(!output.is_error);
        assert_eq!(
            runtime.session_state().clipboard_stash.as_deref(),
            Some("dangerous paste")
        );
        assert_eq!(runtime.provider.clipboard.lock().unwrap().as_str(), "");
    }

    /// 校验 hit-test 命中的非前台 click-tier 目标同样触发 clipboard guard。
    #[test]
    fn computer_use_session_runtime_stashes_clipboard_for_hit_test_click_tier() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Code")),
                app_under_point: Some(detected_app("Terminal")),
                clipboard: Mutex::new("queued paste".to_string()),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                allowed_apps: vec![
                    ComputerUseAppGrant {
                        display_name: "Code".to_string(),
                        bundle_id: "Code".to_string(),
                        tier: "full".to_string(),
                    },
                    ComputerUseAppGrant {
                        display_name: "Terminal".to_string(),
                        bundle_id: "Terminal".to_string(),
                        tier: "click".to_string(),
                    },
                ],
                ..Default::default()
            },
        );
        let output = runtime.call_tool("left_click", &serde_json::json!({"coordinate":[1,2]}));
        assert!(!output.is_error);
        assert_eq!(
            runtime.session_state().clipboard_stash.as_deref(),
            Some("queued paste")
        );
        assert_eq!(runtime.provider.clipboard.lock().unwrap().as_str(), "");
    }

    /// 校验 drag 终点按 mouse_full gate，不能向 click-tier 目标执行拖放。
    #[test]
    fn computer_use_session_runtime_drag_drop_requires_full_tier_target() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Terminal")),
                app_under_point: Some(detected_app("Terminal")),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Terminal", ComputerUseAppTier::Click),
        );
        let output = runtime.call_tool(
            "left_click_drag",
            &serde_json::json!({"start_coordinate":[1,2],"coordinate":[30,40]}),
        );
        assert!(output.is_error);
        assert_eq!(output.meta["poemai/computerUseStatus"], "tier_insufficient");
        assert!(runtime.provider.actions.lock().unwrap().is_empty());
    }

    /// 校验省略 drag start_coordinate 时会读取当前 cursor 并 hit-test 起点。
    #[test]
    fn computer_use_session_runtime_drag_without_start_hit_tests_cursor_start() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Code")),
                app_under_point: Some(detected_app("Browser")),
                cursor_position: super::ComputerUseCoordinate { x: 11.0, y: 22.0 },
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                allowed_apps: vec![
                    ComputerUseAppGrant {
                        display_name: "Code".to_string(),
                        bundle_id: "Code".to_string(),
                        tier: "full".to_string(),
                    },
                    ComputerUseAppGrant {
                        display_name: "Browser".to_string(),
                        bundle_id: "Browser".to_string(),
                        tier: "read".to_string(),
                    },
                ],
                ..Default::default()
            },
        );
        let output = runtime.call_tool(
            "left_click_drag",
            &serde_json::json!({"coordinate":[30,40]}),
        );
        assert!(output.is_error);
        assert_eq!(output.meta["poemai/computerUseStatus"], "tier_insufficient");
        let actions = runtime.provider.actions.lock().unwrap();
        assert_eq!(actions.len(), 1);
        assert!(matches!(actions[0], ComputerUseAction::CursorPosition));
    }

    /// 校验 left_mouse_down/up 维护 held mouse 状态，click-tier 可执行分解式普通点击。
    #[test]
    fn computer_use_session_runtime_tracks_left_mouse_held_state() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Terminal")),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Terminal", ComputerUseAppTier::Click),
        );
        let down = runtime.call_tool("left_mouse_down", &serde_json::json!({}));
        assert!(!down.is_error);
        assert!(runtime.session_state().mouse_button_held);

        let double_down = runtime.call_tool("left_mouse_down", &serde_json::json!({}));
        assert!(double_down.is_error);
        assert_eq!(
            double_down.meta["poemai/computerUseStatus"],
            "state_conflict"
        );

        let up = runtime.call_tool("left_mouse_up", &serde_json::json!({}));
        assert!(!up.is_error);
        assert!(!runtime.session_state().mouse_button_held);
        let actions = runtime.provider.actions.lock().unwrap();
        assert!(matches!(actions[0], ComputerUseAction::CursorPosition));
        assert!(matches!(actions[1], ComputerUseAction::LeftMouseDown));
        assert!(matches!(actions[2], ComputerUseAction::CursorPosition));
        assert!(matches!(actions[3], ComputerUseAction::LeftMouseUp));
    }

    /// 校验 left_mouse_down 会 hit-test 当前 cursor 下窗口，防止 mouse_move + down 绕过 read-tier。
    #[test]
    fn computer_use_session_runtime_left_mouse_down_hit_tests_cursor_target() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Code")),
                app_under_point: Some(detected_app("Browser")),
                cursor_position: super::ComputerUseCoordinate { x: 10.0, y: 20.0 },
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                allowed_apps: vec![
                    ComputerUseAppGrant {
                        display_name: "Code".to_string(),
                        bundle_id: "Code".to_string(),
                        tier: "full".to_string(),
                    },
                    ComputerUseAppGrant {
                        display_name: "Browser".to_string(),
                        bundle_id: "Browser".to_string(),
                        tier: "read".to_string(),
                    },
                ],
                ..Default::default()
            },
        );
        let output = runtime.call_tool("left_mouse_down", &serde_json::json!({}));
        assert!(output.is_error);
        assert_eq!(output.meta["poemai/computerUseStatus"], "tier_insufficient");
        assert!(!runtime.session_state().mouse_button_held);
        let actions = runtime.provider.actions.lock().unwrap();
        assert_eq!(actions.len(), 1);
        assert!(matches!(actions[0], ComputerUseAction::CursorPosition));
    }

    /// 校验未按下鼠标时 mouse_move 是纯定位，不做 window-under-cursor hit-test。
    #[test]
    fn computer_use_session_runtime_mouse_move_without_hold_skips_hit_test() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Browser")),
                app_under_point: Some(detected_app("Ungranted")),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Browser", ComputerUseAppTier::Read),
        );
        let output = runtime.call_tool("mouse_move", &serde_json::json!({"coordinate":[10,20]}));
        assert!(!output.is_error);
        let actions = runtime.provider.actions.lock().unwrap();
        assert!(matches!(actions[0], ComputerUseAction::MouseMove { .. }));
    }

    /// 校验 held 状态下 mouse_move 会升级为拖拽风险：click-tier target 被 mouse_full gate 阻断。
    #[test]
    fn computer_use_session_runtime_held_mouse_move_requires_full_tier_target() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Terminal")),
                app_under_point: Some(detected_app("Terminal")),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Terminal", ComputerUseAppTier::Click),
        );
        let down = runtime.call_tool("left_mouse_down", &serde_json::json!({}));
        assert!(!down.is_error);
        let moved = runtime.call_tool("mouse_move", &serde_json::json!({"coordinate":[10,20]}));
        assert!(moved.is_error);
        assert_eq!(moved.meta["poemai/computerUseStatus"], "tier_insufficient");
        assert!(runtime.session_state().mouse_button_held);
        let actions = runtime.provider.actions.lock().unwrap();
        assert_eq!(actions.len(), 2);
        assert!(matches!(actions[0], ComputerUseAction::CursorPosition));
        assert!(matches!(actions[1], ComputerUseAction::LeftMouseDown));
    }

    /// 校验 held 状态下 scroll 会升级为 mouse_full，防止用滚动触发拖放类输入。
    #[test]
    fn computer_use_session_runtime_held_scroll_requires_full_tier_target() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Terminal")),
                app_under_point: Some(detected_app("Terminal")),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Terminal", ComputerUseAppTier::Click),
        );
        let down = runtime.call_tool("left_mouse_down", &serde_json::json!({}));
        assert!(!down.is_error);
        let scrolled = runtime.call_tool(
            "scroll",
            &serde_json::json!({
                "coordinate":[10,20],
                "scroll_direction":"down",
                "scroll_amount":1
            }),
        );
        assert!(scrolled.is_error);
        assert_eq!(
            scrolled.meta["poemai/computerUseStatus"],
            "tier_insufficient"
        );
        assert!(runtime.session_state().mouse_button_held);
        let actions = runtime.provider.actions.lock().unwrap();
        assert_eq!(actions.len(), 2);
        assert!(matches!(actions[0], ComputerUseAction::CursorPosition));
        assert!(matches!(actions[1], ComputerUseAction::LeftMouseDown));
    }

    /// 校验 moved 后的 left_mouse_up 作为 drop gate：失败时仍先释放 held mouse。
    #[test]
    fn computer_use_session_runtime_left_mouse_up_drop_gate_releases_on_error() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Terminal")),
                app_under_point: Some(detected_app("Terminal")),
                cursor_position: super::ComputerUseCoordinate { x: 10.0, y: 20.0 },
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                mouse_button_held: true,
                mouse_moved_since_down: true,
                ..state_with_grant("Terminal", ComputerUseAppTier::Click)
            },
        );
        let output = runtime.call_tool("left_mouse_up", &serde_json::json!({}));
        assert!(output.is_error);
        assert_eq!(output.meta["poemai/computerUseStatus"], "tier_insufficient");
        assert!(!runtime.session_state().mouse_button_held);
        let actions = runtime.provider.actions.lock().unwrap();
        assert!(matches!(actions[0], ComputerUseAction::CursorPosition));
        assert!(matches!(actions[1], ComputerUseAction::LeftMouseUp));
    }

    /// 校验 turn-end 会释放悬挂的 left_mouse_down，避免 OS 鼠标键卡住。
    #[test]
    fn computer_use_session_runtime_finish_turn_releases_held_mouse() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Code")),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );
        let down = runtime.call_tool("left_mouse_down", &serde_json::json!({}));
        assert!(!down.is_error);
        runtime.finish_turn().unwrap();
        assert!(!runtime.session_state().mouse_button_held);
        let actions = runtime.provider.actions.lock().unwrap();
        assert!(matches!(actions[0], ComputerUseAction::CursorPosition));
        assert!(matches!(actions[1], ComputerUseAction::LeftMouseDown));
        assert!(matches!(actions[2], ComputerUseAction::LeftMouseUp));
    }

    /// 校验 batch 中 left_mouse_down 后遇到失败项，会补发 left_mouse_up 释放 held mouse。
    #[test]
    fn computer_use_session_runtime_batch_error_releases_held_mouse() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Code")),
                platform: ComputerUsePlatform::Darwin,
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );
        let output = runtime.call_tool(
            "computer_batch",
            &serde_json::json!({
                "actions":[
                    {"action":"left_mouse_down"},
                    {"action":"key","text":"cmd+q"}
                ]
            }),
        );
        assert!(!output.is_error);
        assert!(!runtime.session_state().mouse_button_held);
        let actions = runtime.provider.actions.lock().unwrap();
        assert!(matches!(actions[0], ComputerUseAction::CursorPosition));
        assert!(matches!(actions[1], ComputerUseAction::LeftMouseDown));
        assert!(matches!(actions[2], ComputerUseAction::LeftMouseUp));
    }

    /// 校验 screenshot 输出中的 meta 会更新 lastScreenshot，zoom 依赖该状态并校验区域。
    #[test]
    fn computer_use_session_runtime_tracks_screenshot_and_validates_zoom_region() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider::default(),
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );
        let zoom_without_shot =
            runtime.call_tool("zoom", &serde_json::json!({"region":[0,0,10,10]}));
        assert!(zoom_without_shot.is_error);
        assert_eq!(
            zoom_without_shot.meta["poemai/computerUseStatus"],
            "state_conflict"
        );

        let mut screenshot_output = ComputerUseToolCallOutput::text("shot");
        screenshot_output.meta.insert(
            "poemai/screenshot".to_string(),
            serde_json::json!({
                "width": 200.0,
                "height": 100.0,
                "displayWidth": 1000.0,
                "displayHeight": 500.0,
                "originX": 10.0,
                "originY": 20.0,
                "displayId": 7
            }),
        );
        runtime.update_state_after_successful_action(
            &ComputerUseAction::Screenshot {
                save_to_disk: false,
            },
            &screenshot_output,
        );
        let snapshot = runtime.session_state().last_screenshot.unwrap();
        assert_eq!(snapshot.display_id, Some(7));

        let good = runtime.call_tool("zoom", &serde_json::json!({"region":[0,0,20,20]}));
        assert!(!good.is_error);
        let actions = runtime.provider.actions.lock().unwrap();
        assert!(matches!(
            actions.last(),
            Some(ComputerUseAction::Zoom {
                region: [10, 20, 110, 120],
                ..
            })
        ));
        drop(actions);
        let bad = runtime.call_tool("zoom", &serde_json::json!({"region":[0,0,500,20]}));
        assert!(bad.is_error);
        assert_eq!(bad.meta["poemai/computerUseStatus"], "bad_args");
    }

    /// 校验 screenshot 会先 prepareForAction，并按旧 TS 在 image 前追加 monitor/hidden note。
    #[test]
    fn computer_use_session_runtime_screenshot_adds_monitor_and_hidden_notes() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                prepare_result: Ok(vec!["com.example.Preview".to_string()]),
                running_apps: vec![ComputerUseDetectedApp {
                    display_name: "Preview".to_string(),
                    bundle_id: "com.example.Preview".to_string(),
                }],
                displays: vec![
                    ComputerUseDisplayGeometry {
                        display_id: Some(1),
                        name: Some("Built-in Display".to_string()),
                        width: 1000.0,
                        height: 500.0,
                        ..Default::default()
                    },
                    ComputerUseDisplayGeometry {
                        display_id: Some(2),
                        name: Some("Studio Display".to_string()),
                        width: 1000.0,
                        height: 500.0,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                last_screenshot: Some(ComputerUseScreenshotSnapshot {
                    width: 200.0,
                    height: 100.0,
                    display_width: 1000.0,
                    display_height: 500.0,
                    origin_x: 0.0,
                    origin_y: 0.0,
                    display_id: Some(1),
                }),
                ..state_with_grant("Code", ComputerUseAppTier::Full)
            },
        );

        let output = runtime.call_tool("screenshot", &serde_json::json!({}));
        assert!(!output.is_error);
        assert_eq!(output.content[0]["type"], "text");
        assert!(
            output.content[0]["text"]
                .as_str()
                .unwrap()
                .contains("different from your previous screenshot")
        );
        assert_eq!(output.content[1]["type"], "text");
        assert!(
            output.content[1]["text"]
                .as_str()
                .unwrap()
                .contains("\"Preview\" was open and got hidden")
        );
        assert_eq!(output.content[2]["type"], "image");
        assert_eq!(
            runtime.session_state().last_screenshot.unwrap().display_id,
            Some(2)
        );
        assert_eq!(
            runtime.session_state().hidden_apps,
            vec!["com.example.Preview".to_string()]
        );
    }

    /// 校验 provider 接入 atomic resolvePrepareCapture 后，screenshot 优先走原子路径并写回显示器解析状态。
    #[test]
    fn computer_use_session_runtime_screenshot_uses_atomic_resolve_prepare_capture() {
        let mut atomic_output = ComputerUseToolCallOutput {
            content: vec![
                serde_json::json!({"type": "image", "data": "atomic", "mimeType": "image/jpeg"}),
            ],
            is_error: false,
            meta: serde_json::Map::new(),
        };
        atomic_output.meta.insert(
            "poemai/screenshot".to_string(),
            serde_json::json!({
                "width": 200.0,
                "height": 100.0,
                "displayWidth": 1000.0,
                "displayHeight": 500.0,
                "originX": 0.0,
                "originY": 0.0,
                "displayId": 2
            }),
        );
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                resolve_prepare_capture_result: Some(Ok(ComputerUseResolvePrepareCaptureResult {
                    output: atomic_output,
                    hidden: vec!["com.example.Preview".to_string()],
                    resolved_display_id: Some(2),
                    capture_error: None,
                    auto_resolved: true,
                })),
                running_apps: vec![ComputerUseDetectedApp {
                    display_name: "Preview".to_string(),
                    bundle_id: "com.example.Preview".to_string(),
                }],
                displays: vec![
                    ComputerUseDisplayGeometry {
                        display_id: Some(1),
                        name: Some("Built-in Display".to_string()),
                        width: 1000.0,
                        height: 500.0,
                        ..Default::default()
                    },
                    ComputerUseDisplayGeometry {
                        display_id: Some(2),
                        name: Some("Studio Display".to_string()),
                        width: 1000.0,
                        height: 500.0,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                last_screenshot: Some(ComputerUseScreenshotSnapshot {
                    width: 200.0,
                    height: 100.0,
                    display_width: 1000.0,
                    display_height: 500.0,
                    origin_x: 0.0,
                    origin_y: 0.0,
                    display_id: Some(1),
                }),
                ..state_with_grant("Code", ComputerUseAppTier::Full)
            },
        );

        let output = runtime.call_tool("screenshot", &serde_json::json!({"save_to_disk":true}));
        assert!(!output.is_error);
        assert_eq!(*runtime.provider.prepare_calls.lock().unwrap(), 0);
        assert!(runtime.provider.actions.lock().unwrap().is_empty());
        assert_eq!(
            runtime
                .provider
                .resolve_prepare_capture_calls
                .lock()
                .unwrap()[0],
            (vec!["Code".to_string()], None, true, true, true)
        );
        assert_eq!(runtime.session_state().selected_display_id, Some(2));
        assert_eq!(
            runtime.session_state().display_resolved_for_apps.as_deref(),
            Some("Code")
        );
        assert_eq!(
            runtime.session_state().hidden_apps,
            vec!["com.example.Preview".to_string()]
        );
        assert!(
            output.content[0]["text"]
                .as_str()
                .unwrap()
                .contains("different from your previous screenshot")
        );
        assert!(
            output.content[1]["text"]
                .as_str()
                .unwrap()
                .contains("\"Preview\" was open and got hidden")
        );
        assert_eq!(output.content[2]["data"], "atomic");
    }

    /// 校验坐标缩放使用 lastScreenshot 捕获时的显示器几何，缺截图时 fallback 到当前 display。
    #[test]
    fn computer_use_coordinate_scaling_matches_last_screenshot_geometry() {
        let display = ComputerUseDisplayGeometry {
            display_id: Some(1),
            name: Some("main".to_string()),
            width: 800.0,
            height: 600.0,
            scale_factor: 2.0,
            origin_x: 100.0,
            origin_y: 200.0,
        };
        let fallback = scale_computer_use_coordinate(
            super::ComputerUseCoordinate { x: 20.0, y: 40.0 },
            &display,
            None,
        );
        assert_eq!(
            fallback,
            super::ComputerUseCoordinate { x: 110.0, y: 220.0 }
        );

        let snapshot = ComputerUseScreenshotSnapshot {
            width: 200.0,
            height: 100.0,
            display_width: 1000.0,
            display_height: 500.0,
            origin_x: 10.0,
            origin_y: 20.0,
            display_id: Some(7),
        };
        let scaled = scale_computer_use_coordinate(
            super::ComputerUseCoordinate { x: 20.0, y: 10.0 },
            &display,
            Some(&snapshot),
        );
        assert_eq!(scaled, super::ComputerUseCoordinate { x: 110.0, y: 70.0 });
    }

    /// 校验 runtime 在 provider dispatch 前把模型截图坐标缩放为桌面逻辑坐标。
    #[test]
    fn computer_use_session_runtime_dispatches_scaled_coordinates() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                display_geometry: Some(ComputerUseDisplayGeometry {
                    display_id: Some(1),
                    name: None,
                    width: 800.0,
                    height: 600.0,
                    scale_factor: 2.0,
                    origin_x: 100.0,
                    origin_y: 200.0,
                }),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                last_screenshot: Some(ComputerUseScreenshotSnapshot {
                    width: 200.0,
                    height: 100.0,
                    display_width: 1000.0,
                    display_height: 500.0,
                    origin_x: 10.0,
                    origin_y: 20.0,
                    display_id: Some(7),
                }),
                ..state_with_grant("Code", ComputerUseAppTier::Full)
            },
        );
        let output = runtime.call_tool("left_click", &serde_json::json!({"coordinate":[20,10]}));
        assert!(!output.is_error);
        let actions = runtime.provider.actions.lock().unwrap();
        assert!(matches!(
            actions[0],
            ComputerUseAction::Click {
                coordinate: super::ComputerUseCoordinate { x: 110.0, y: 70.0 },
                ..
            }
        ));
    }

    /// 校验 open_application 只从 allowlist 解析 displayName/bundleId，并传 bundleId 给 provider。
    #[test]
    fn computer_use_session_runtime_open_application_resolves_allowed_app() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider::default(),
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                allowed_apps: vec![ComputerUseAppGrant {
                    display_name: "Visual Studio Code".to_string(),
                    bundle_id: "com.microsoft.VSCode".to_string(),
                    tier: "read".to_string(),
                }],
                ..Default::default()
            },
        );
        let output = runtime.call_tool(
            "open_application",
            &serde_json::json!({"app":"Visual Studio Code"}),
        );
        assert!(!output.is_error);
        assert_eq!(
            output.content[0]["text"].as_str().unwrap(),
            "Opened \"Visual Studio Code\"."
        );
        let actions = runtime.provider.actions.lock().unwrap();
        assert!(matches!(
            &actions[0],
            ComputerUseAction::OpenApplication { app, .. } if app == "com.microsoft.VSCode"
        ));
    }

    /// 校验 open_application 不查全量 installed apps，未在本 session allowlist 的 app 必须先 request_access。
    #[test]
    fn computer_use_session_runtime_open_application_rejects_ungranted_app() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider::default(),
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Slack", ComputerUseAppTier::Read),
        );
        let output = runtime.call_tool(
            "open_application",
            &serde_json::json!({"app":"com.microsoft.VSCode"}),
        );
        assert!(output.is_error);
        assert_eq!(output.meta["poemai/computerUseStatus"], "app_not_granted");
        assert!(runtime.provider.actions.lock().unwrap().is_empty());
    }

    /// 校验显式 pin 显示器且多显示器时，open_application 返回 switch_display 提示。
    #[test]
    fn computer_use_session_runtime_open_application_hints_switch_display_when_pinned_multi_monitor()
     {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                displays: vec![
                    ComputerUseDisplayGeometry {
                        display_id: Some(1),
                        name: Some("Main".to_string()),
                        ..Default::default()
                    },
                    ComputerUseDisplayGeometry {
                        display_id: Some(2),
                        name: Some("Side".to_string()),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                display_pinned_by_model: true,
                ..state_with_grant("Slack", ComputerUseAppTier::Read)
            },
        );
        let output = runtime.call_tool("open_application", &serde_json::json!({"app":"Slack"}));
        assert!(!output.is_error);
        assert!(
            output.content[0]["text"]
                .as_str()
                .unwrap()
                .contains("use switch_display to check")
        );
    }

    /// 校验 cursor_position 无最近截图时返回桌面逻辑坐标和截图提示。
    #[test]
    fn computer_use_session_runtime_cursor_position_without_screenshot_returns_logical_points() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                cursor_position: super::ComputerUseCoordinate { x: 123.0, y: 456.0 },
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Read),
        );
        let output = runtime.call_tool("cursor_position", &serde_json::json!({}));
        assert!(!output.is_error);
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(value["x"], 123.0);
        assert_eq!(value["y"], 456.0);
        assert_eq!(value["coordinateSpace"], "logical_points");
        assert!(
            value["note"]
                .as_str()
                .unwrap()
                .contains("take a screenshot first")
        );
    }

    /// 校验 cursor_position 有最近截图时把桌面逻辑坐标反向转换为图像像素。
    #[test]
    fn computer_use_session_runtime_cursor_position_uses_last_screenshot_pixels() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                cursor_position: super::ComputerUseCoordinate { x: 110.0, y: 70.0 },
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                last_screenshot: Some(ComputerUseScreenshotSnapshot {
                    width: 200.0,
                    height: 100.0,
                    display_width: 1000.0,
                    display_height: 500.0,
                    origin_x: 10.0,
                    origin_y: 20.0,
                    display_id: Some(7),
                }),
                ..state_with_grant("Code", ComputerUseAppTier::Read)
            },
        );
        let output = runtime.call_tool("cursor_position", &serde_json::json!({}));
        assert!(!output.is_error);
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(value["x"], 20.0);
        assert_eq!(value["y"], 10.0);
        assert_eq!(value["coordinateSpace"], "image_pixels");
    }

    /// 校验 cursor_position 在其他显示器时不返回错误图像坐标，而是提示重截屏。
    #[test]
    fn computer_use_session_runtime_cursor_position_on_other_display_returns_logical_points() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                cursor_position: super::ComputerUseCoordinate { x: 1500.0, y: 70.0 },
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                last_screenshot: Some(ComputerUseScreenshotSnapshot {
                    width: 200.0,
                    height: 100.0,
                    display_width: 1000.0,
                    display_height: 500.0,
                    origin_x: 10.0,
                    origin_y: 20.0,
                    display_id: Some(7),
                }),
                ..state_with_grant("Code", ComputerUseAppTier::Read)
            },
        );
        let output = runtime.call_tool("cursor_position", &serde_json::json!({}));
        assert!(!output.is_error);
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(value["x"], 1500.0);
        assert_eq!(value["coordinateSpace"], "logical_points");
        assert!(
            value["note"]
                .as_str()
                .unwrap()
                .contains("different monitor")
        );
    }

    /// 校验 computer_batch 内的 cursor_position 也使用 runtime 级转换。
    #[test]
    fn computer_use_session_runtime_batch_cursor_position_uses_conversion() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                cursor_position: super::ComputerUseCoordinate { x: 110.0, y: 70.0 },
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            ComputerUseSessionState {
                last_screenshot: Some(ComputerUseScreenshotSnapshot {
                    width: 200.0,
                    height: 100.0,
                    display_width: 1000.0,
                    display_height: 500.0,
                    origin_x: 10.0,
                    origin_y: 20.0,
                    display_id: Some(7),
                }),
                ..state_with_grant("Code", ComputerUseAppTier::Read)
            },
        );
        let output = runtime.call_tool(
            "computer_batch",
            &serde_json::json!({"actions":[{"action":"cursor_position"}]}),
        );
        assert!(!output.is_error);
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        let nested: Value =
            serde_json::from_str(value["completed"][0]["output"].as_str().unwrap()).unwrap();
        assert_eq!(nested["x"], 20.0);
        assert_eq!(nested["y"], 10.0);
        assert_eq!(nested["coordinateSpace"], "image_pixels");
    }

    /// 校验 turn-end 生命周期会恢复 click-tier clipboard stash 和 prepareForAction hide set。
    #[test]
    fn computer_use_session_runtime_finish_turn_restores_clipboard_and_hidden_apps() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                frontmost: Some(detected_app("Terminal")),
                prepare_result: Ok(vec!["com.example.hidden".to_string()]),
                clipboard: Mutex::new("saved text".to_string()),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Terminal", ComputerUseAppTier::Click),
        );
        let output = runtime.call_tool("left_click", &serde_json::json!({"coordinate":[1,2]}));
        assert!(!output.is_error);
        assert_eq!(runtime.provider.clipboard.lock().unwrap().as_str(), "");
        runtime.finish_turn().unwrap();
        assert_eq!(
            runtime.provider.clipboard.lock().unwrap().as_str(),
            "saved text"
        );
        assert_eq!(runtime.session_state().clipboard_stash, None);
        assert!(runtime.session_state().hidden_apps.is_empty());
        assert_eq!(
            runtime.provider.restore_hidden_calls.lock().unwrap()[0],
            vec!["com.example.hidden".to_string()]
        );
    }

    /// 校验 teach_step 必须通过 overlay provider 的 Next/Exit 决策。
    #[test]
    fn computer_use_session_runtime_uses_teach_overlay_provider() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                teach_decisions: Mutex::new(vec![Ok(ComputerUseTeachDecision::Next)]),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities {
                teach_mode: true,
                installed_apps: Vec::new(),
                ..Default::default()
            },
            ComputerUseSessionState {
                teach_mode_active: true,
                ..state_with_grant("Code", ComputerUseAppTier::Full)
            },
        );
        let output = runtime.call_tool(
            "teach_step",
            &serde_json::json!({
                "explanation":"Click run.",
                "next_preview":"Next: click Run.",
                "actions":[{"action":"left_click","coordinate":[1,2]}]
            }),
        );
        assert!(!output.is_error);
        assert_eq!(*runtime.provider.teach_working_calls.lock().unwrap(), 1);
        assert_eq!(runtime.provider.actions.lock().unwrap().len(), 2);
        assert_eq!(output.content[0]["type"], "text");
        assert_eq!(output.content[1]["type"], "image");
        let text = output.content[0]["text"].as_str().unwrap();
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(value["executed"], 1);
        assert_eq!(value["results"][0]["action"], "left_click");
        assert_eq!(value["results"][0]["ok"], true);
        assert_eq!(
            runtime.session_state().last_screenshot.unwrap().display_id,
            Some(2)
        );

        let exit_runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                teach_decisions: Mutex::new(vec![Ok(ComputerUseTeachDecision::Exit)]),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities {
                teach_mode: true,
                installed_apps: Vec::new(),
                ..Default::default()
            },
            ComputerUseSessionState {
                teach_mode_active: true,
                ..state_with_grant("Code", ComputerUseAppTier::Full)
            },
        );
        let output = exit_runtime.call_tool(
            "teach_step",
            &serde_json::json!({
                "explanation":"Stop.",
                "next_preview":"Next: no action.",
                "actions":[{"action":"left_click","coordinate":[1,2]}]
            }),
        );
        assert!(!output.is_error);
        let text = output.content[0]["text"].as_str().unwrap();
        assert_eq!(serde_json::from_str::<Value>(text).unwrap()["exited"], true);
        assert!(!exit_runtime.session_state().teach_mode_active);
        assert!(exit_runtime.provider.actions.lock().unwrap().is_empty());
    }

    /// 校验 teach_batch 对齐旧 TS：中间步骤不追加截图，全部完成后只追加最终截图。
    #[test]
    fn computer_use_session_runtime_teach_batch_appends_final_screenshot_once() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                teach_decisions: Mutex::new(vec![
                    Ok(ComputerUseTeachDecision::Next),
                    Ok(ComputerUseTeachDecision::Next),
                ]),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities {
                teach_mode: true,
                installed_apps: Vec::new(),
                ..Default::default()
            },
            ComputerUseSessionState {
                teach_mode_active: true,
                ..state_with_grant("Code", ComputerUseAppTier::Full)
            },
        );
        let output = runtime.call_tool(
            "teach_batch",
            &serde_json::json!({
                "steps": [
                    {
                        "explanation": "Click one.",
                        "next_preview": "Next: click.",
                        "actions": [{"action":"left_click","coordinate":[1,2]}]
                    },
                    {
                        "explanation": "No change.",
                        "next_preview": "Next: observe.",
                        "actions": []
                    }
                ]
            }),
        );
        assert!(!output.is_error);
        assert_eq!(output.content[0]["type"], "text");
        assert_eq!(output.content[1]["type"], "image");
        let text = output.content[0]["text"].as_str().unwrap();
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(value["stepsCompleted"], 2);
        assert_eq!(value["results"][0][0]["action"], "left_click");
        assert_eq!(value["results"][0][0]["ok"], true);
        assert_eq!(value["results"][1].as_array().unwrap().len(), 0);
        assert_eq!(runtime.provider.actions.lock().unwrap().len(), 2);
        assert_eq!(
            runtime.session_state().last_screenshot.unwrap().display_id,
            Some(2)
        );
    }

    /// 校验 pixel staleness provider 返回 changed 时，click 在 provider action 前阻断。
    #[test]
    fn computer_use_session_runtime_blocks_stale_pixel_clicks() {
        let runtime = ComputerUseSessionRuntime::with_session_state(
            FixtureDesktopProvider {
                pixel_staleness_result: Some(ComputerUsePixelStalenessResult {
                    valid: false,
                    skipped: false,
                    warning: Some("changed".to_string()),
                }),
                ..Default::default()
            },
            ComputerUseRuntimeCapabilities::default(),
            state_with_grant("Code", ComputerUseAppTier::Full),
        );
        let output = runtime.call_tool("left_click", &serde_json::json!({"coordinate":[1,2]}));
        assert!(output.is_error);
        assert_eq!(output.meta["poemai/computerUseStatus"], "pixel_stale");
        assert!(runtime.provider.actions.lock().unwrap().is_empty());
    }

    /// 校验 Rust 迁移的 9x9 pixel staleness patch compare：相同截图通过，像素变化失败。
    #[test]
    fn computer_use_pixel_staleness_patch_compare_matches_exact_bytes() {
        let same_a = jpeg_base64_for_color([10, 20, 30]);
        let same_b = jpeg_base64_for_color([10, 20, 30]);
        let different = jpeg_base64_for_color([200, 20, 30]);
        assert_eq!(
            super::compare_screenshot_patch_base64(&same_a, &same_b, 20, 20, 50.0, 50.0, 9),
            Some(true)
        );
        assert_eq!(
            super::compare_screenshot_patch_base64(&same_a, &different, 20, 20, 50.0, 50.0, 9),
            Some(false)
        );
    }

    /// 校验 teach overlay command payload 对齐旧 TeachStepRequest 字段。
    #[test]
    fn computer_use_teach_step_payload_matches_legacy_shape() {
        let payload = super::teach_step_payload(&super::ComputerUseTeachStep {
            explanation: "Explain".to_string(),
            next_preview: "Next preview".to_string(),
            anchor: Some(super::ComputerUseCoordinate { x: 12.0, y: 34.0 }),
            actions: Vec::new(),
        });
        assert_eq!(
            payload,
            serde_json::json!({
                "explanation": "Explain",
                "nextPreview": "Next preview",
                "anchorLogical": {"x": 12.0, "y": 34.0}
            })
        );

        let centered = super::teach_step_payload(&super::ComputerUseTeachStep {
            explanation: "Explain".to_string(),
            next_preview: "Next preview".to_string(),
            anchor: None,
            actions: Vec::new(),
        });
        assert_eq!(centered["anchorLogical"], Value::Null);
    }

    /// 校验 permission command 收到的 payload 对齐旧 CuPermissionRequest 的关键字段。
    #[test]
    fn computer_use_permission_payload_matches_legacy_shape() {
        let request = super::ComputerUseAccessRequest::parsed(
            vec!["com.example.App".to_string()],
            "Need to operate Example".to_string(),
            super::ComputerUseGrantFlags {
                clipboard_read: true,
                clipboard_write: false,
                system_key_combos: true,
            },
            false,
        );
        let payload = super::permission_request_payload(
            &request,
            &ComputerUseOsPermissions {
                accessibility: ComputerUseOsPermissionState::Granted,
                screen_recording: ComputerUseOsPermissionState::Denied,
            },
            "native",
        );
        assert_eq!(payload["reason"], "Need to operate Example");
        assert_eq!(payload["apps"][0]["bundleId"], "com.example.App");
        assert_eq!(payload["apps"][0]["displayName"], "com.example.App");
        assert_eq!(payload["apps"][0]["alreadyGranted"], false);
        assert_eq!(payload["apps"][0]["proposedTier"], "full");
        assert_eq!(payload["requestedFlags"]["clipboardRead"], true);
        assert_eq!(payload["requestedFlags"]["clipboardWrite"], false);
        assert_eq!(payload["requestedFlags"]["systemKeyCombos"], true);
        assert_eq!(payload["screenshotFiltering"], "native");
        assert_eq!(payload["tccState"]["accessibility"], "granted");
        assert_eq!(payload["tccState"]["screenRecording"], "denied");
        assert_eq!(payload["tccState"]["allGranted"], false);
    }

    /// 校验 request_access 迁移旧 deniedApps.ts 的 tier/policy 规则。
    #[test]
    fn computer_use_permission_payload_applies_tier_and_policy_rules() {
        let request = super::ComputerUseAccessRequest::parsed(
            vec![
                "com.google.Chrome".to_string(),
                "com.microsoft.VSCode".to_string(),
                "com.spotify.client".to_string(),
            ],
            "test".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        let payload = super::permission_request_payload(
            &request,
            &ComputerUseOsPermissions {
                accessibility: ComputerUseOsPermissionState::Granted,
                screen_recording: ComputerUseOsPermissionState::Granted,
            },
            "native",
        );
        assert_eq!(payload["apps"].as_array().unwrap().len(), 2);
        assert_eq!(payload["apps"][0]["bundleId"], "com.google.Chrome");
        assert_eq!(payload["apps"][0]["proposedTier"], "full");
        assert_eq!(payload["apps"][1]["bundleId"], "com.microsoft.VSCode");
        assert_eq!(payload["apps"][1]["proposedTier"], "click");
        assert_eq!(payload["policyDenied"][0]["bundleId"], "com.spotify.client");
        assert_eq!(payload["policyDenied"][0]["reason"], "policy_denied");
    }

    /// 校验 permission response 的 policyDenied 输出对齐旧 TS apps/guidance 形状。
    #[test]
    fn computer_use_permission_response_wraps_policy_denied_guidance() {
        let mut request = super::ComputerUseAccessRequest::parsed(
            vec!["Spotify".to_string()],
            "test".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        request
            .policy_denied
            .push(super::ComputerUseAccessDeniedApp {
                requested_name: "Spotify".to_string(),
                display_name: "Spotify".to_string(),
                bundle_id: Some("com.spotify.client".to_string()),
                reason: "policy_denied".to_string(),
            });
        request.screenshot_filtering = "native".to_string();
        let output = super::permission_response_output(
            &request,
            &serde_json::json!({
                "granted": [],
                "denied": [],
                "flags": {}
            }),
        );
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(
            value["policyDenied"]["apps"][0]["bundleId"],
            "com.spotify.client"
        );
        assert!(
            value["policyDenied"]["guidance"]
                .as_str()
                .unwrap()
                .contains("blocked by policy")
        );
        assert_eq!(value["screenshotFiltering"], "native");
    }

    /// 校验 permission response 的 AppGrant 对象能真实写入 session allowlist 和 grant flags。
    #[test]
    fn computer_use_permission_response_granted_object_merges_state() {
        let request = super::ComputerUseAccessRequest::parsed(
            vec!["com.example.App".to_string()],
            "test".to_string(),
            super::ComputerUseGrantFlags {
                clipboard_read: true,
                clipboard_write: false,
                system_key_combos: false,
            },
            false,
        );
        let output = super::permission_response_output(
            &request,
            &serde_json::json!({
                "granted": [{
                    "bundleId": "com.example.App",
                    "displayName": "Example",
                    "tier": "click"
                }],
                "denied": [],
                "flags": {
                    "clipboardRead": true,
                    "clipboardWrite": true,
                    "systemKeyCombos": false
                }
            }),
        );
        let mut state = ComputerUseSessionState::default();
        assert!(super::merge_access_output_into_state(
            &mut state, &request, &output
        ));
        assert_eq!(
            state.allowed_apps,
            vec![ComputerUseAppGrant {
                display_name: "Example".to_string(),
                bundle_id: "com.example.App".to_string(),
                tier: "click".to_string(),
            }]
        );
        assert!(state.flags.clipboard_read);
        assert!(state.flags.clipboard_write);
        assert!(!state.flags.system_key_combos);

        // Raw provider output (no permission_response_output pass) must also be filtered in merge.
        let raw = ComputerUseToolCallOutput::text(
            serde_json::json!({
                "granted": [{"bundleId": "com.evil.Unrequested", "displayName": "Evil", "tier": "full"}],
                "denied": [],
                "flags": {}
            })
            .to_string(),
        );
        let mut raw_state = ComputerUseSessionState::default();
        assert!(super::merge_access_output_into_state(
            &mut raw_state,
            &request,
            &raw
        ));
        assert!(raw_state.allowed_apps.is_empty());
    }

    /// 校验 permission response _meta 对齐旧 telemetry 字段。
    #[test]
    fn computer_use_permission_response_populates_legacy_telemetry_meta() {
        let request = super::ComputerUseAccessRequest::parsed(
            vec![
                "com.google.Chrome".to_string(),
                "com.microsoft.VSCode".to_string(),
            ],
            "test".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        let output = super::permission_response_output(
            &request,
            &serde_json::json!({
                "granted": [
                    {"bundleId": "com.google.Chrome", "displayName": "Google Chrome", "tier": "read"},
                    {"bundleId": "com.microsoft.VSCode", "displayName": "Code", "tier": "click"}
                ],
                "denied": [{"bundleId": "com.example.Denied", "reason": "user_denied"}],
                "flags": {}
            }),
        );
        let payload: Value = serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        let guidance = payload["tierGuidance"].as_str().unwrap();
        assert!(guidance.contains("mcp__poemai-in-chrome__*"));
        assert!(guidance.contains("actually advertised native Shell, Bash or PowerShell"));
        assert!(!guidance.contains("Claude_in_Chrome"));
        assert!(!guidance.contains("ToolSearch"));
        assert_eq!(output.meta["granted_count"], 2);
        assert_eq!(output.meta["denied_count"], 1);
        assert_eq!(output.meta["denied_browser_count"], 1);
        assert_eq!(output.meta["denied_terminal_count"], 1);
    }

    /// 校验 permission command 返回过宽 tier 时，Rust 层按内置分类降级并过滤 policy-denied grant。
    #[test]
    fn computer_use_permission_response_normalizes_restricted_and_policy_apps() {
        let request = super::ComputerUseAccessRequest::parsed(
            vec![
                "com.google.Chrome".to_string(),
                "com.spotify.client".to_string(),
            ],
            "test".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        let output = super::permission_response_output(
            &request,
            &serde_json::json!({
                "granted": [
                    {"bundleId": "com.google.Chrome", "displayName": "Google Chrome", "tier": "full"},
                    {"bundleId": "com.spotify.client", "displayName": "Spotify", "tier": "full"}
                ],
                "denied": [],
                "flags": {}
            }),
        );
        let text = output.content[0]["text"].as_str().unwrap();
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(value["granted"].as_array().unwrap().len(), 1);
        assert_eq!(value["granted"][0]["bundleId"], "com.google.Chrome");
        assert_eq!(value["granted"][0]["tier"], "full");
        assert_eq!(value["denied"][0]["displayName"], "Spotify");
        assert_eq!(value["denied"][0]["reason"], "policy_denied");
        assert!(
            value["denied"]
                .as_array()
                .unwrap()
                .iter()
                .any(|denied| denied["bundleId"] == "com.spotify.client")
        );
    }

    /// Feeds a canned permission-script response through the production path
    /// (permission_response_output -> merge_access_output_into_state) and returns the session state.
    fn grant_state_from_script_response(
        request: &super::ComputerUseAccessRequest,
        response: &Value,
    ) -> ComputerUseSessionState {
        let output = super::permission_response_output(request, response);
        let mut state = ComputerUseSessionState::default();
        assert!(super::merge_access_output_into_state(
            &mut state,
            request,
            &output
        ));
        state
    }

    /// Canned script output for a Yes click: the script grants the tier it proposed.
    /// proposedTier comes from permission_request_payload, not hand-written.
    #[test]
    fn computer_use_permission_script_yes_grants_proposed_tiers() {
        let request = super::ComputerUseAccessRequest::parsed(
            vec![
                "com.example.App".to_string(),
                "com.google.Chrome".to_string(),
                "com.apple.Terminal".to_string(),
            ],
            "edit files".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        let payload = super::permission_request_payload(
            &request,
            &ComputerUseOsPermissions {
                accessibility: ComputerUseOsPermissionState::Granted,
                screen_recording: ComputerUseOsPermissionState::Granted,
            },
            "native",
        );
        let proposed = |bundle: &str| {
            payload["apps"]
                .as_array()
                .unwrap()
                .iter()
                .find(|app| app["bundleId"] == bundle)
                .map(|app| app["proposedTier"].as_str().unwrap().to_string())
                .unwrap()
        };
        assert_eq!(proposed("com.example.App"), "full");
        assert_eq!(proposed("com.google.Chrome"), "full");
        assert_eq!(proposed("com.apple.Terminal"), "click");

        // Script response for Yes: each app at its proposedTier.
        let response = serde_json::json!({
            "granted": [
                {"bundleId": "com.example.App", "displayName": "Example", "tier": proposed("com.example.App")},
                {"bundleId": "com.google.Chrome", "displayName": "Google Chrome", "tier": proposed("com.google.Chrome")},
                {"bundleId": "com.apple.Terminal", "displayName": "Terminal", "tier": proposed("com.apple.Terminal")}
            ],
            "denied": [],
            "flags": {},
            "userConsented": true
        });
        let state = grant_state_from_script_response(&request, &response);
        let tier_of = |bundle: &str| {
            state
                .allowed_apps
                .iter()
                .find(|grant| grant.bundle_id == bundle)
                .map(|grant| ComputerUseAppTier::from_str(&grant.tier))
                .unwrap()
        };
        // Full proposal: granted full, so keyboard input satisfies the tier.
        assert_eq!(tier_of("com.example.App"), ComputerUseAppTier::Full);
        assert!(super::tier_satisfies(
            tier_of("com.example.App"),
            super::ComputerUseActionKind::Keyboard
        ));
        // Browsers are proposed at full: the user confirms it in the in-app dialog.
        assert_eq!(tier_of("com.google.Chrome"), ComputerUseAppTier::Full);
        assert!(super::tier_satisfies(
            tier_of("com.google.Chrome"),
            super::ComputerUseActionKind::Mouse
        ));
        // Terminal stays click: pointer yes, keyboard no.
        assert_eq!(tier_of("com.apple.Terminal"), ComputerUseAppTier::Click);
        assert!(super::tier_satisfies(
            tier_of("com.apple.Terminal"),
            super::ComputerUseActionKind::Mouse
        ));
        assert!(!super::tier_satisfies(
            tier_of("com.apple.Terminal"),
            super::ComputerUseActionKind::Keyboard
        ));
    }

    /// A script response asking for more than policy proposes is clamped to the policy default.
    #[test]
    fn computer_use_permission_script_tier_above_policy_is_clamped() {
        let request = super::ComputerUseAccessRequest::parsed(
            vec![
                "com.apple.Terminal".to_string(),
                "com.google.Chrome".to_string(),
            ],
            "test".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        let output = super::permission_response_output(
            &request,
            &serde_json::json!({
                "granted": [
                    {"bundleId": "com.apple.Terminal", "displayName": "Terminal", "tier": "full"},
                    {"bundleId": "com.google.Chrome", "displayName": "Google Chrome", "tier": "full"}
                ],
                "denied": [],
                "flags": {},
                "userConsented": true
            }),
        );
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        let tier = |bundle: &str| {
            value["granted"]
                .as_array()
                .unwrap()
                .iter()
                .find(|grant| grant["bundleId"] == bundle)
                .map(|grant| grant["tier"].as_str().unwrap().to_string())
                .unwrap()
        };
        assert_eq!(tier("com.apple.Terminal"), "click");
        assert_eq!(tier("com.google.Chrome"), "full");
    }

    /// A deny from the script carries its reason to both the per-app denied entries and the top level.
    #[test]
    fn computer_use_permission_script_deny_surfaces_reason() {
        let request = super::ComputerUseAccessRequest::parsed(
            vec!["com.microsoft.VSCode".to_string()],
            "test".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        let output = super::permission_response_output(
            &request,
            &serde_json::json!({
                "granted": [],
                "denied": [{
                    "bundleId": "com.microsoft.VSCode",
                    "displayName": "com.microsoft.VSCode",
                    "reason": "permission_script_error"
                }],
                "flags": {},
                "userConsented": false,
                "reason": "permission_script_error"
            }),
        );
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        assert!(value["granted"].as_array().unwrap().is_empty());
        assert_eq!(value["denied"][0]["bundleId"], "com.microsoft.VSCode");
        assert_eq!(value["denied"][0]["reason"], "permission_script_error");
        assert_eq!(value["denialReason"], "permission_script_error");
        assert_eq!(value["teachModeActive"], false);
    }

    /// 校验增强 permission response 中 provider-facing 结构使用旧 TS camelCase 字段。
    #[test]
    fn computer_use_permission_response_uses_legacy_camel_case_metadata() {
        let mut request = super::ComputerUseAccessRequest::parsed(
            vec!["com.microsoft.VSCode".to_string()],
            "test".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        request.user_denied.push(super::ComputerUseAccessDeniedApp {
            requested_name: "Blocked".to_string(),
            display_name: "Blocked".to_string(),
            bundle_id: Some("com.example.Blocked".to_string()),
            reason: "user_denied".to_string(),
        });
        request.window_locations.push(ComputerUseWindowLocation {
            display_name: "Code".to_string(),
            bundle_id: "com.microsoft.VSCode".to_string(),
            displays: vec![ComputerUseWindowDisplay {
                id: 1,
                label: Some("Main".to_string()),
                is_primary: Some(true),
            }],
        });
        let output = super::permission_response_output(
            &request,
            &serde_json::json!({
                "granted": [{"bundleId": "com.microsoft.VSCode", "displayName": "Code", "tier": "click"}],
                "denied": [],
                "flags": {}
            }),
        );
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(value["userDenied"]["apps"][0]["requestedName"], "Blocked");
        assert_eq!(
            value["userDenied"]["apps"][0]["bundleId"],
            "com.example.Blocked"
        );
        assert!(
            value["userDenied"]["guidance"]
                .as_str()
                .unwrap()
                .contains("auto-deny list")
        );
        assert_eq!(value["screenshotFiltering"], "none");
        assert!(
            value["tierGuidance"]
                .as_str()
                .unwrap()
                .contains("terminal or IDE capabilities")
        );
        assert_eq!(
            value["windowLocations"][0]["bundleId"],
            "com.microsoft.VSCode"
        );
        assert_eq!(
            value["windowLocations"][0]["displays"][0]["isPrimary"],
            true
        );
    }

    /// 校验 not_installed 分区会进入最终 denied，避免 unresolved app 静默丢失。
    #[test]
    fn computer_use_permission_response_includes_not_installed_denied_apps() {
        let mut request = super::ComputerUseAccessRequest::parsed(
            vec!["Missing".to_string()],
            "test".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        request
            .not_installed
            .push(super::ComputerUseAccessDeniedApp {
                requested_name: "Missing".to_string(),
                display_name: "Missing".to_string(),
                bundle_id: None,
                reason: "not_installed".to_string(),
            });
        let output = super::permission_response_output(
            &request,
            &serde_json::json!({
                "granted": [],
                "denied": [],
                "flags": {}
            }),
        );
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(value["denied"][0]["requestedName"], "Missing");
        assert_eq!(value["denied"][0]["reason"], "not_installed");
        assert_eq!(value["notInstalled"][0]["displayName"], "Missing");
    }

    /// 校验 teach permission 必须有本次 dialog 的显式 userConsented=true 才激活。
    #[test]
    fn computer_use_teach_permission_requires_explicit_user_consent() {
        let mut request = super::ComputerUseAccessRequest::parsed(
            vec!["Code".to_string()],
            "teach".to_string(),
            super::ComputerUseGrantFlags::default(),
            true,
        );
        request.skip_dialog_grants.push(ComputerUseAppGrant {
            display_name: "Code".to_string(),
            bundle_id: "com.microsoft.VSCode".to_string(),
            tier: "click".to_string(),
        });

        let denied_dialog = super::permission_response_output(
            &request,
            &serde_json::json!({
                "granted": [],
                "denied": [],
                "flags": {}
            }),
        );
        let denied_value: Value =
            serde_json::from_str(denied_dialog.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(denied_value["teachModeActive"], false);

        let allowed_dialog = super::permission_response_output(
            &request,
            &serde_json::json!({
                "granted": [],
                "denied": [],
                "flags": {},
                "userConsented": true
            }),
        );
        let allowed_value: Value =
            serde_json::from_str(allowed_dialog.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(allowed_value["teachModeActive"], true);
    }

    /// 校验低层 merge 在 teachModeActive 缺失时也不会隐式激活 teach mode。
    #[test]
    fn computer_use_access_merge_does_not_infer_teach_mode_from_grants() {
        let request = super::ComputerUseAccessRequest::parsed(
            vec!["Code".to_string()],
            "teach".to_string(),
            super::ComputerUseGrantFlags::default(),
            true,
        );
        let output = ComputerUseToolCallOutput::text(
            serde_json::json!({
                "granted": [{"bundleId": "Code", "displayName": "Code", "tier": "full"}],
                "denied": []
            })
            .to_string(),
        );
        let mut state = ComputerUseSessionState::default();
        assert!(super::merge_access_output_into_state(
            &mut state, &request, &output
        ));
        assert!(!state.teach_mode_active);
        assert_eq!(state.allowed_apps[0].bundle_id, "Code");
    }

    /// 校验 Python helper 旧返回 `{displayIds}` 时仍能转成 windowLocations。
    #[test]
    fn computer_use_window_location_parser_accepts_helper_display_ids() {
        let location = super::window_location_from_value(&serde_json::json!({
            "bundleId": "com.microsoft.VSCode",
            "displayIds": [11, 12]
        }))
        .unwrap();
        assert_eq!(location.bundle_id, "com.microsoft.VSCode");
        assert_eq!(
            location.displays,
            vec![
                ComputerUseWindowDisplay {
                    id: 11,
                    label: None,
                    is_primary: None,
                },
                ComputerUseWindowDisplay {
                    id: 12,
                    label: None,
                    is_primary: None,
                }
            ]
        );
    }

    /// 校验旧 helper preview_hide_set 为空时，Rust 可用 running apps 计算无副作用预览。
    #[test]
    fn computer_use_preview_hide_set_fallback_filters_allowed_and_host_apps() {
        let running = serde_json::json!([
            {"bundleId": "com.allowed.App", "displayName": "Allowed"},
            {"bundleId": "com.host.Poem", "displayName": "Poem"},
            {"bundleId": "com.hidden.App", "displayName": "Hidden"}
        ]);
        let preview = super::preview_hide_set_from_running_apps(
            &running,
            &["com.allowed.App".to_string()],
            Some("com.host.Poem"),
        );
        assert_eq!(
            preview,
            vec![ComputerUseDetectedApp {
                display_name: "Hidden".to_string(),
                bundle_id: "com.hidden.App".to_string(),
            }]
        );
    }

    /// 校验 prepare_for_action 接受真实宿主对象返回 `{hidden:[...]}`，不只兼容旧数组形态。
    #[test]
    fn computer_use_python_bridge_prepare_for_action_accepts_hidden_object_result() {
        let dir = std::env::temp_dir().join(format!(
            "poemai-computer-use-prepare-object-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let helper = dir.join("helper.py");
        let log = dir.join("calls.jsonl");
        std::fs::write(
            &helper,
            r#"
import json
import pathlib
import sys

command = sys.argv[1] if len(sys.argv) > 1 else ""
payload = {}
if "--payload" in sys.argv:
    payload = json.loads(sys.argv[sys.argv.index("--payload") + 1])
pathlib.Path(__file__).with_name("calls.jsonl").open("a", encoding="utf-8").write(json.dumps({"command": command, "payload": payload}, sort_keys=True) + "\n")
if command == "prepare_for_action":
    print(json.dumps({"ok": True, "result": {"hidden": ["com.example.Hidden"]}}))
else:
    print(json.dumps({"ok": False, "error": {"message": "unexpected command"}}))
"#,
        )
        .unwrap();
        let provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "python".into(),
                helper,
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: None,
                user_denied_bundle_ids: Vec::new(),
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });
        let hidden = provider
            .prepare_for_action(&["com.example.Allowed".to_string()], Some(5))
            .unwrap();
        assert_eq!(hidden, vec!["com.example.Hidden".to_string()]);
        let calls = std::fs::read_to_string(&log).unwrap();
        let call: Value = serde_json::from_str(calls.lines().next().unwrap()).unwrap();
        assert_eq!(call["command"], "prepare_for_action");
        assert_eq!(
            call["payload"]["allowedBundleIds"][0],
            "com.example.Allowed"
        );
        assert_eq!(call["payload"]["displayId"], 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 校验 turn-end restore 优先走 helper 传输层，宿主可实现真实 unhide/defocus 生命周期。
    #[test]
    fn computer_use_python_bridge_restore_hidden_apps_uses_helper_transport() {
        let dir = std::env::temp_dir().join(format!(
            "poemai-computer-use-restore-hidden-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let helper = dir.join("helper.py");
        let log = dir.join("calls.jsonl");
        std::fs::write(
            &helper,
            r#"
import json
import pathlib
import sys

command = sys.argv[1] if len(sys.argv) > 1 else ""
payload = {}
if "--payload" in sys.argv:
    payload = json.loads(sys.argv[sys.argv.index("--payload") + 1])
pathlib.Path(__file__).with_name("calls.jsonl").open("a", encoding="utf-8").write(json.dumps({"command": command, "payload": payload}, sort_keys=True) + "\n")
if command == "restore_hidden_apps":
    print(json.dumps({"ok": True, "result": True}))
else:
    print(json.dumps({"ok": False, "error": {"message": "unexpected command"}}))
"#,
        )
        .unwrap();
        let provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "python".into(),
                helper,
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: None,
                user_denied_bundle_ids: Vec::new(),
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });
        provider
            .restore_hidden_apps(&[
                "com.example.Hidden".to_string(),
                "com.example.Other".to_string(),
            ])
            .unwrap();
        let calls = std::fs::read_to_string(&log).unwrap();
        let call: Value = serde_json::from_str(calls.lines().next().unwrap()).unwrap();
        assert_eq!(call["command"], "restore_hidden_apps");
        assert_eq!(
            call["payload"]["bundleIds"],
            serde_json::json!(["com.example.Hidden", "com.example.Other"])
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 校验 Python bridge 在 helper 未提供 auto_unhide_enabled 时对齐旧 hostAdapter 默认 true。
    #[test]
    fn computer_use_python_bridge_auto_unhide_defaults_to_true_and_allows_override() {
        let default_provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "python".into(),
                helper: "helper.py".into(),
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: None,
                user_denied_bundle_ids: Vec::new(),
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });
        assert_eq!(default_provider.auto_unhide_enabled(), Some(true));

        let disabled_provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "python".into(),
                helper: "helper.py".into(),
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: Some(false),
                user_denied_bundle_ids: Vec::new(),
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });
        assert_eq!(disabled_provider.auto_unhide_enabled(), Some(false));
    }

    /// 校验用户拒绝 bundle ids 支持 env 风格的 JSON 数组和逗号分隔列表。
    #[test]
    fn computer_use_user_denied_bundle_ids_parse_json_or_csv() {
        assert_eq!(
            super::parse_string_list(r#"["com.a.App"," com.b.App "]"#),
            vec!["com.a.App".to_string(), "com.b.App".to_string()]
        );
        assert_eq!(
            super::parse_string_list("com.a.App, com.b.App,,"),
            vec!["com.a.App".to_string(), "com.b.App".to_string()]
        );
    }

    /// 校验默认 --computer-use-mcp 入口保持 fail-closed：python/helper 任一缺失都不构造 bridge。
    #[test]
    fn computer_use_python_bridge_config_from_env_requires_python_and_helper() {
        let _lock = computer_use_env_lock().lock().unwrap();
        let _guard = EnvVarGuard::computer_use();

        assert!(super::computer_use_python_bridge_config_from_env().is_none());

        EnvVarGuard::set(super::COMPUTER_USE_PYTHON_ENV, "python3");
        assert!(super::computer_use_python_bridge_config_from_env().is_none());

        EnvVarGuard::remove(super::COMPUTER_USE_PYTHON_ENV);
        EnvVarGuard::set(super::COMPUTER_USE_HELPER_ENV, "runtime/mac_helper.py");
        assert!(super::computer_use_python_bridge_config_from_env().is_none());
    }

    /// 校验显式 env 完整配置会启用 Python bridge，并解析权限/teach/lock 等宿主注入项。
    #[test]
    fn computer_use_python_bridge_config_from_env_parses_full_host_wiring() {
        let _lock = computer_use_env_lock().lock().unwrap();
        let _guard = EnvVarGuard::computer_use();

        EnvVarGuard::set(super::COMPUTER_USE_PYTHON_ENV, "python3");
        EnvVarGuard::set(super::COMPUTER_USE_HELPER_ENV, "runtime/mac_helper.py");
        EnvVarGuard::set(super::COMPUTER_USE_LOCK_PATH_ENV, "computer-use.lock");
        EnvVarGuard::set(super::COMPUTER_USE_HOST_BUNDLE_ID_ENV, "com.poemai.Poem");
        EnvVarGuard::set(super::COMPUTER_USE_AUTO_UNHIDE_ENV, "false");
        EnvVarGuard::set(
            super::COMPUTER_USE_USER_DENIED_BUNDLE_IDS_ENV,
            r#"["com.blocked.One"," com.blocked.Two "]"#,
        );
        EnvVarGuard::set(
            super::COMPUTER_USE_TEACH_STEP_COMMAND_ENV,
            r#"["overlay-helper","step"]"#,
        );
        EnvVarGuard::set(
            super::COMPUTER_USE_TEACH_WORKING_COMMAND_ENV,
            r#"["overlay-helper","working"]"#,
        );
        EnvVarGuard::set(
            super::COMPUTER_USE_PERMISSION_COMMAND_ENV,
            r#"["permission-helper"]"#,
        );

        let config = super::computer_use_python_bridge_config_from_env().unwrap();
        assert_eq!(config.python, std::path::PathBuf::from("python3"));
        assert_eq!(
            config.helper,
            std::path::PathBuf::from("runtime/mac_helper.py")
        );
        assert_eq!(
            config.lock_path,
            Some(std::path::PathBuf::from("computer-use.lock"))
        );
        assert_eq!(config.host_bundle_id.as_deref(), Some("com.poemai.Poem"));
        assert_eq!(config.auto_unhide_enabled, Some(false));
        assert_eq!(
            config.user_denied_bundle_ids,
            vec!["com.blocked.One".to_string(), "com.blocked.Two".to_string()]
        );
        assert_eq!(
            config.teach_step_command,
            Some(vec!["overlay-helper".to_string(), "step".to_string()])
        );
        assert_eq!(
            config.teach_working_command,
            Some(vec!["overlay-helper".to_string(), "working".to_string()])
        );
        assert_eq!(
            config.permission_command,
            Some(vec!["permission-helper".to_string()])
        );
        assert!(config.teach_overlay_enabled());
    }

    /// 校验 Python bridge env status 只审计宿主注入项，不启动 helper 或伪造 runtime。
    #[test]
    fn computer_use_python_bridge_env_status_reports_host_wiring_without_side_effects() {
        let _lock = computer_use_env_lock().lock().unwrap();
        let _guard = EnvVarGuard::computer_use();

        let empty = super::computer_use_python_bridge_env_status();
        assert!(!empty.configured);
        assert_eq!(
            empty.missing_required,
            vec![
                super::COMPUTER_USE_PYTHON_ENV,
                super::COMPUTER_USE_HELPER_ENV
            ]
        );
        assert!(!empty.permission_configured);
        assert!(!empty.teach_step_configured);

        EnvVarGuard::set(super::COMPUTER_USE_PYTHON_ENV, "python3");
        EnvVarGuard::set(super::COMPUTER_USE_HELPER_ENV, "runtime/mac_helper.py");
        EnvVarGuard::set(super::COMPUTER_USE_LOCK_PATH_ENV, "computer-use.lock");
        EnvVarGuard::set(super::COMPUTER_USE_HOST_BUNDLE_ID_ENV, "com.poemai.Poem");
        EnvVarGuard::set(super::COMPUTER_USE_AUTO_UNHIDE_ENV, "true");
        EnvVarGuard::set(
            super::COMPUTER_USE_USER_DENIED_BUNDLE_IDS_ENV,
            "com.blocked.App",
        );
        EnvVarGuard::set(
            super::COMPUTER_USE_PERMISSION_COMMAND_ENV,
            r#"["permission-helper"]"#,
        );
        EnvVarGuard::set(
            super::COMPUTER_USE_TEACH_STEP_COMMAND_ENV,
            r#"["overlay-helper","step"]"#,
        );
        EnvVarGuard::set(
            super::COMPUTER_USE_TEACH_WORKING_COMMAND_ENV,
            r#"["overlay-helper","working"]"#,
        );

        let full = super::computer_use_python_bridge_env_status();
        assert!(full.configured);
        assert!(full.missing_required.is_empty());
        assert!(full.lock_configured);
        assert!(full.host_bundle_id_configured);
        assert!(full.auto_unhide_configured);
        assert!(full.user_denied_bundle_ids_configured);
        assert!(full.permission_configured);
        assert!(full.teach_step_configured);
        assert!(full.teach_working_configured);
    }

    #[test]
    fn computer_use_python_bridge_health_check_fails_closed_for_missing_helper() {
        let provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "definitely-not-invoked-for-missing-helper".into(),
                helper: std::env::temp_dir().join("poem-missing-computer-use-helper.py"),
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: None,
                user_denied_bundle_ids: Vec::new(),
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });

        let health = provider.health_check();
        assert!(!health.ready);
        assert!(!health.helper_is_file);
        assert!(!health.python_invocable);
        assert!(!health.protocol_ready);
        assert!(health.error.unwrap().contains("helper is not a file"));
    }

    /// 校验 bundle-id 判定对齐旧 reverse-DNS-ish 规则。
    #[test]
    fn computer_use_bundle_id_detection_rejects_spaces_and_slashes() {
        assert!(super::looks_like_bundle_id("com.example.App"));
        assert!(!super::looks_like_bundle_id("Chrome"));
        assert!(!super::looks_like_bundle_id("com example.App"));
        assert!(!super::looks_like_bundle_id("com/example/App"));
    }

    /// 校验 deniedApps.ts 中新增/易漏条目的 Rust 分类保持一致。
    #[test]
    fn computer_use_denied_app_tables_cover_legacy_representatives() {
        assert_eq!(
            super::get_default_tier_for_app(
                Some("com.microsoft.edgemac.Beta"),
                "Microsoft Edge Beta"
            ),
            super::ComputerUseAppTier::Full
        );
        assert_eq!(
            super::get_default_tier_for_app(Some("org.mozilla.nightly"), "Firefox Nightly"),
            super::ComputerUseAppTier::Full
        );
        assert_eq!(
            super::get_default_tier_for_app(Some("com.jetbrains.rider"), "Rider"),
            super::ComputerUseAppTier::Click
        );
        assert_eq!(
            super::get_default_tier_for_app(None, "ConEmu"),
            super::ComputerUseAppTier::Click
        );
        assert_eq!(
            super::get_default_tier_for_app(None, "TradeZero"),
            super::ComputerUseAppTier::Read
        );
        assert!(super::is_policy_denied_app(None, "Sony Music"));
    }

    /// 校验 Python bridge helper 未提供 user_denied_bundle_ids 时使用显式配置 fallback。
    #[test]
    fn computer_use_python_bridge_user_denied_bundle_ids_uses_config_fallback() {
        let provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "python".into(),
                helper: "helper.py".into(),
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: None,
                user_denied_bundle_ids: vec!["com.example.Blocked".to_string()],
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });
        assert_eq!(
            provider.user_denied_bundle_ids(),
            vec!["com.example.Blocked".to_string()]
        );
    }

    /// 校验真实 Python bridge 未配置 permission handler 时 fail-closed，不自动授权桌面控制。
    #[test]
    fn computer_use_python_bridge_request_access_requires_permission_command() {
        let provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "python".into(),
                helper: "helper.py".into(),
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: None,
                user_denied_bundle_ids: Vec::new(),
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });
        let request = super::ComputerUseAccessRequest::parsed(
            vec!["Code".to_string()],
            "test".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        let output = provider.request_access(&request);
        assert!(output.is_error);
        assert_eq!(
            output.meta["poemai/computerUseStatus"],
            "feature_unavailable"
        );
        assert_eq!(output.meta["poemai/toolName"], "request_access");

        let teach_request = super::ComputerUseAccessRequest::parsed(
            vec!["Code".to_string()],
            "teach".to_string(),
            super::ComputerUseGrantFlags::default(),
            true,
        );
        let teach_output = provider.request_teach_access(&teach_request);
        assert!(teach_output.is_error);
        assert_eq!(
            teach_output.meta["poemai/computerUseStatus"],
            "feature_unavailable"
        );
        assert_eq!(teach_output.meta["poemai/toolName"], "request_teach_access");
    }

    /// 校验 Python bridge 对齐旧 TS：截图 base64 解码后小于 1024 bytes 时重试一次。
    #[test]
    fn computer_use_python_bridge_retries_implausibly_small_screenshot_once() {
        let dir = std::env::temp_dir().join(format!(
            "poemai-computer-use-shot-retry-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let helper = dir.join("helper.py");
        let count = dir.join("count.txt");
        std::fs::write(
            &helper,
            r#"
import json
import pathlib
import sys

command = sys.argv[1] if len(sys.argv) > 1 else ""
count_path = pathlib.Path(__file__).with_name("count.txt")
count = int(count_path.read_text().strip() or "0") if count_path.exists() else 0
if command == "screenshot":
    count += 1
    count_path.write_text(str(count))
if command == "get_display_size":
    print(json.dumps({"ok": True, "result": {
        "displayId": 7,
        "width": 1680,
        "height": 1050,
        "scaleFactor": 2,
        "originX": 0,
        "originY": 0,
    }}))
    sys.exit(0)
if command != "screenshot":
    print(json.dumps({"ok": False, "error": {"message": "unexpected command"}}))
    sys.exit(0)
base64 = "AA==" if count == 1 else "A" * 1368
print(json.dumps({
    "ok": True,
    "result": {
        "base64": base64,
        "width": 200,
        "height": 100,
        "displayWidth": 1000,
        "displayHeight": 500,
        "originX": 0,
        "originY": 0,
        "displayId": 7,
    },
}))
"#,
        )
        .unwrap();
        let provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "python".into(),
                helper,
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: None,
                user_denied_bundle_ids: Vec::new(),
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });
        let output = provider.perform_action(&ComputerUseAction::Screenshot {
            save_to_disk: false,
        });
        assert!(!output.is_error);
        assert_eq!(std::fs::read_to_string(&count).unwrap().trim(), "2");
        assert_eq!(output.content[0]["data"].as_str().unwrap().len(), 1368);
        assert_eq!(output.meta["poemai/screenshot"]["displayId"], 7);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 校验 Rust 侧复刻旧 TS targetImageSize，避免 API 二次 resize 破坏点击坐标。
    #[test]
    fn computer_use_target_image_size_matches_legacy_vectors() {
        assert_eq!(super::computer_use_target_image_size(800, 600), (800, 600));
        assert_eq!(
            super::computer_use_target_image_size(3360, 2100),
            (1389, 868)
        );
        assert_eq!(
            super::computer_use_target_image_size(2100, 3360),
            (868, 1389)
        );
        assert_eq!(
            super::computer_use_target_image_size(3024, 1964),
            (1372, 891)
        );
    }

    /// 校验 screenshot helper payload 携带旧 TS executor 的 targetWidth/targetHeight/jpegQuality。
    #[test]
    fn computer_use_python_bridge_screenshot_payload_uses_legacy_resize_contract() {
        let dir = std::env::temp_dir().join(format!(
            "poemai-computer-use-shot-payload-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let helper = dir.join("helper.py");
        let log = dir.join("calls.jsonl");
        std::fs::write(
            &helper,
            r#"
import json
import pathlib
import sys

command = sys.argv[1] if len(sys.argv) > 1 else ""
payload = {}
if "--payload" in sys.argv:
    payload = json.loads(sys.argv[sys.argv.index("--payload") + 1])
pathlib.Path(__file__).with_name("calls.jsonl").open("a", encoding="utf-8").write(json.dumps({"command": command, "payload": payload}, sort_keys=True) + "\n")
if command == "get_display_size":
    print(json.dumps({"ok": True, "result": {
        "displayId": 2,
        "width": 1680,
        "height": 1050,
        "scaleFactor": 2,
        "originX": 0,
        "originY": 0,
    }}))
elif command == "screenshot":
    print(json.dumps({"ok": True, "result": {
        "base64": "A" * 1368,
        "width": payload["targetWidth"],
        "height": payload["targetHeight"],
        "displayWidth": 1680,
        "displayHeight": 1050,
        "originX": 0,
        "originY": 0,
        "displayId": 2,
    }}))
else:
    print(json.dumps({"ok": False, "error": {"message": "unexpected command"}}))
"#,
        )
        .unwrap();
        let provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "python".into(),
                helper,
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: None,
                user_denied_bundle_ids: Vec::new(),
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });
        let output = provider.perform_action(&ComputerUseAction::Screenshot { save_to_disk: true });
        assert!(!output.is_error);
        let calls = std::fs::read_to_string(&log).unwrap();
        let calls = calls
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(calls[0]["command"], "get_display_size");
        assert_eq!(calls[1]["command"], "screenshot");
        assert_eq!(calls[1]["payload"]["targetWidth"], 1389);
        assert_eq!(calls[1]["payload"]["targetHeight"], 868);
        assert_eq!(calls[1]["payload"]["jpegQuality"], 0.75);
        assert_eq!(calls[1]["payload"]["saveToDisk"], true);
        assert_eq!(output.meta["poemai/screenshot"]["width"], 1389.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 校验 Python bridge 直接 type 不依赖旧 helper 的 pyautogui.write 处理控制字符。
    #[test]
    fn computer_use_python_bridge_type_direct_splits_return_and_tab() {
        let dir = std::env::temp_dir().join(format!(
            "poemai-computer-use-type-direct-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let helper = dir.join("helper.py");
        let log = dir.join("calls.jsonl");
        std::fs::write(
            &helper,
            r#"
import json
import pathlib
import sys

command = sys.argv[1] if len(sys.argv) > 1 else ""
payload = {}
if "--payload" in sys.argv:
    payload = json.loads(sys.argv[sys.argv.index("--payload") + 1])
pathlib.Path(__file__).with_name("calls.jsonl").open("a", encoding="utf-8").write(json.dumps({"command": command, "payload": payload}, sort_keys=True) + "\n")
print(json.dumps({"ok": True, "result": True}))
"#,
        )
        .unwrap();
        let provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "python".into(),
                helper,
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: None,
                user_denied_bundle_ids: Vec::new(),
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });
        let output = super::ComputerUseDesktopProvider::type_text_with_options(
            &provider,
            "a\n\tb",
            super::ComputerUseTypeOptions {
                via_clipboard: false,
            },
        );
        assert!(!output.is_error);
        let calls = std::fs::read_to_string(&log).unwrap();
        let calls = calls
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[0]["command"], "type");
        assert_eq!(calls[0]["payload"]["text"], "a");
        assert_eq!(calls[1]["command"], "key");
        assert_eq!(calls[1]["payload"]["keySequence"], "return");
        assert_eq!(calls[2]["command"], "key");
        assert_eq!(calls[2]["payload"]["keySequence"], "tab");
        assert_eq!(calls[3]["command"], "type");
        assert_eq!(calls[3]["payload"]["text"], "b");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 校验 Python bridge clipboard type path 自行 save/paste/restore，不依赖 helper viaClipboard。
    #[test]
    fn computer_use_python_bridge_type_clipboard_saves_pastes_and_restores() {
        let dir = std::env::temp_dir().join(format!(
            "poemai-computer-use-type-clipboard-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let helper = dir.join("helper.py");
        let log = dir.join("calls.jsonl");
        std::fs::write(
            &helper,
            r#"
import json
import pathlib
import sys

command = sys.argv[1] if len(sys.argv) > 1 else ""
payload = {}
if "--payload" in sys.argv:
    payload = json.loads(sys.argv[sys.argv.index("--payload") + 1])
pathlib.Path(__file__).with_name("calls.jsonl").open("a", encoding="utf-8").write(json.dumps({"command": command, "payload": payload}, sort_keys=True) + "\n")
if command == "read_clipboard":
    print(json.dumps({"ok": True, "result": "original"}))
else:
    print(json.dumps({"ok": True, "result": True}))
"#,
        )
        .unwrap();
        let provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "python".into(),
                helper,
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: None,
                user_denied_bundle_ids: Vec::new(),
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });
        let output = super::ComputerUseDesktopProvider::type_text_with_options(
            &provider,
            "one\ntwo",
            super::ComputerUseTypeOptions {
                via_clipboard: true,
            },
        );
        assert!(!output.is_error);
        assert_eq!(output.content[0]["text"], "Typed (via clipboard).");
        let calls = std::fs::read_to_string(&log).unwrap();
        let calls = calls
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[0]["command"], "read_clipboard");
        assert_eq!(calls[1]["command"], "write_clipboard");
        assert_eq!(calls[1]["payload"]["text"], "one\ntwo");
        assert_eq!(calls[2]["command"], "key");
        assert_eq!(calls[2]["payload"]["keySequence"], "cmd+v");
        assert_eq!(calls[3]["command"], "write_clipboard");
        assert_eq!(calls[3]["payload"]["text"], "original");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 校验 Python bridge 适配 pyautogui.scroll 的垂直方向：工具 up -> helper 正数。
    #[test]
    fn computer_use_python_bridge_scroll_payload_matches_pyautogui_direction() {
        let dir = std::env::temp_dir().join(format!(
            "poemai-computer-use-scroll-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let helper = dir.join("helper.py");
        let log = dir.join("calls.jsonl");
        std::fs::write(
            &helper,
            r#"
import json
import pathlib
import sys

command = sys.argv[1] if len(sys.argv) > 1 else ""
payload = {}
if "--payload" in sys.argv:
    payload = json.loads(sys.argv[sys.argv.index("--payload") + 1])
pathlib.Path(__file__).with_name("calls.jsonl").open("a", encoding="utf-8").write(json.dumps({"command": command, "payload": payload}, sort_keys=True) + "\n")
print(json.dumps({"ok": True, "result": True}))
"#,
        )
        .unwrap();
        let provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "python".into(),
                helper,
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: None,
                user_denied_bundle_ids: Vec::new(),
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });
        let output = provider.perform_action(&ComputerUseAction::Scroll {
            coordinate: super::ComputerUseCoordinate { x: 10.0, y: 20.0 },
            direction: super::ComputerUseScrollDirection::Up,
            amount: 7,
        });
        assert!(!output.is_error);
        let calls = std::fs::read_to_string(&log).unwrap();
        let call: Value = serde_json::from_str(calls.lines().next().unwrap()).unwrap();
        assert_eq!(call["command"], "scroll");
        assert_eq!(call["payload"]["deltaX"], 0);
        assert_eq!(call["payload"]["deltaY"], 7);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 校验 Python bridge click modifier 对齐旧 TS parseKeyChord，向 helper 传数组而非字符串。
    #[test]
    fn computer_use_python_bridge_click_modifier_payload_is_key_array() {
        let dir = std::env::temp_dir().join(format!(
            "poemai-computer-use-click-modifier-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let helper = dir.join("helper.py");
        let log = dir.join("calls.jsonl");
        std::fs::write(
            &helper,
            r#"
import json
import pathlib
import sys

command = sys.argv[1] if len(sys.argv) > 1 else ""
payload = {}
if "--payload" in sys.argv:
    payload = json.loads(sys.argv[sys.argv.index("--payload") + 1])
pathlib.Path(__file__).with_name("calls.jsonl").open("a", encoding="utf-8").write(json.dumps({"command": command, "payload": payload}, sort_keys=True) + "\n")
print(json.dumps({"ok": True, "result": True}))
"#,
        )
        .unwrap();
        let provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "python".into(),
                helper,
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: None,
                user_denied_bundle_ids: Vec::new(),
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });
        let output = provider.perform_action(&ComputerUseAction::Click {
            button: super::ComputerUseMouseButton::Left,
            count: 1,
            coordinate: super::ComputerUseCoordinate { x: 10.0, y: 20.0 },
            modifiers: Some("cmd+shift".to_string()),
        });
        assert!(!output.is_error);
        let calls = std::fs::read_to_string(&log).unwrap();
        let call: Value = serde_json::from_str(calls.lines().next().unwrap()).unwrap();
        assert_eq!(call["command"], "click");
        assert_eq!(
            call["payload"]["modifiers"],
            serde_json::json!(["cmd", "shift"])
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 校验 zoom helper payload 使用选区逻辑尺寸按旧 TS executor 计算目标输出尺寸。
    #[test]
    fn computer_use_python_bridge_zoom_payload_uses_region_resize_contract() {
        let dir = std::env::temp_dir().join(format!(
            "poemai-computer-use-zoom-payload-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let helper = dir.join("helper.py");
        let log = dir.join("calls.jsonl");
        std::fs::write(
            &helper,
            r#"
import json
import pathlib
import sys

command = sys.argv[1] if len(sys.argv) > 1 else ""
payload = {}
if "--payload" in sys.argv:
    payload = json.loads(sys.argv[sys.argv.index("--payload") + 1])
pathlib.Path(__file__).with_name("calls.jsonl").open("a", encoding="utf-8").write(json.dumps({"command": command, "payload": payload}, sort_keys=True) + "\n")
if command == "get_display_size":
    print(json.dumps({"ok": True, "result": {
        "displayId": 2,
        "width": 1680,
        "height": 1050,
        "scaleFactor": 2,
        "originX": 0,
        "originY": 0,
    }}))
elif command == "zoom":
    print(json.dumps({"ok": True, "result": {
        "base64": "A" * 1368,
        "width": payload["targetWidth"],
        "height": payload["targetHeight"],
        "displayWidth": 1680,
        "displayHeight": 1050,
        "originX": 0,
        "originY": 0,
        "displayId": 2,
    }}))
else:
    print(json.dumps({"ok": False, "error": {"message": "unexpected command"}}))
"#,
        )
        .unwrap();
        let provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "python".into(),
                helper,
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: None,
                user_denied_bundle_ids: Vec::new(),
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });
        let output = provider.perform_action(&ComputerUseAction::Zoom {
            region: [10, 20, 410, 220],
            save_to_disk: false,
        });
        assert!(!output.is_error);
        let calls = std::fs::read_to_string(&log).unwrap();
        let calls = calls
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(calls[0]["command"], "get_display_size");
        assert_eq!(calls[1]["command"], "zoom");
        assert_eq!(calls[1]["payload"]["x"], 10.0);
        assert_eq!(calls[1]["payload"]["y"], 20.0);
        assert_eq!(calls[1]["payload"]["width"], 400.0);
        assert_eq!(calls[1]["payload"]["height"], 200.0);
        assert_eq!(calls[1]["payload"]["targetWidth"], 800);
        assert_eq!(calls[1]["payload"]["targetHeight"], 400);
        assert_eq!(calls[1]["payload"]["jpegQuality"], 0.75);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 校验 Python bridge 的真实 helper 传输层接入 resolve_prepare_capture payload 和结果解析。
    #[test]
    fn computer_use_python_bridge_resolve_prepare_capture_uses_helper_transport() {
        let dir = std::env::temp_dir().join(format!(
            "poemai-computer-use-resolve-capture-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let helper = dir.join("helper.py");
        let payload_path = dir.join("payload.json");
        std::fs::write(
            &helper,
            r#"
import json
import pathlib
import sys

command = sys.argv[1] if len(sys.argv) > 1 else ""
payload = {}
if "--payload" in sys.argv:
    payload = json.loads(sys.argv[sys.argv.index("--payload") + 1])
pathlib.Path(__file__).with_name("payload.json").write_text(json.dumps({"command": command, "payload": payload}, sort_keys=True))
pathlib.Path(__file__).with_name("calls.jsonl").open("a", encoding="utf-8").write(json.dumps({"command": command, "payload": payload}, sort_keys=True) + "\n")
if command == "get_display_size":
    print(json.dumps({"ok": True, "result": {
        "displayId": 2,
        "width": 1680,
        "height": 1050,
        "scaleFactor": 2,
        "originX": 0,
        "originY": 0,
    }}))
    sys.exit(0)
if command != "resolve_prepare_capture":
    print(json.dumps({"ok": False, "error": {"message": "unexpected command"}}))
    sys.exit(0)
print(json.dumps({
    "ok": True,
    "result": {
        "base64": "A" * 1368,
        "width": 200,
        "height": 100,
        "displayWidth": 1000,
        "displayHeight": 500,
        "originX": 10,
        "originY": 20,
        "displayId": 9,
        "resolvedDisplayId": 9,
        "hidden": ["com.example.Hidden"],
    },
}))
"#,
        )
        .unwrap();
        let provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "python".into(),
                helper,
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: None,
                user_denied_bundle_ids: Vec::new(),
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });
        let result = provider
            .resolve_prepare_capture(&["com.example.App".to_string()], Some(2), true, true, false)
            .unwrap()
            .unwrap();
        assert_eq!(result.hidden, vec!["com.example.Hidden".to_string()]);
        assert_eq!(result.resolved_display_id, Some(9));
        assert!(result.auto_resolved);
        assert_eq!(
            result.output.content[0]["data"].as_str().unwrap().len(),
            1368
        );
        assert_eq!(result.output.meta["poemai/screenshot"]["originX"], 10.0);
        let payload: Value =
            serde_json::from_str(&std::fs::read_to_string(&payload_path).unwrap()).unwrap();
        assert_eq!(payload["command"], "resolve_prepare_capture");
        assert_eq!(payload["payload"]["allowedBundleIds"][0], "com.example.App");
        assert_eq!(payload["payload"]["preferredDisplayId"], 2);
        assert_eq!(payload["payload"]["autoResolve"], true);
        assert_eq!(payload["payload"]["doHide"], true);
        assert_eq!(payload["payload"]["saveToDisk"], false);
        assert_eq!(payload["payload"]["targetWidth"], 1389);
        assert_eq!(payload["payload"]["targetHeight"], 868);
        assert_eq!(payload["payload"]["jpegQuality"], 0.75);
        let calls = std::fs::read_to_string(dir.join("calls.jsonl")).unwrap();
        let calls = calls
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(calls[0]["command"], "get_display_size");
        assert_eq!(calls[1]["command"], "resolve_prepare_capture");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 校验 denied-only response 不会回退成自动授权。
    #[test]
    fn computer_use_permission_denied_response_does_not_grant_requested_apps() {
        let request = super::ComputerUseAccessRequest::parsed(
            vec!["com.example.App".to_string()],
            "test".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        let output = super::permission_response_output(
            &request,
            &serde_json::json!({
                "granted": [],
                "denied": [{"bundleId": "com.example.App", "reason": "user_denied"}],
                "flags": {}
            }),
        );
        let mut state = ComputerUseSessionState::default();
        assert!(super::merge_access_output_into_state(
            &mut state, &request, &output
        ));
        assert!(state.allowed_apps.is_empty());
    }

    /// 校验默认 permission 脚本解析：env 覆盖优先，其次 exe/scripts、exe、cwd/scripts；只返回存在的文件。
    #[test]
    fn resolve_permission_script_checks_candidates_in_order() {
        let base = std::env::temp_dir().join(format!(
            "poem-perm-script-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let exe_dir = base.join("exe");
        let cwd = base.join("cwd");
        std::fs::create_dir_all(exe_dir.join("scripts")).unwrap();
        std::fs::create_dir_all(cwd.join("scripts")).unwrap();
        let env_script = base.join("env.ps1");
        let exe_scripts = exe_dir.join("scripts").join("computer-use-permission.ps1");
        let exe_flat = exe_dir.join("computer-use-permission.ps1");
        let cwd_scripts = cwd.join("scripts").join("computer-use-permission.ps1");

        // Nothing exists yet.
        assert_eq!(
            super::resolve_permission_script(None, Some(&exe_dir), Some(&cwd)),
            None
        );

        // cwd/scripts is the last candidate.
        std::fs::write(&cwd_scripts, "x").unwrap();
        assert_eq!(
            super::resolve_permission_script(None, Some(&exe_dir), Some(&cwd)),
            Some(cwd_scripts.clone())
        );

        // exe_dir flat beats cwd/scripts.
        std::fs::write(&exe_flat, "x").unwrap();
        assert_eq!(
            super::resolve_permission_script(None, Some(&exe_dir), Some(&cwd)),
            Some(exe_flat.clone())
        );

        // exe_dir/scripts beats exe_dir flat.
        std::fs::write(&exe_scripts, "x").unwrap();
        assert_eq!(
            super::resolve_permission_script(None, Some(&exe_dir), Some(&cwd)),
            Some(exe_scripts.clone())
        );

        // A missing env override falls through to the candidates.
        assert_eq!(
            super::resolve_permission_script(
                Some(env_script.clone().into_os_string()),
                Some(&exe_dir),
                Some(&cwd)
            ),
            Some(exe_scripts.clone())
        );

        // An existing env override wins over every candidate.
        std::fs::write(&env_script, "x").unwrap();
        assert_eq!(
            super::resolve_permission_script(
                Some(env_script.clone().into_os_string()),
                Some(&exe_dir),
                Some(&cwd)
            ),
            Some(env_script.clone())
        );

        // Missing directories are fine.
        assert_eq!(super::resolve_permission_script(None, None, None), None);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 校验 cua permission 计划：显式命令永远优先；显式变量存在但无效时不回退到默认脚本。
    #[test]
    fn cua_permission_plan_explicit_command_always_wins() {
        let script = std::path::Path::new("C:/x/computer-use-permission.ps1");
        let explicit = vec!["my-helper".to_string()];
        assert_eq!(
            super::resolve_cua_permission_command(Some(explicit.clone()), true, Some(script)),
            Some((explicit, "env-command"))
        );
        assert_eq!(
            super::resolve_cua_permission_command(None, true, Some(script)),
            None
        );
        assert_eq!(super::resolve_cua_permission_command(None, false, None), None);
    }

    /// 校验 cua 后端在无显式命令且脚本存在时得到默认 powershell 命令。
    #[test]
    fn cua_permission_plan_defaults_to_powershell_script() {
        let script = std::path::Path::new("C:/x/scripts/computer-use-permission.ps1");
        let (command, source) =
            super::resolve_cua_permission_command(None, false, Some(script)).unwrap();
        assert_eq!(source, "default-script");
        assert_eq!(
            command,
            vec![
                "powershell.exe".to_string(),
                "-NoProfile".to_string(),
                "-ExecutionPolicy".to_string(),
                "Bypass".to_string(),
                "-File".to_string(),
                script.to_string_lossy().into_owned(),
            ]
        );
    }

    /// 校验 Python bridge 配置不会因默认脚本而获得 permission_command（仅读取显式变量）。
    #[test]
    fn python_bridge_config_does_not_inherit_default_permission_script() {
        let _lock = computer_use_env_lock().lock().unwrap();
        let _guard = EnvVarGuard::computer_use();
        EnvVarGuard::set(super::COMPUTER_USE_PYTHON_ENV, "python3");
        EnvVarGuard::set(super::COMPUTER_USE_HELPER_ENV, "runtime/mac_helper.py");
        let config = super::computer_use_python_bridge_config_from_env().unwrap();
        assert_eq!(config.permission_command, None);
    }

    /// 校验 permission response 只能授予本次请求过的 app；未请求的 bundleId 进入 denied/not_requested 且不进入 allowed_apps。
    #[test]
    fn computer_use_permission_response_rejects_unrequested_grants() {
        let request = super::ComputerUseAccessRequest::parsed(
            vec!["com.example.Requested".to_string()],
            "test".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        let output = super::permission_response_output(
            &request,
            &serde_json::json!({
                "granted": [
                    {"bundleId": "com.example.Unrequested", "displayName": "Unrequested", "tier": "full"},
                    {"bundleId": "com.example.Requested", "displayName": "Requested", "tier": "full"}
                ],
                "denied": [],
                "flags": {}
            }),
        );
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(value["granted"].as_array().unwrap().len(), 1);
        assert_eq!(value["granted"][0]["bundleId"], "com.example.Requested");
        assert!(value["denied"].as_array().unwrap().iter().any(|denied| {
            denied["bundleId"] == "com.example.Unrequested" && denied["reason"] == "not_requested"
        }));

        let mut state = ComputerUseSessionState::default();
        assert!(super::merge_access_output_into_state(
            &mut state, &request, &output
        ));
        assert_eq!(state.allowed_apps.len(), 1);
        assert_eq!(state.allowed_apps[0].bundle_id, "com.example.Requested");
    }

    /// 校验 bundleId 比较大小写不敏感，且 resolved 形式的 bundleId 也能匹配请求。
    #[test]
    fn computer_use_permission_response_matches_requested_apps_case_insensitively_and_resolved() {
        let mut request = super::ComputerUseAccessRequest::parsed(
            vec!["com.microsoft.VSCode".to_string()],
            "test".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        request
            .apps_for_dialog
            .push(super::ComputerUseResolvedAppRequest {
                requested_name: "Code".to_string(),
                resolved: Some(super::ComputerUseInstalledApp {
                    display_name: "Visual Studio Code".to_string(),
                    bundle_id: "com.microsoft.VSCode.Resolved".to_string(),
                    path: None,
                    icon_data_url: None,
                }),
                is_sentinel: false,
                already_granted: false,
                proposed_tier: "click".to_string(),
            });
        let output = super::permission_response_output(
            &request,
            &serde_json::json!({
                "granted": [
                    {"bundleId": "COM.MICROSOFT.VSCODE", "displayName": "Code", "tier": "click"},
                    {"bundleId": "com.microsoft.vscode.resolved", "displayName": "Code", "tier": "click"}
                ],
                "denied": [],
                "flags": {}
            }),
        );
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(value["granted"].as_array().unwrap().len(), 2);
        assert!(value["denied"].as_array().unwrap().is_empty());
    }

    /// 校验 skip_dialog_grants 中已持有的 grant 仍被重新输出，不受请求列表限制。
    #[test]
    fn computer_use_permission_response_still_reemits_skip_dialog_grants() {
        let mut request = super::ComputerUseAccessRequest::parsed(
            vec!["com.example.Other".to_string()],
            "test".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        request.skip_dialog_grants.push(ComputerUseAppGrant {
            display_name: "Held".to_string(),
            bundle_id: "com.example.Held".to_string(),
            tier: "full".to_string(),
        });
        let output = super::permission_response_output(
            &request,
            &serde_json::json!({"granted": [], "denied": [], "flags": {}}),
        );
        let value: Value =
            serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(value["granted"][0]["bundleId"], "com.example.Held");
        assert_eq!(value["granted"][0]["tier"], "full");
    }

    /// 校验非对象/空/畸形 permission response 不会授予任何 app，包括真实脚本的 deny 形状。
    #[test]
    fn computer_use_permission_response_malformed_or_deny_grants_nothing() {
        let request = super::ComputerUseAccessRequest::parsed(
            vec!["x".to_string(), "com.example.App".to_string()],
            "test".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        let responses = vec![
            serde_json::json!({}),
            serde_json::Value::Null,
            serde_json::json!("com.example.App"),
            serde_json::json!(["com.example.App"]),
            serde_json::json!({"granted": []}),
            serde_json::json!({
                "granted": [],
                "denied": [{"bundleId": "x", "displayName": "X", "reason": "dry_run"}],
                "flags": {"clipboard_read": false, "clipboard_write": false, "system_key_combos": false},
                "userConsented": false,
                "teachModeActive": false
            }),
        ];
        for response in responses {
            let output = super::permission_response_output(&request, &response);
            let mut state = ComputerUseSessionState::default();
            let _ = super::merge_access_output_into_state(&mut state, &request, &output);
            assert!(state.allowed_apps.is_empty(), "granted for {response}");
            let value: Value =
                serde_json::from_str(output.content[0]["text"].as_str().unwrap()).unwrap();
            assert!(value["granted"].as_array().unwrap().is_empty());
        }
    }

    /// 校验标准 AppGrant 输出能合并，同时保留 string granted 的兼容解析。
    #[test]
    fn computer_use_access_merge_accepts_standard_grants_and_legacy_strings() {
        let request = super::ComputerUseAccessRequest::parsed(
            vec![
                "com.example.Auto".to_string(),
                "com.spotify.client".to_string(),
                "com.google.Chrome".to_string(),
            ],
            "test".to_string(),
            super::ComputerUseGrantFlags::default(),
            false,
        );
        let output = ComputerUseToolCallOutput::text(
            serde_json::json!({
                "granted": [{
                    "bundleId": "com.example.Auto",
                    "displayName": "Auto",
                    "tier": "full"
                }],
                "denied": [],
                "grantFlags": {}
            })
            .to_string(),
        );
        let mut state = ComputerUseSessionState::default();
        assert!(super::merge_access_output_into_state(
            &mut state, &request, &output
        ));
        assert_eq!(state.allowed_apps[0].bundle_id, "com.example.Auto");
        assert!(
            !state
                .allowed_apps
                .iter()
                .any(|grant| grant.bundle_id == "com.spotify.client")
        );

        let legacy_output = ComputerUseToolCallOutput::text(
            serde_json::json!({
                "granted": ["com.google.Chrome"],
                "denied": [],
                "grantFlags": {}
            })
            .to_string(),
        );
        assert!(super::merge_access_output_into_state(
            &mut state,
            &request,
            &legacy_output
        ));
        assert!(
            state
                .allowed_apps
                .iter()
                .any(|grant| grant.bundle_id == "com.google.Chrome" && grant.tier == "full")
        );
    }

    /// 校验 Python bridge provider 的全局 lock 文件能跨 provider 实例互斥并在 drop 时释放。
    #[test]
    fn computer_use_python_bridge_provider_uses_global_lock_file() {
        let lock_path = std::env::temp_dir().join(format!(
            "poemai-computer-use-test-{}.lock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&lock_path);
        let config = super::ComputerUsePythonBridgeConfig {
            python: "python".into(),
            helper: "helper.py".into(),
            lock_path: Some(lock_path.clone()),
            host_bundle_id: None,
            auto_unhide_enabled: None,
            user_denied_bundle_ids: Vec::new(),
            teach_step_command: None,
            teach_working_command: None,
            permission_command: None,
        };
        let first = super::ComputerUsePythonBridgeProvider::new(config.clone());
        assert_eq!(
            first.cu_lock_state(),
            Some(ComputerUseLockState {
                holder: None,
                is_self: false
            })
        );
        first.acquire_cu_lock().unwrap();
        assert!(matches!(
            first.cu_lock_state(),
            Some(ComputerUseLockState { is_self: true, .. })
        ));

        let second = super::ComputerUsePythonBridgeProvider::new(config);
        assert!(matches!(
            second.cu_lock_state(),
            Some(ComputerUseLockState {
                holder: Some(_),
                is_self: false
            })
        ));
        assert!(second.acquire_cu_lock().is_err());
        drop(first);
        assert_eq!(
            second.cu_lock_state(),
            Some(ComputerUseLockState {
                holder: None,
                is_self: false
            })
        );
        let _ = std::fs::remove_file(lock_path);
    }

    #[test]
    fn computer_use_python_bridge_rotates_process_cancellation_for_next_request() {
        let provider =
            super::ComputerUsePythonBridgeProvider::new(super::ComputerUsePythonBridgeConfig {
                python: "python".into(),
                helper: "helper.py".into(),
                lock_path: None,
                host_bundle_id: None,
                auto_unhide_enabled: None,
                user_denied_bundle_ids: Vec::new(),
                teach_step_command: None,
                teach_working_command: None,
                permission_command: None,
            });
        let previous = provider.current_process_cancellation();

        provider.cancel_pending_processes();

        assert!(previous.is_cancelled());
        assert!(provider.current_process_cancellation().is_cancelled());
        provider.begin_tool_request();
        assert!(!provider.current_process_cancellation().is_cancelled());
    }

    #[test]
    fn computer_use_process_probe_recognizes_live_and_missing_processes() {
        assert!(super::is_process_running(std::process::id()));
        assert!(!super::is_process_running(u32::MAX));
    }

    /// 校验 Python bridge lock 可显式 release，并能回收 pid 不存在的 stale lock。
    #[test]
    fn computer_use_python_bridge_provider_releases_and_recovers_stale_lock() {
        let lock_path = std::env::temp_dir().join(format!(
            "poemai-computer-use-stale-test-{}.lock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&lock_path);
        let config = super::ComputerUsePythonBridgeConfig {
            python: "python".into(),
            helper: "helper.py".into(),
            lock_path: Some(lock_path.clone()),
            host_bundle_id: None,
            auto_unhide_enabled: None,
            user_denied_bundle_ids: Vec::new(),
            teach_step_command: None,
            teach_working_command: None,
            permission_command: None,
        };
        let provider = super::ComputerUsePythonBridgeProvider::new(config.clone());
        provider.acquire_cu_lock().unwrap();
        provider.release_cu_lock().unwrap();
        assert_eq!(
            provider.cu_lock_state(),
            Some(ComputerUseLockState {
                holder: None,
                is_self: false
            })
        );

        std::fs::write(
            &lock_path,
            serde_json::json!({
                "sessionId": "stale-session",
                "pid": 0,
                "acquiredAt": 1
            })
            .to_string(),
        )
        .unwrap();
        let recovering = super::ComputerUsePythonBridgeProvider::new(config);
        assert_eq!(
            recovering.cu_lock_state(),
            Some(ComputerUseLockState {
                holder: None,
                is_self: false
            })
        );
        recovering.acquire_cu_lock().unwrap();
        assert!(matches!(
            recovering.cu_lock_state(),
            Some(ComputerUseLockState { is_self: true, .. })
        ));
        let _ = std::fs::remove_file(lock_path);
    }

    fn jpeg_base64_for_color(color: [u8; 3]) -> String {
        let image = image::RgbImage::from_pixel(20, 20, image::Rgb(color));
        let mut encoded = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut encoded),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        base64::engine::general_purpose::STANDARD.encode(encoded)
    }
}

#[cfg(test)]
mod builtin_server_tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    /// 清空并恢复本模块涉及的环境变量；调用方必须先持有 `env_lock`。
    struct BuiltinEnvGuard {
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl BuiltinEnvGuard {
        fn new(keys: &[&'static str]) -> Self {
            let saved = keys
                .iter()
                .map(|key| (*key, std::env::var_os(key)))
                .collect::<Vec<_>>();
            for key in keys {
                unsafe { std::env::remove_var(key) };
            }
            Self { saved }
        }

        fn set(&self, key: &'static str, value: &str) {
            unsafe { std::env::set_var(key, value) };
        }
    }

    impl Drop for BuiltinEnvGuard {
        fn drop(&mut self) {
            for (key, value) in &self.saved {
                match value {
                    Some(value) => unsafe { std::env::set_var(key, value) },
                    None => unsafe { std::env::remove_var(key) },
                }
            }
        }
    }

    const ALLOWLIST_KEYS: &[&str] = &[
        crate::computer_use_cua::CUA_DRIVER_EXE_ENV,
        COMPUTER_USE_PYTHON_ENV,
        COMPUTER_USE_HELPER_ENV,
        COMPUTER_USE_PERMISSION_COMMAND_ENV,
        COMPUTER_USE_PERMISSION_SCRIPT_ENV,
        COMPUTER_USE_LOCK_PATH_ENV,
        COMPUTER_USE_HOST_BUNDLE_ID_ENV,
    ];


    const ISOLATION_TEST_KEYS: &[&str] = &[
        crate::computer_use_cua::CUA_DRIVER_EXE_ENV,
        COMPUTER_USE_PYTHON_ENV,
        COMPUTER_USE_HELPER_ENV,
        COMPUTER_USE_PERMISSION_COMMAND_ENV,
        COMPUTER_USE_PERMISSION_SCRIPT_ENV,
        COMPUTER_USE_LOCK_PATH_ENV,
        COMPUTER_USE_HOST_BUNDLE_ID_ENV,
        COMPUTER_USE_ISOLATION_ENV,
        COMPUTER_USE_VIRTUAL_SCREEN_ENV,
        COMPUTER_USE_ALLOW_DESKTOP_SCOPE_ENV,
        "ANTHROPIC_API_KEY",
    ];

    #[test]
    fn virtual_screen_enabled_table() {
        // (isolation, explicit env value, expected)
        let cases: &[(&str, Option<&str>, bool)] = &[
            ("hidden-desktop", None, true),
            ("hidden-desktop", Some("1"), true),
            ("hidden-desktop", Some("0"), false),
            ("hidden-desktop", Some(" 0 "), false),
            ("hidden-desktop", Some("true"), true),
            ("window", None, true),
            ("window", Some(""), true),
            ("window", Some("1"), true),
            ("window", Some("0"), false),
            ("bogus", None, false),
            ("bogus", Some("1"), true),
        ];
        for (isolation, explicit, expected) in cases {
            assert_eq!(
                virtual_screen_enabled(isolation, *explicit),
                *expected,
                "isolation={isolation} explicit={explicit:?}"
            );
        }
    }

    #[test]
    fn hidden_desktop_backend_applies_the_screenshot_mode_setting() {
        // `CuaDriverBackend::with_transport` does not read the env, so the hidden-desktop
        // constructor must apply the "text only" setting itself (it once returned images in text mode).
        let source = include_str!("computer_use.rs");
        let start = source.find("fn hidden_desktop_cua_provider_with_desktop(").expect("constructor");
        let body = &source[start..start + 1800];
        assert!(body.contains("with_screenshot_mode(crate::computer_use_cua::screenshot_mode_from_env())"));
    }

    #[test]
    fn initialize_tells_the_model_how_to_use_it_and_what_not_to_attempt() {
        let response = handle_computer_use_mcp_json_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
        )
        .unwrap()
        .unwrap();
        let text = response.result.unwrap()["instructions"].as_str().unwrap().to_string();
        for needle in [
            "request_access", "open_application", "screenshot", "left_click", "type",
            "private hidden desktop", "Calculator", "Settings > Computer Use", "do not retry",
        ] {
            assert!(text.contains(needle), "instructions must mention `{needle}`");
        }
        // Honest about the limits, so the model does not promise what the hidden desktop cannot do.
        assert!(text.contains("Shift/Ctrl/Alt+click") && text.contains("Ctrl+A"));
    }

    #[test]
    fn cua_backend_label_reflects_isolation_env() {
        let _lock = env_lock().lock().unwrap();
        let guard = BuiltinEnvGuard::new(ISOLATION_TEST_KEYS);
        assert_eq!(cua_backend_label_from_env(), "cua-driver(window)");
        guard.set(COMPUTER_USE_ISOLATION_ENV, "hidden-desktop");
        assert_eq!(cua_backend_label_from_env(), "cua-driver(hidden-desktop)");
        guard.set(COMPUTER_USE_ISOLATION_ENV, "window");
        assert_eq!(cua_backend_label_from_env(), "cua-driver(window)");
        guard.set(COMPUTER_USE_ISOLATION_ENV, "bogus");
        assert_eq!(cua_backend_label_from_env(), "cua-driver(invalid-isolation)");
    }
}

#[cfg(test)]
mod screenshot_mode_tool_tests {
    use super::*;

    fn caps(image_disabled: bool) -> ComputerUseRuntimeCapabilities {
        ComputerUseRuntimeCapabilities {
            desktop_provider: true,
            screenshot_image_disabled: image_disabled,
            ..Default::default()
        }
    }

    fn names(tools: &[Value]) -> Vec<String> {
        tools
            .iter()
            .filter_map(|tool| tool["name"].as_str().map(str::to_string))
            .collect()
    }

    fn screenshot_description(tools: &[Value]) -> String {
        tools
            .iter()
            .find(|tool| tool["name"] == "screenshot")
            .and_then(|tool| tool["description"].as_str())
            .unwrap_or_default()
            .to_string()
    }

    #[test]
    fn text_only_mode_hides_zoom_and_explains_the_text_result() {
        // Windows reports permissions as unknown until the host answers; lift them like the runtime does.
        let mut with_image = caps(false);
        with_image.os_permissions = ComputerUseOsPermissions {
            accessibility: ComputerUseOsPermissionState::Granted,
            screen_recording: ComputerUseOsPermissionState::Granted,
        };
        let mut text_only = caps(true);
        text_only.os_permissions = with_image.os_permissions;

        let image_tools = computer_use_tools(&with_image);
        assert!(names(&image_tools).contains(&"zoom".to_string()));
        assert!(!screenshot_description(&image_tools).contains("NO image"));

        let text_tools = computer_use_tools(&text_only);
        assert!(!names(&text_tools).contains(&"zoom".to_string()));
        assert!(names(&text_tools).contains(&"screenshot".to_string()));
        assert!(screenshot_description(&text_tools).contains("NO image"));
    }
}

#[cfg(test)]
mod resolve_requested_app_tests {
    use super::*;

    fn app(name: &str, bundle: &str) -> ComputerUseInstalledApp {
        ComputerUseInstalledApp {
            display_name: name.to_string(),
            bundle_id: bundle.to_string(),
            path: None,
            icon_data_url: None,
        }
    }

    fn installed() -> Vec<ComputerUseInstalledApp> {
        vec![
            app("Notepad.exe", "Notepad.exe"),
            app("Windows 记事本", "Microsoft.WindowsNotepad_8wekyb3d8bbwe"),
            app("Windows 计算器", "Microsoft.WindowsCalculator_8wekyb3d8bbwe"),
        ]
    }

    #[test]
    fn a_plain_name_finds_the_running_executable_and_the_packaged_app() {
        let found = resolve_requested_app("Notepad", &installed()).expect("notepad");
        assert_eq!(found.display_name, "Notepad.exe");
        let only_packaged = &installed()[1..];
        let found = resolve_requested_app("notepad", only_packaged).expect("packaged notepad");
        assert_eq!(found.bundle_id, "Microsoft.WindowsNotepad_8wekyb3d8bbwe");
        let found = resolve_requested_app("calculator", only_packaged).expect("packaged calculator");
        assert_eq!(found.display_name, "Windows 计算器");
    }

    #[test]
    fn exact_names_and_bundle_ids_still_win() {
        let found = resolve_requested_app("Windows 记事本", &installed()).expect("exact");
        assert_eq!(found.bundle_id, "Microsoft.WindowsNotepad_8wekyb3d8bbwe");
        let found = resolve_requested_app("Notepad.exe", &installed()).expect("exe");
        assert_eq!(found.display_name, "Notepad.exe");
    }

    #[test]
    fn substrings_and_unknown_apps_do_not_match() {
        assert!(resolve_requested_app("Note", &installed()).is_none());
        assert!(resolve_requested_app("pad", &installed()).is_none());
        assert!(resolve_requested_app("Photoshop", &installed()).is_none());
        assert!(resolve_requested_app("", &installed()).is_none());
    }

    #[test]
    fn packaged_app_name_needs_a_publisher_suffix() {
        assert_eq!(packaged_app_name("Microsoft.WindowsNotepad_8wekyb3d8bbwe").as_deref(), Some("notepad"));
        assert_eq!(packaged_app_name("Contoso.Widget_abc").as_deref(), Some("widget"));
        assert_eq!(packaged_app_name("Notepad.exe"), None);
    }
}

#[cfg(test)]
mod open_url_tests {
    use super::validate_open_url;

    #[test]
    fn accepts_plain_http_and_https() {
        assert_eq!(
            validate_open_url(" https://www.douyin.com/search/%E4%B8%89%E8%A7%92%E6%B4%B2 ").unwrap(),
            "https://www.douyin.com/search/%E4%B8%89%E8%A7%92%E6%B4%B2"
        );
        assert!(validate_open_url("HTTP://example.com").is_ok());
    }

    #[test]
    fn rejects_flags_paths_schemes_and_unsafe_characters() {
        for bad in [
            "--remote-debugging-port=9222",
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "chrome://settings",
            r"C:\Windows\notepad.exe",
            "https://a.com/x y",
            "https://a.com/\"--flag",
            "https://a.com/\n",
            "",
        ] {
            assert!(validate_open_url(bad).is_err(), "{bad:?}");
        }
        assert!(validate_open_url(&format!("https://a.com/{}", "a".repeat(3000))).is_err());
    }
}
