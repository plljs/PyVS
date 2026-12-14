//! IDE MCP 工具调用辅助。
//!
//! 旧 TS `useDiffInIDE.ts` 通过连接名为 `ide` 的 MCP client 调用 `openDiff`
//! 和 `close_tab`。本模块只固化协议形态和结果解析，真实 client 选择与生命周期
//! 仍由 CLI/运行时层负责。

use crate::{
    McpConfig, McpConfigTransport, McpJsonRpcId, McpJsonRpcWireRequest, McpJsonRpcWireResponse,
    McpServerInstance, McpServerManager,
};
use poem_i18n::{t, t_with_params};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

/// 旧 TS 中 IDE MCP client 的固定连接名。
pub const IDE_MCP_SERVER_NAME: &str = "ide";
/// IDE extension 暴露的打开 diff 工具名。
pub const IDE_OPEN_DIFF_TOOL_NAME: &str = "openDiff";
/// IDE extension 暴露的关闭单个 diff tab 工具名。
pub const IDE_CLOSE_TAB_TOOL_NAME: &str = "close_tab";

/// 已连接 IDE MCP client 的摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectedIdeClientSummary {
    /// MCP server 名称；旧实现要求为 `ide`。
    pub server_name: String,
    /// 用户可见 IDE 名称。
    pub display_name: String,
    /// 是否已经发现 `openDiff` 工具。
    pub has_open_diff_tool: bool,
    /// 是否已经发现 `close_tab` 工具。
    pub has_close_tab_tool: bool,
}

/// IDE lockfile 内容。
///
/// 对齐旧 TS `readIdeLockfile` 的返回结构；只表示 lockfile 静态信息，不代表
/// 该 IDE extension 当前可连接。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdeLockfileInfo {
    /// IDE workspace folders。
    pub workspace_folders: Vec<String>,
    /// lockfile 文件名中的端口。
    pub port: u16,
    /// IDE 进程 PID。
    pub pid: Option<u32>,
    /// lockfile 中声明的 IDE 名称。
    pub ide_name: Option<String>,
    /// 是否使用 WebSocket transport。
    pub use_websocket: bool,
    /// IDE extension 是否运行在 Windows。
    pub running_in_windows: bool,
    /// IDE extension auth token。
    pub auth_token: Option<String>,
}

/// 已检测到的 IDE extension 信息。
///
/// 对齐旧 TS `DetectedIDEInfo` 的稳定字段；`is_valid` 表示 workspace/端口校验结果，
/// 不表示 MCP tools 已完成初始化。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedIdeInfo {
    /// 用户可见 IDE 名称。
    pub name: String,
    /// IDE MCP endpoint URL。
    pub url: String,
    /// IDE workspace folders。
    pub workspace_folders: Vec<String>,
    /// IDE extension 端口。
    pub port: u16,
    /// 当前 workspace 是否匹配。
    pub is_valid: bool,
    /// IDE extension auth token。
    pub auth_token: Option<String>,
    /// IDE extension 是否运行在 Windows。
    pub ide_running_in_windows: bool,
}

/// IDE lockfile 清理判定输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdeLockfileCleanupState<'a> {
    /// lockfile 读取或解析失败。
    Unreadable,
    /// lockfile 已成功解析。
    Parsed {
        /// 解析出的 lockfile 信息。
        info: &'a IdeLockfileInfo,
        /// PID 存在时，该进程当前是否存活。
        process_running: Option<bool>,
        /// 需要检查端口时，IDE endpoint 当前是否响应。
        connection_responding: Option<bool>,
    },
}

/// 当前 CLI 所在平台，用于复刻旧 TS `detectIDEs` 的 workspace 匹配分支。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdeWorkspacePlatform {
    /// Windows 终端。
    Windows,
    /// WSL 终端。
    Wsl,
    /// 其他 Unix-like 终端。
    Other,
}

/// WSL 下枚举 `/mnt/c/Users` 时看到的 Windows 用户目录条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdeWindowsUserDirEntry {
    /// 条目名。
    pub name: String,
    /// 是否为目录。
    pub is_dir: bool,
    /// 是否为符号链接或 junction。
    pub is_symlink: bool,
}

impl IdeWindowsUserDirEntry {
    /// 创建 Windows 用户目录条目。
    pub fn new(name: impl Into<String>, is_dir: bool, is_symlink: bool) -> Self {
        Self {
            name: name.into(),
            is_dir,
            is_symlink,
        }
    }
}

/// IDE `openDiff` 请求参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdeDiffOpenRequest {
    /// IDE 中旧文件路径。
    pub old_file_path: String,
    /// IDE 中新文件路径；旧 TS 对普通编辑传入与旧路径相同的值。
    pub new_file_path: String,
    /// 新文件完整内容。
    pub new_file_contents: String,
    /// IDE diff tab 名称。
    pub tab_name: String,
}

impl IdeDiffOpenRequest {
    /// 创建 IDE `openDiff` 请求参数。
    pub fn new(
        old_file_path: impl Into<String>,
        new_file_path: impl Into<String>,
        new_file_contents: impl Into<String>,
        tab_name: impl Into<String>,
    ) -> Self {
        Self {
            old_file_path: old_file_path.into(),
            new_file_path: new_file_path.into(),
            new_file_contents: new_file_contents.into(),
            tab_name: tab_name.into(),
        }
    }
}

/// 判断 MCP server 是否为旧 TS 语义下的已连接 IDE client。
///
/// 旧 `hasAccessToIDEExtensionDiffFeature` 只检查 `client.type === "connected"`
/// 且 `client.name === "ide"`；这里保持同一层级的判断，不要求工具列表已经拉取。
pub fn is_connected_ide_server(server: &McpServerInstance) -> bool {
    server.config.enabled && server.config.name == IDE_MCP_SERVER_NAME && server.is_connected()
}

/// 获取当前 manager 中已连接的 IDE server。
pub fn connected_ide_server(manager: &McpServerManager) -> Option<&McpServerInstance> {
    manager
        .servers
        .values()
        .find(|server| is_connected_ide_server(server))
}

/// 判断是否具备旧 TS 意义上的 IDE diff 入口能力。
pub fn has_access_to_ide_extension_diff_feature(manager: &McpServerManager) -> bool {
    connected_ide_server(manager).is_some()
}

/// 判断文件编辑权限是否应自动展示 IDE diff。
///
/// 对齐旧 `useDiffInIDE` 中的运行时条件：
/// - 已连接 IDE MCP client；
/// - 全局 `diffTool` 为 `auto`；
/// - 目标文件不是 notebook `.ipynb`。
pub fn should_show_diff_in_ide(
    manager: &McpServerManager,
    diff_tool: &str,
    file_path: &str,
) -> bool {
    has_access_to_ide_extension_diff_feature(manager)
        && diff_tool == "auto"
        && !file_path.trim().to_ascii_lowercase().ends_with(".ipynb")
}

/// 判断 IDE server 是否已经声明 diff 生命周期所需工具。
///
/// 如果真实运行时已经完成 `tools/list`，则这里用于发起 RPC 前的强校验。
pub fn ide_server_has_diff_tools(server: &McpServerInstance) -> bool {
    server
        .tools
        .iter()
        .any(|tool| tool == IDE_OPEN_DIFF_TOOL_NAME)
        && server
            .tools
            .iter()
            .any(|tool| tool == IDE_CLOSE_TAB_TOOL_NAME)
}

/// 从已连接 IDE server 生成用户可见摘要。
pub fn connected_ide_client_summary(
    manager: &McpServerManager,
    terminal_command: Option<&str>,
) -> Option<ConnectedIdeClientSummary> {
    let server = connected_ide_server(manager)?;
    Some(ConnectedIdeClientSummary {
        server_name: server.config.name.clone(),
        display_name: connected_ide_display_name(server, terminal_command),
        has_open_diff_tool: server
            .tools
            .iter()
            .any(|tool| tool == IDE_OPEN_DIFF_TOOL_NAME),
        has_close_tab_tool: server
            .tools
            .iter()
            .any(|tool| tool == IDE_CLOSE_TAB_TOOL_NAME),
    })
}

/// 解析已连接 IDE 的显示名称。
///
/// SSE/WS IDE lockfile 转换到 Rust config 后可通过 env 暂存 `ideName`；
/// 如果没有该字段，则按旧 `toIDEDisplayName` 从终端命令推断，最后回退到 `IDE`。
pub fn connected_ide_display_name(
    server: &McpServerInstance,
    terminal_command: Option<&str>,
) -> String {
    server
        .config
        .env
        .get("ideName")
        .or_else(|| server.config.env.get("IDE_NAME"))
        .or_else(|| server.config.env.get("POEM_IDE_NAME"))
        .map(String::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(ToString::to_string)
        .or_else(|| terminal_command.and_then(terminal_to_ide_display_name))
        .unwrap_or_else(|| "IDE".to_string())
}

/// 按旧 TS `toIDEDisplayName` 的常见映射从终端命令推断 IDE 名。
pub fn terminal_to_ide_display_name(terminal_command: &str) -> Option<String> {
    let trimmed = terminal_command.trim();
    if trimmed.is_empty() {
        return None;
    }
    let command = first_terminal_command_token(trimmed);
    let basename = command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(command)
        .trim_end_matches(".cmd")
        .trim_end_matches(".exe")
        .to_ascii_lowercase();
    let name = match basename.as_str() {
        "code" | "codium" => "VS Code",
        "cursor" => "Cursor",
        "windsurf" => "Windsurf",
        "antigravity" => "Antigravity",
        "vi" | "vim" => "Vim",
        "nano" => "nano",
        "notepad" => "Notepad",
        "emacs" => "Emacs",
        "subl" => "Sublime Text",
        "atom" => "Atom",
        "idea" | "idea64" | "intellij" => "IntelliJ IDEA",
        "pycharm" | "pycharm64" => "PyCharm",
        "webstorm" | "webstorm64" => "WebStorm",
        "phpstorm" | "phpstorm64" => "PhpStorm",
        "rubymine" | "rubymine64" => "RubyMine",
        "clion" | "clion64" => "CLion",
        "goland" | "goland64" => "GoLand",
        "rider" | "rider64" => "Rider",
        "datagrip" | "datagrip64" => "DataGrip",
        "appcode" => "AppCode",
        "dataspell" | "dataspell64" => "DataSpell",
        "aqua" | "aqua64" => "Aqua",
        "gateway" | "gateway64" => "Gateway",
        "fleet" => "Fleet",
        "android-studio" | "studio64" => "Android Studio",
        other => return Some(capitalize_ascii_word(other)),
    };
    Some(name.to_string())
}

/// 解析 IDE lockfile 内容。
///
/// 新格式是 JSON，旧格式是按行列出的 workspace folders。端口沿用旧 TS 逻辑，
/// 从 `<port>.lock` 文件名中解析。
pub fn parse_ide_lockfile_info(
    lockfile_path: &Path,
    content: &str,
) -> Result<IdeLockfileInfo, String> {
    let port = ide_lockfile_port(lockfile_path)?;
    let parsed = serde_json::from_str::<Value>(content);
    let mut workspace_folders = Vec::new();
    let mut pid = None;
    let mut ide_name = None;
    let mut use_websocket = false;
    let mut running_in_windows = false;
    let mut auth_token = None;

    if let Ok(value) = parsed {
        if let Some(items) = value.get("workspaceFolders").and_then(Value::as_array) {
            workspace_folders = items
                .iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect();
        }
        pid = value
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok());
        ide_name = value
            .get("ideName")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        use_websocket = value.get("transport").and_then(Value::as_str) == Some("ws");
        running_in_windows = value.get("runningInWindows").and_then(Value::as_bool) == Some(true);
        auth_token = value
            .get("authToken")
            .and_then(Value::as_str)
            .map(ToString::to_string);
    } else {
        workspace_folders = content
            .split('\n')
            .map(str::trim)
            .map(ToString::to_string)
            .collect();
    }

    Ok(IdeLockfileInfo {
        workspace_folders,
        port,
        pid,
        ide_name,
        use_websocket,
        running_in_windows,
        auth_token,
    })
}

/// 解析 IDE discovery 使用的配置目录。
///
/// 对齐旧配置目录优先级：`POEM_CONFIG_DIR` > 历史兼容配置目录 >
/// `USERPROFILE` > `HOME` > `.poem`。该函数只做确定性选择，真实环境读取由调用方传入。
pub fn ide_config_home_dir_from_env(
    poem_config_dir: Option<&str>,
    legacy_config_dir: Option<&str>,
    user_profile: Option<&str>,
    home: Option<&str>,
) -> PathBuf {
    poem_config_dir
        .and_then(non_empty_trimmed)
        .or_else(|| legacy_config_dir.and_then(non_empty_trimmed))
        .map(PathBuf::from)
        .or_else(|| {
            user_profile
                .and_then(non_empty_trimmed)
                .or_else(|| home.and_then(non_empty_trimmed))
                .map(|home| PathBuf::from(home).join(".poem"))
        })
        .unwrap_or_else(|| PathBuf::from(".poem"))
}

fn non_empty_trimmed(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// 生成 IDE lockfile 候选目录。
///
/// 对齐旧 TS `getIdeLockfilesPaths` 的拼路径规则。调用方负责读取真实环境：
/// - `config_home_dir` 对应旧版本配置根目录解析结果；
/// - `windows_user_profile` 对应 Windows `USERPROFILE`；
/// - `windows_users_entries` 对应 WSL 下 `/mnt/c/Users` 的目录项。
pub fn ide_lockfile_candidate_dirs(
    config_home_dir: &Path,
    platform: IdeWorkspacePlatform,
    windows_user_profile: Option<&str>,
    windows_users_entries: &[IdeWindowsUserDirEntry],
) -> Vec<PathBuf> {
    ide_lockfile_candidate_dirs_with_users_root(
        config_home_dir,
        platform,
        windows_user_profile,
        windows_users_entries,
        Path::new("/mnt/c/Users"),
    )
}

/// 从真实文件系统读取 Windows 用户目录并生成 IDE lockfile 候选目录。
///
/// WSL 生产路径应传入 `/mnt/c/Users`；测试可传入临时目录。读取失败时保持旧 TS
/// 行为：忽略该扩展候选源，只返回已经可确定的路径。
pub fn ide_lockfile_candidate_dirs_from_fs(
    config_home_dir: &Path,
    platform: IdeWorkspacePlatform,
    windows_user_profile: Option<&str>,
    windows_users_root: &Path,
) -> Vec<PathBuf> {
    let entries = if platform == IdeWorkspacePlatform::Wsl {
        read_windows_user_dir_entries(windows_users_root)
    } else {
        Vec::new()
    };
    ide_lockfile_candidate_dirs_with_users_root(
        config_home_dir,
        platform,
        windows_user_profile,
        &entries,
        windows_users_root,
    )
}

fn ide_lockfile_candidate_dirs_with_users_root(
    config_home_dir: &Path,
    platform: IdeWorkspacePlatform,
    windows_user_profile: Option<&str>,
    windows_users_entries: &[IdeWindowsUserDirEntry],
    windows_users_root: &Path,
) -> Vec<PathBuf> {
    let mut paths = vec![config_home_dir.join("ide")];

    if platform != IdeWorkspacePlatform::Wsl {
        return paths;
    }

    if let Some(windows_home) = windows_user_profile
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        paths.push(
            PathBuf::from(windows_path_to_wsl_local_path_fallback(windows_home))
                .join(".poem")
                .join("ide"),
        );
    }

    for entry in windows_users_entries {
        if !entry.is_dir && !entry.is_symlink {
            continue;
        }
        if is_windows_system_user_dir(&entry.name) {
            continue;
        }
        paths.push(
            windows_users_root
                .join(&entry.name)
                .join(".poem")
                .join("ide"),
        );
    }

    paths
}

fn read_windows_user_dir_entries(windows_users_root: &Path) -> Vec<IdeWindowsUserDirEntry> {
    let Ok(entries) = fs::read_dir(windows_users_root) else {
        return Vec::new();
    };

    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            let file_type = entry.file_type().ok()?;
            Some(IdeWindowsUserDirEntry::new(
                name,
                file_type.is_dir(),
                file_type.is_symlink(),
            ))
        })
        .collect()
}

fn is_windows_system_user_dir(name: &str) -> bool {
    matches!(name, "Public" | "Default" | "Default User" | "All Users")
}

/// 从候选目录收集 IDE lockfile，并按修改时间从新到旧排序。
///
/// 对齐旧 TS `getSortedIdeLockfiles`：候选目录可能不存在或不可访问，调用方不需要
/// 预检查；读取目录、stat 单个文件失败时直接跳过。只返回文件名以 `.lock` 结尾的项。
pub fn sorted_ide_lockfiles_from_dirs(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut lockfiles = Vec::new();

    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(filename) = path.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            if !filename.ends_with(".lock") {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let Ok(modified) = metadata.modified() else {
                continue;
            };
            lockfiles.push(IdeLockfilePath { path, modified });
        }
    }

    lockfiles.sort_by(|left, right| right.modified.cmp(&left.modified));
    lockfiles.into_iter().map(|item| item.path).collect()
}

/// 从候选目录读取并解析已排序 IDE lockfile。
///
/// 对齐旧 TS `detectIDEs` 的前半段：先按 mtime 新到旧收集 `.lock` 文件，再逐个
/// 读取；读取失败或解析失败的 lockfile 直接跳过。
pub fn read_sorted_ide_lockfile_infos_from_dirs(dirs: &[PathBuf]) -> Vec<IdeLockfileInfo> {
    sorted_ide_lockfiles_from_dirs(dirs)
        .into_iter()
        .filter_map(|path| {
            let content = fs::read_to_string(&path).ok()?;
            parse_ide_lockfile_info(&path, &content).ok()
        })
        .collect()
}

/// 判断 IDE lockfile 是否应被 stale cleanup 删除。
///
/// 对齐旧 TS `cleanupStaleIdeLockfiles` 的条件树；本函数只根据调用方已观测到的
/// 事实做决定，不读取进程、网络或文件系统，也不执行删除。
pub fn should_delete_ide_lockfile(
    platform: IdeWorkspacePlatform,
    state: IdeLockfileCleanupState<'_>,
) -> bool {
    let IdeLockfileCleanupState::Parsed {
        info,
        process_running,
        connection_responding,
    } = state
    else {
        return true;
    };

    if info.pid.is_some() {
        if process_running == Some(true) {
            return false;
        }
        if platform != IdeWorkspacePlatform::Wsl {
            return true;
        }
        return connection_responding != Some(true);
    }

    connection_responding != Some(true)
}

/// 生成 stale IDE lockfile 删除计划。
///
/// 对齐旧 TS `cleanupStaleIdeLockfiles` 的流程编排：先按 mtime 新到旧收集 lockfile，
/// 再逐个读取解析；解析失败直接计划删除，解析成功后按 PID 和 endpoint 响应状态判定。
/// 本函数不执行 unlink，调用方负责把返回路径真正删除。
pub fn stale_ide_lockfiles_to_delete<F, P, C>(
    dirs: &[PathBuf],
    platform: IdeWorkspacePlatform,
    mut host_for: F,
    mut is_process_running: P,
    mut is_connection_responding: C,
) -> Vec<PathBuf>
where
    F: FnMut(&IdeLockfileInfo) -> String,
    P: FnMut(u32) -> bool,
    C: FnMut(&str, u16) -> bool,
{
    let mut stale = Vec::new();

    for path in sorted_ide_lockfiles_from_dirs(dirs) {
        let state = match fs::read_to_string(&path)
            .ok()
            .and_then(|content| parse_ide_lockfile_info(&path, &content).ok())
        {
            Some(info) => {
                let process_running = info.pid.map(&mut is_process_running);
                let needs_connection_check = info.pid.is_none()
                    || (platform == IdeWorkspacePlatform::Wsl && process_running == Some(false));
                let connection_responding = if needs_connection_check {
                    let host = host_for(&info);
                    Some(is_connection_responding(&host, info.port))
                } else {
                    None
                };
                let should_delete = should_delete_ide_lockfile(
                    platform,
                    IdeLockfileCleanupState::Parsed {
                        info: &info,
                        process_running,
                        connection_responding,
                    },
                );
                if should_delete {
                    stale.push(path);
                }
                continue;
            }
            None => IdeLockfileCleanupState::Unreadable,
        };

        if should_delete_ide_lockfile(platform, state) {
            stale.push(path);
        }
    }

    stale
}

/// 执行 stale IDE lockfile 清理。
///
/// 该函数沿用 `stale_ide_lockfiles_to_delete` 生成删除计划，然后逐个调用
/// `remove_file`。删除失败会被跳过，返回值只包含实际删除成功的 lockfile 路径。
pub fn cleanup_stale_ide_lockfiles_from_dirs<F, P, C>(
    dirs: &[PathBuf],
    platform: IdeWorkspacePlatform,
    host_for: F,
    is_process_running: P,
    is_connection_responding: C,
) -> Vec<PathBuf>
where
    F: FnMut(&IdeLockfileInfo) -> String,
    P: FnMut(u32) -> bool,
    C: FnMut(&str, u16) -> bool,
{
    stale_ide_lockfiles_to_delete(
        dirs,
        platform,
        host_for,
        is_process_running,
        is_connection_responding,
    )
    .into_iter()
    .filter_map(|path| fs::remove_file(&path).ok().map(|_| path))
    .collect()
}

#[derive(Debug, Clone)]
struct IdeLockfilePath {
    path: PathBuf,
    modified: SystemTime,
}

/// 把 IDE lockfile 信息转换为 detected IDE 信息。
///
/// `host` 是已经由调用方按 WSL/Windows 网络规则解析出的主机名；本函数只负责旧
/// `detectIDEs` 中的 URL 和 IDE 名称拼装。
pub fn detected_ide_from_lockfile_info(
    info: &IdeLockfileInfo,
    host: &str,
    is_valid: bool,
    terminal_command: Option<&str>,
) -> DetectedIdeInfo {
    let name = info
        .ide_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
        .or_else(|| terminal_command.and_then(terminal_to_ide_display_name))
        .unwrap_or_else(|| "IDE".to_string());
    let url = if info.use_websocket {
        format!("ws://{}:{}", host, info.port)
    } else {
        format!("http://{}:{}/sse", host, info.port)
    };
    DetectedIdeInfo {
        name,
        url,
        workspace_folders: info.workspace_folders.clone(),
        port: info.port,
        is_valid,
        auth_token: info.auth_token.clone(),
        ide_running_in_windows: info.running_in_windows,
    }
}

/// IDE lockfile 扫描选项。
///
/// 该结构把旧 TS `detectIDEs` 中来自环境、平台和调用方的筛选条件集中传入，
/// 避免公开函数长期暴露过长参数列表。
#[derive(Debug, Clone, Copy)]
pub struct DetectedIdeScanOptions<'a> {
    /// 当前工作区路径，用于判断 lockfile 中的 workspace 是否覆盖当前目录。
    pub cwd: &'a Path,

    /// 当前运行平台类型，用于选择普通路径、Windows 路径或 WSL UNC 匹配规则。
    pub platform: IdeWorkspacePlatform,

    /// WSL 发行版名称；只有 WSL workspace 匹配 Windows IDE 路径时才参与校验。
    pub wsl_distro_name: Option<&'a str>,

    /// 是否跳过 workspace 有效性检查；旧实现中用于显式信任 IDE lockfile。
    pub skip_valid_check: bool,

    /// 环境变量指定的 IDE 端口；当唯一有效结果匹配该端口时优先返回该结果。
    pub env_port: Option<u16>,

    /// 是否保留无效 IDE；调试或诊断场景需要看到被过滤的候选项。
    pub include_invalid: bool,

    /// 终端命令名称；当 lockfile 没有 IDE 名称时用于推断显示名。
    pub terminal_command: Option<&'a str>,
}

/// 从已解析 lockfile 列表生成 detected IDE 列表。
///
/// 本函数复刻旧 TS `detectIDEs` 的纯筛选部分：先按 workspace/端口规则标记有效性，
/// 根据 `include_invalid` 决定是否保留无效 IDE，最后在非 includeInvalid 且 env port
/// 恰好匹配一个结果时只返回该 IDE。真实 host 探测、PID 祖先校验和 MCP 连接由调用方处理。
pub fn detected_ides_from_lockfile_infos<F>(
    infos: &[IdeLockfileInfo],
    options: DetectedIdeScanOptions<'_>,
    mut host_for: F,
) -> Vec<DetectedIdeInfo>
where
    F: FnMut(&IdeLockfileInfo) -> String,
{
    let mut detected = Vec::new();

    for info in infos {
        let is_valid = ide_lockfile_matches_workspace(
            info,
            options.cwd,
            options.platform,
            options.wsl_distro_name,
            options.skip_valid_check,
            options.env_port,
        );
        if !is_valid && !options.include_invalid {
            continue;
        }

        let host = host_for(info);
        detected.push(detected_ide_from_lockfile_info(
            info,
            &host,
            is_valid,
            options.terminal_command,
        ));
    }

    if !options.include_invalid
        && let Some(env_port) = options.env_port
    {
        let env_port_matches: Vec<_> = detected
            .iter()
            .filter(|ide| ide.is_valid && ide.port == env_port)
            .cloned()
            .collect();
        if env_port_matches.len() == 1 {
            return env_port_matches;
        }
    }

    detected
}

/// 解析 IDE extension host。
///
/// 对齐旧 TS `detectHostIP` 的确定性部分：
/// - `POEM_CODE_IDE_HOST_OVERRIDE` 优先；
/// - 非 WSL 或 IDE 不在 Windows 运行时固定使用 `127.0.0.1`；
/// - WSL + Windows IDE 时从 `ip route` 默认网关中提取 IP，且只有连接检查通过才使用；
/// - 无法解析或连接失败时回退 `127.0.0.1`。
pub fn resolve_ide_host_from_route<F>(
    platform: IdeWorkspacePlatform,
    ide_running_in_windows: bool,
    host_override: Option<&str>,
    ip_route_output: Option<&str>,
    mut can_connect: F,
) -> String
where
    F: FnMut(&str) -> bool,
{
    if let Some(host_override) = host_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return host_override.to_string();
    }
    if platform != IdeWorkspacePlatform::Wsl || !ide_running_in_windows {
        return "127.0.0.1".to_string();
    }

    if let Some(gateway) = ip_route_output.and_then(default_gateway_from_ip_route_output)
        && can_connect(&gateway)
    {
        return gateway;
    }

    "127.0.0.1".to_string()
}

fn default_gateway_from_ip_route_output(output: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        if parts.next()? != "default" || parts.next()? != "via" {
            return None;
        }
        let gateway = parts.next()?;
        if gateway.split('.').count() == 4
            && gateway.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
        {
            Some(gateway.to_string())
        } else {
            None
        }
    })
}

/// 把 detected IDE 信息转换为 MCP `ide` server config。
///
/// 该 config 对齐旧 TS 的内部 `sse-ide` / `ws-ide` 形态，后续可交给
/// `mcp_config_to_server_config` 进入 Rust server manager。
pub fn detected_ide_to_mcp_config(detected: &DetectedIdeInfo) -> McpConfig {
    let transport = if detected.url.starts_with("ws://") || detected.url.starts_with("wss://") {
        McpConfigTransport::WsIde
    } else {
        McpConfigTransport::SseIde
    };
    let mut config = McpConfig::remote(transport, detected.url.clone());
    config.ide_name = Some(detected.name.clone());
    config.ide_running_in_windows = Some(detected.ide_running_in_windows);
    config.auth_token = detected.auth_token.clone();
    config
}

/// 判断 IDE lockfile 是否匹配当前工作区。
///
/// 对齐旧 TS `detectIDEs` 的有效性判断：显式跳过校验或端口命中环境变量时直接有效，
/// 否则要求当前 cwd 落在任一 workspace folder 内。WSL + Windows IDE 场景会先校验
/// UNC 发行版，再尝试原始路径和 Windows->WSL fallback 路径。
pub fn ide_lockfile_matches_workspace(
    info: &IdeLockfileInfo,
    cwd: &Path,
    platform: IdeWorkspacePlatform,
    wsl_distro_name: Option<&str>,
    skip_valid_check: bool,
    env_port: Option<u16>,
) -> bool {
    if skip_valid_check {
        return true;
    }
    if env_port == Some(info.port) {
        return true;
    }

    let cwd = cwd.to_string_lossy();
    info.workspace_folders.iter().any(|workspace_folder| {
        ide_workspace_folder_matches_cwd(
            workspace_folder,
            &cwd,
            platform,
            info.running_in_windows,
            wsl_distro_name,
        )
    })
}

fn ide_workspace_folder_matches_cwd(
    workspace_folder: &str,
    cwd: &str,
    platform: IdeWorkspacePlatform,
    ide_running_in_windows: bool,
    wsl_distro_name: Option<&str>,
) -> bool {
    let workspace_folder = workspace_folder.trim();
    if workspace_folder.is_empty() {
        return false;
    }

    if platform == IdeWorkspacePlatform::Wsl && ide_running_in_windows {
        if let Some(distro_name) = wsl_distro_name
            && !check_wsl_distro_match(workspace_folder, distro_name)
        {
            return false;
        }
        if path_inside_or_equal(cwd, workspace_folder, '\\') {
            return true;
        }
        let local_path = windows_path_to_wsl_local_path_fallback(workspace_folder);
        return path_inside_or_equal(cwd, &local_path, '/');
    }

    if platform == IdeWorkspacePlatform::Windows {
        let cwd = normalize_windows_drive_letter(cwd);
        let workspace_folder = normalize_windows_drive_letter(workspace_folder);
        return path_inside_or_equal(&cwd, &workspace_folder, '\\');
    }

    path_inside_or_equal(cwd, workspace_folder, '/')
}

fn normalize_windows_drive_letter(path: &str) -> String {
    let normalized = path.replace('/', "\\");
    let mut chars = normalized.chars();
    let Some(letter) = chars.next() else {
        return normalized;
    };
    if !letter.is_ascii_alphabetic() || chars.next() != Some(':') {
        return normalized;
    }
    format!("{}:{}", letter.to_ascii_uppercase(), chars.as_str())
}

fn path_inside_or_equal(cwd: &str, root: &str, separator: char) -> bool {
    let cwd = normalize_path_for_separator(cwd, separator);
    let mut root = normalize_path_for_separator(root, separator);
    trim_trailing_separator(&mut root, separator);

    if root.is_empty() {
        return false;
    }
    if cwd == root {
        return true;
    }

    let mut prefix = root;
    prefix.push(separator);
    cwd.starts_with(&prefix)
}

fn normalize_path_for_separator(path: &str, separator: char) -> String {
    let alternate = if separator == '/' { '\\' } else { '/' };
    path.trim().replace(alternate, &separator.to_string())
}

fn trim_trailing_separator(path: &mut String, separator: char) {
    while path.len() > 1 && path.ends_with(separator) && !is_windows_drive_root(path, separator) {
        path.pop();
    }
}

fn is_windows_drive_root(path: &str, separator: char) -> bool {
    separator == '\\'
        && path.len() == 3
        && path.as_bytes()[0].is_ascii_alphabetic()
        && path.as_bytes()[1] == b':'
        && path.as_bytes()[2] == b'\\'
}

fn ide_lockfile_port(lockfile_path: &Path) -> Result<u16, String> {
    let filename = lockfile_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| t("mcp.ideLockfileMissingFilename").to_string())?;
    let port = filename.strip_suffix(".lock").unwrap_or(filename);
    port.parse::<u16>().map_err(|error| {
        t_with_params(
            "mcp.ideLockfilePortParseFailed",
            &[("error", &error.to_string())],
        )
    })
}

fn capitalize_ascii_word(value: &str) -> String {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
}

fn first_terminal_command_token(command_line: &str) -> &str {
    let trimmed = command_line.trim();
    let Some(quote) = trimmed
        .chars()
        .next()
        .filter(|ch| *ch == '"' || *ch == '\'')
    else {
        return trimmed.split_whitespace().next().unwrap_or(trimmed);
    };
    let without_opening_quote = &trimmed[quote.len_utf8()..];
    if let Some(end) = without_opening_quote.find(quote) {
        return &without_opening_quote[..end];
    }
    without_opening_quote
        .split_whitespace()
        .next()
        .unwrap_or(without_opening_quote)
}

/// 判断 Windows IDE lockfile 是否声明自己运行在 Windows。
///
/// 旧 TS 的 IDE 配置可能使用 `ideRunningInWindows`，lockfile 原始字段也可能是
/// `runningInWindows`；Rust MCP config 暂以 env 字段承载这些迁移态信息。
pub fn ide_server_running_in_windows(server: &McpServerInstance) -> bool {
    [
        "ideRunningInWindows",
        "runningInWindows",
        "IDE_RUNNING_IN_WINDOWS",
    ]
    .into_iter()
    .any(|key| {
        server
            .config
            .env
            .get(key)
            .is_some_and(|value| is_truthy_ide_env_value(value))
    })
}

/// 按旧 `WindowsToWSLConverter.toIDEPath` 语义转换发给 Windows IDE 的路径。
///
/// 在 WSL 中优先调用 `wslpath -w`，失败时保持旧路径不变；这对应旧 TS
/// `execFileSync('wslpath', ['-w', path])` 的 catch 分支。
pub fn wsl_path_to_windows_ide_path(path: &str) -> String {
    if path.is_empty() {
        return path.to_string();
    }
    let Ok(output) = Command::new("wslpath").args(["-w", path]).output() else {
        return path.to_string();
    };
    if !output.status.success() {
        return path.to_string();
    }
    let converted = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if converted.is_empty() {
        path.to_string()
    } else {
        converted
    }
}

/// 在没有 `wslpath` 可用时，把 Windows 路径转换成本地 WSL 路径。
///
/// 该 helper 对齐旧 `WindowsToWSLConverter.toLocalPath` 的 fallback：反斜杠转 `/`，
/// 并把盘符 `C:` 映射为 `/mnt/c`。
pub fn windows_path_to_wsl_local_path_fallback(path: &str) -> String {
    let slash_path = path.replace('\\', "/");
    let mut chars = slash_path.chars();
    let Some(letter) = chars.next() else {
        return slash_path;
    };
    if !letter.is_ascii_alphabetic() || chars.next() != Some(':') {
        return slash_path;
    }
    format!("/mnt/{}{}", letter.to_ascii_lowercase(), chars.as_str())
}

/// 检查 Windows WSL UNC 路径是否属于当前 WSL 发行版。
///
/// 对齐旧 `checkWSLDistroMatch`：不是 WSL UNC 路径时返回 `true`；匹配
/// `\\wsl.localhost\<distro>` 或 `\\wsl$\<distro>` 时比较发行版名称。
pub fn check_wsl_distro_match(windows_path: &str, wsl_distro_name: &str) -> bool {
    let Some(rest) = windows_path
        .strip_prefix(r"\\wsl.localhost\")
        .or_else(|| windows_path.strip_prefix("\\\\wsl$\\"))
    else {
        return true;
    };
    rest.split('\\').next() == Some(wsl_distro_name)
}

fn is_truthy_ide_env_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// 构造 IDE `openDiff` 的 MCP `tools/call` wire request。
pub fn ide_open_diff_request(
    request_id: impl Into<McpJsonRpcId>,
    request: IdeDiffOpenRequest,
) -> McpJsonRpcWireRequest {
    McpJsonRpcWireRequest::new(
        request_id,
        "tools/call",
        Some(json!({
            "name": "openDiff",
            "arguments": {
                "old_file_path": request.old_file_path,
                "new_file_path": request.new_file_path,
                "new_file_contents": request.new_file_contents,
                "tab_name": request.tab_name,
            }
        })),
    )
}

/// 构造 IDE `close_tab` 的 MCP `tools/call` wire request。
pub fn ide_close_tab_request(
    request_id: impl Into<McpJsonRpcId>,
    tab_name: impl Into<String>,
) -> McpJsonRpcWireRequest {
    McpJsonRpcWireRequest::new(
        request_id,
        "tools/call",
        Some(json!({
            "name": "close_tab",
            "arguments": {
                "tab_name": tab_name.into(),
            }
        })),
    )
}

/// 从 MCP `tools/call` wire response 中提取 IDE tool result。
///
/// MCP server 通常把工具结果放在 `result.content`；旧 IDE RPC 的返回形态可为数组，
/// 也可能被兼容层包在 `result`/`content` 字段里。本函数返回可直接交给 CLI
/// IDE diff outcome parser 的 content 数组。
pub fn parse_ide_tool_result_response(response: &McpJsonRpcWireResponse) -> Option<Value> {
    if response.error.is_some() {
        return None;
    }
    parse_ide_tool_result_value(response.result.as_ref()?)
}

/// 从任意 MCP tool result 值中提取 IDE content 数组。
pub fn parse_ide_tool_result_value(value: &Value) -> Option<Value> {
    if is_ide_text_content_array(value) {
        return Some(value.clone());
    }
    if let Some(content) = value.get("content")
        && is_ide_text_content_array(content)
    {
        return Some(content.clone());
    }
    if let Some(result) = value.get("result") {
        return parse_ide_tool_result_value(result);
    }
    None
}

fn is_ide_text_content_array(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(is_text_content_block))
}

fn is_text_content_block(value: &Value) -> bool {
    value.get("type").and_then(Value::as_str) == Some("text")
        && value.get("text").and_then(Value::as_str).is_some()
}

// =============================================================================
// IDE Statusline & Selection 扩展
// =============================================================================

/// IDE Statusline 工具名。
const IDE_STATUSLINE_TOOL: &str = "statusline";

/// IDE Selection 工具名。
const IDE_GET_SELECTION_TOOL: &str = "getSelection";

/// IDE Set Selection 工具名。
const IDE_SET_SELECTION_TOOL: &str = "setSelection";

/// 构造 IDE statusline 进度显示请求。
///
/// 对齐 TS VS Code extension 的 statusline API，在 IDE 状态栏显示进度信息。
/// `request_id` 是 MCP 请求 ID；`message` 是要显示的进度文本。
pub fn ide_statusline_progress_request(
    request_id: impl Into<McpJsonRpcId>,
    message: &str,
) -> McpJsonRpcWireRequest {
    McpJsonRpcWireRequest::new(
        request_id,
        "tools/call",
        Some(json!({
            "name": IDE_STATUSLINE_TOOL,
            "arguments": {
                "action": "progress",
                "message": message
            }
        })),
    )
}

/// 构造 IDE statusline 清除请求。
pub fn ide_statusline_clear_request(request_id: impl Into<McpJsonRpcId>) -> McpJsonRpcWireRequest {
    McpJsonRpcWireRequest::new(
        request_id,
        "tools/call",
        Some(json!({
            "name": IDE_STATUSLINE_TOOL,
            "arguments": {
                "action": "clear"
            }
        })),
    )
}

/// 构造 IDE getSelection 请求。
///
/// 对齐 TS VS Code extension 的 selection API，获取当前编辑器选区文本。
pub fn ide_get_selection_request(request_id: impl Into<McpJsonRpcId>) -> McpJsonRpcWireRequest {
    McpJsonRpcWireRequest::new(
        request_id,
        "tools/call",
        Some(json!({
            "name": IDE_GET_SELECTION_TOOL,
            "arguments": {}
        })),
    )
}

/// 构造 IDE setSelection 请求。
///
/// `text` 是要选中的文本内容；`file_path` 是目标文件路径（可选）。
pub fn ide_set_selection_request(
    request_id: impl Into<McpJsonRpcId>,
    text: &str,
    file_path: Option<&str>,
) -> McpJsonRpcWireRequest {
    let mut arguments = json!({
        "text": text
    });
    if let Some(path) = file_path {
        arguments["filePath"] = json!(path);
    }
    McpJsonRpcWireRequest::new(
        request_id,
        "tools/call",
        Some(json!({
            "name": IDE_SET_SELECTION_TOOL,
            "arguments": arguments
        })),
    )
}

/// 检查 IDE 服务器是否支持 statusline 工具。
pub fn ide_server_has_statusline(server: &McpServerInstance) -> bool {
    server.tools.iter().any(|t| t == IDE_STATUSLINE_TOOL)
}

/// 检查 IDE 服务器是否支持 selection 工具。
pub fn ide_server_has_selection(server: &McpServerInstance) -> bool {
    server
        .tools
        .iter()
        .any(|t| t == IDE_GET_SELECTION_TOOL || t == IDE_SET_SELECTION_TOOL)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{McpServerConfig, McpServerManager, ServerState};
    use serde_json::json;

    #[test]
    fn connected_ide_server_matches_legacy_connected_name_check() {
        let mut manager = McpServerManager::new();
        assert!(manager.add_server(McpServerConfig::stdio("filesystem", "mcp-fs")));
        assert!(manager.add_server(McpServerConfig::stdio("ide", "mcp-ide")));

        assert!(!has_access_to_ide_extension_diff_feature(&manager));

        manager
            .get_server_mut("filesystem")
            .unwrap()
            .set_state(ServerState::Ready);
        assert!(!has_access_to_ide_extension_diff_feature(&manager));

        manager
            .get_server_mut("ide")
            .unwrap()
            .set_state(ServerState::Connected);
        assert!(has_access_to_ide_extension_diff_feature(&manager));
        assert_eq!(
            connected_ide_server(&manager).map(|server| server.config.name.as_str()),
            Some("ide")
        );
    }

    #[test]
    fn connected_ide_server_ignores_disabled_or_disconnected_ide_server() {
        let mut manager = McpServerManager::new();
        let mut config = McpServerConfig::stdio("ide", "mcp-ide");
        config.enabled = false;
        assert!(manager.add_server(config));
        manager
            .get_server_mut("ide")
            .unwrap()
            .set_state(ServerState::Ready);

        assert!(!has_access_to_ide_extension_diff_feature(&manager));

        manager.get_server_mut("ide").unwrap().config.enabled = true;
        manager
            .get_server_mut("ide")
            .unwrap()
            .set_state(ServerState::Disconnected);
        assert!(!has_access_to_ide_extension_diff_feature(&manager));
    }

    #[test]
    fn ide_server_diff_tool_check_requires_open_diff_and_close_tab() {
        let mut server = McpServerInstance::new(McpServerConfig::stdio("ide", "mcp-ide"));
        server.set_state(ServerState::Ready);
        assert!(!ide_server_has_diff_tools(&server));

        server.add_tool("openDiff");
        assert!(!ide_server_has_diff_tools(&server));

        server.add_tool("close_tab");
        assert!(ide_server_has_diff_tools(&server));
    }

    #[test]
    fn should_show_diff_in_ide_matches_legacy_runtime_conditions() {
        let mut manager = McpServerManager::new();
        assert!(manager.add_server(McpServerConfig::stdio("ide", "mcp-ide")));

        assert!(!should_show_diff_in_ide(&manager, "auto", "src/main.rs"));

        manager
            .get_server_mut("ide")
            .unwrap()
            .set_state(ServerState::Connected);

        assert!(should_show_diff_in_ide(&manager, "auto", "src/main.rs"));
        assert!(!should_show_diff_in_ide(
            &manager,
            "terminal",
            "src/main.rs"
        ));
        assert!(!should_show_diff_in_ide(
            &manager,
            "auto",
            "notebooks/demo.ipynb"
        ));
        assert!(!should_show_diff_in_ide(
            &manager,
            "auto",
            "notebooks/demo.IPYNB"
        ));
    }

    #[test]
    fn connected_ide_client_summary_reports_name_and_tool_capabilities() {
        let mut manager = McpServerManager::new();
        let mut config = McpServerConfig::stdio("ide", "mcp-ide");
        config
            .env
            .insert("ideName".to_string(), "Cursor".to_string());
        assert!(manager.add_server(config));
        let server = manager.get_server_mut("ide").unwrap();
        server.set_state(ServerState::Ready);
        server.add_tool("openDiff");

        assert_eq!(
            connected_ide_client_summary(&manager, Some("code --wait")),
            Some(ConnectedIdeClientSummary {
                server_name: "ide".to_string(),
                display_name: "Cursor".to_string(),
                has_open_diff_tool: true,
                has_close_tab_tool: false,
            })
        );
    }

    #[test]
    fn terminal_to_ide_display_name_matches_common_legacy_mappings() {
        assert_eq!(
            terminal_to_ide_display_name(
                r#""C:\Users\me\AppData\Local\Programs\Microsoft VS Code\bin\code.cmd" --wait"#
            ),
            Some("VS Code".to_string())
        );
        assert_eq!(
            terminal_to_ide_display_name("/usr/bin/cursor --reuse-window"),
            Some("Cursor".to_string())
        );
        assert_eq!(
            terminal_to_ide_display_name("pycharm64.exe"),
            Some("PyCharm".to_string())
        );
        assert_eq!(
            terminal_to_ide_display_name("custom-editor --flag"),
            Some("Custom-editor".to_string())
        );
        assert_eq!(terminal_to_ide_display_name("   "), None);
    }

    #[test]
    fn parse_ide_lockfile_info_reads_new_json_format() {
        let info = parse_ide_lockfile_info(
            Path::new(r"C:\Users\me\.poem\ide\4567.lock"),
            r#"{
                "workspaceFolders": ["C:\\Users\\me\\repo"],
                "pid": 12345,
                "ideName": "VS Code",
                "transport": "ws",
                "runningInWindows": true,
                "authToken": "token-1"
            }"#,
        )
        .unwrap();

        assert_eq!(info.workspace_folders, vec![r"C:\Users\me\repo"]);
        assert_eq!(info.port, 4567);
        assert_eq!(info.pid, Some(12345));
        assert_eq!(info.ide_name.as_deref(), Some("VS Code"));
        assert!(info.use_websocket);
        assert!(info.running_in_windows);
        assert_eq!(info.auth_token.as_deref(), Some("token-1"));
    }

    #[test]
    fn parse_ide_lockfile_info_reads_legacy_line_list_format() {
        let info = parse_ide_lockfile_info(
            Path::new("/home/me/.poem/ide/8910.lock"),
            "/home/me/repo\n/home/me/other\n",
        )
        .unwrap();

        assert_eq!(
            info.workspace_folders,
            vec!["/home/me/repo", "/home/me/other", ""]
        );
        assert_eq!(info.port, 8910);
        assert_eq!(info.pid, None);
        assert_eq!(info.ide_name, None);
        assert!(!info.use_websocket);
        assert!(!info.running_in_windows);
        assert_eq!(info.auth_token, None);
    }

    #[test]
    fn ide_config_home_dir_from_env_matches_legacy_priority() {
        assert_eq!(
            ide_config_home_dir_from_env(
                Some("D:/poem"),
                Some("D:/claude"),
                Some("C:/Users/me"),
                Some("/home/me"),
            ),
            PathBuf::from("D:/poem")
        );
        assert_eq!(
            ide_config_home_dir_from_env(None, Some("D:/claude"), Some("C:/Users/me"), None),
            PathBuf::from("D:/claude")
        );
        assert_eq!(
            ide_config_home_dir_from_env(Some("  "), None, Some("C:/Users/me"), Some("/home/me")),
            PathBuf::from("C:/Users/me").join(".poem")
        );
        assert_eq!(
            ide_config_home_dir_from_env(None, None, None, Some("/home/me")),
            PathBuf::from("/home/me").join(".poem")
        );
        assert_eq!(
            ide_config_home_dir_from_env(None, None, None, None),
            PathBuf::from(".poem")
        );
    }

    #[test]
    fn ide_lockfile_candidate_dirs_uses_config_home_on_non_wsl_platforms() {
        let dirs = ide_lockfile_candidate_dirs(
            Path::new("/home/me/.poem"),
            IdeWorkspacePlatform::Other,
            Some(r"C:\Users\me"),
            &[IdeWindowsUserDirEntry::new("me", true, false)],
        );

        assert_eq!(dirs, vec![PathBuf::from("/home/me/.poem").join("ide")]);
    }

    #[test]
    fn ide_lockfile_candidate_dirs_adds_wsl_windows_home_and_user_dirs() {
        let dirs = ide_lockfile_candidate_dirs(
            Path::new("/home/me/.poem"),
            IdeWorkspacePlatform::Wsl,
            Some(r"C:\Users\me"),
            &[
                IdeWindowsUserDirEntry::new("me", true, false),
                IdeWindowsUserDirEntry::new("junction-user", false, true),
                IdeWindowsUserDirEntry::new("desktop.ini", false, false),
                IdeWindowsUserDirEntry::new("Public", true, false),
                IdeWindowsUserDirEntry::new("Default", true, false),
                IdeWindowsUserDirEntry::new("Default User", true, false),
                IdeWindowsUserDirEntry::new("All Users", true, false),
            ],
        );

        assert_eq!(
            dirs,
            vec![
                PathBuf::from("/home/me/.poem").join("ide"),
                PathBuf::from("/mnt/c/Users/me").join(".poem").join("ide"),
                PathBuf::from("/mnt/c/Users/me").join(".poem").join("ide"),
                PathBuf::from("/mnt/c/Users/junction-user")
                    .join(".poem")
                    .join("ide"),
            ]
        );
    }

    #[test]
    fn ide_lockfile_candidate_dirs_skips_empty_windows_home() {
        let dirs = ide_lockfile_candidate_dirs(
            Path::new("/home/me/.poem"),
            IdeWorkspacePlatform::Wsl,
            Some("  "),
            &[],
        );

        assert_eq!(dirs, vec![PathBuf::from("/home/me/.poem").join("ide")]);
    }

    #[test]
    fn ide_lockfile_candidate_dirs_from_fs_reads_windows_users_root() {
        let root = std::env::temp_dir().join(format!("poem-mcp-ide-users-{}", std::process::id()));
        let users_root = root.join("Users");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(users_root.join("alice")).unwrap();
        std::fs::create_dir_all(users_root.join("Public")).unwrap();
        std::fs::write(users_root.join("desktop.ini"), "ignored").unwrap();

        let dirs = ide_lockfile_candidate_dirs_from_fs(
            Path::new("/home/me/.poem"),
            IdeWorkspacePlatform::Wsl,
            Some(r"C:\Users\me"),
            &users_root,
        );

        assert_eq!(
            dirs,
            vec![
                PathBuf::from("/home/me/.poem").join("ide"),
                PathBuf::from("/mnt/c/Users/me").join(".poem").join("ide"),
                users_root.join("alice").join(".poem").join("ide"),
            ]
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ide_lockfile_candidate_dirs_from_fs_ignores_missing_windows_users_root() {
        let root =
            std::env::temp_dir().join(format!("poem-mcp-ide-users-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        let dirs = ide_lockfile_candidate_dirs_from_fs(
            Path::new("/home/me/.poem"),
            IdeWorkspacePlatform::Wsl,
            None,
            &root,
        );

        assert_eq!(dirs, vec![PathBuf::from("/home/me/.poem").join("ide")]);
    }

    #[test]
    fn sorted_ide_lockfiles_from_dirs_filters_and_sorts_newest_first() {
        let root =
            std::env::temp_dir().join(format!("poem-mcp-ide-lockfiles-{}", std::process::id()));
        let dir_a = root.join("a");
        let dir_b = root.join("b");
        let missing = root.join("missing");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();

        let older = dir_a.join("4000.lock");
        std::fs::write(&older, "/workspace").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
        std::fs::write(dir_a.join("ignored.txt"), "not a lockfile").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
        let newer = dir_b.join("5000.lock");
        std::fs::write(&newer, "/workspace").unwrap();

        let sorted = sorted_ide_lockfiles_from_dirs(&[dir_a, missing, dir_b]);
        let names: Vec<_> = sorted
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
            .collect();

        assert_eq!(names, vec!["5000.lock", "4000.lock"]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn read_sorted_ide_lockfile_infos_from_dirs_reads_valid_lockfiles_newest_first() {
        let root = std::env::temp_dir().join(format!(
            "poem-mcp-ide-read-lockfiles-{}",
            std::process::id()
        ));
        let dir = root.join("ide");
        let missing = root.join("missing");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&dir).unwrap();

        let older = dir.join("4000.lock");
        std::fs::write(&older, "/workspace/older").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
        let invalid_port = dir.join("not-a-port.lock");
        std::fs::write(&invalid_port, "/workspace/invalid").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
        let newer = dir.join("5000.lock");
        std::fs::write(
            &newer,
            r#"{"workspaceFolders":["/workspace/newer"],"ideName":"Cursor"}"#,
        )
        .unwrap();

        let infos = read_sorted_ide_lockfile_infos_from_dirs(&[dir, missing]);

        assert_eq!(infos.len(), 2);
        assert_eq!(infos[0].port, 5000);
        assert_eq!(infos[0].workspace_folders, vec!["/workspace/newer"]);
        assert_eq!(infos[0].ide_name.as_deref(), Some("Cursor"));
        assert_eq!(infos[1].port, 4000);
        assert_eq!(infos[1].workspace_folders, vec!["/workspace/older"]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn should_delete_ide_lockfile_deletes_unreadable_lockfile() {
        assert!(should_delete_ide_lockfile(
            IdeWorkspacePlatform::Other,
            IdeLockfileCleanupState::Unreadable,
        ));
    }

    #[test]
    fn should_delete_ide_lockfile_keeps_running_pid() {
        let info = cleanup_info(Some(1234));

        assert!(!should_delete_ide_lockfile(
            IdeWorkspacePlatform::Other,
            IdeLockfileCleanupState::Parsed {
                info: &info,
                process_running: Some(true),
                connection_responding: None,
            },
        ));
    }

    #[test]
    fn should_delete_ide_lockfile_deletes_dead_pid_outside_wsl() {
        let info = cleanup_info(Some(1234));

        assert!(should_delete_ide_lockfile(
            IdeWorkspacePlatform::Other,
            IdeLockfileCleanupState::Parsed {
                info: &info,
                process_running: Some(false),
                connection_responding: Some(true),
            },
        ));
    }

    #[test]
    fn should_delete_ide_lockfile_checks_connection_for_dead_pid_in_wsl() {
        let info = cleanup_info(Some(1234));

        assert!(!should_delete_ide_lockfile(
            IdeWorkspacePlatform::Wsl,
            IdeLockfileCleanupState::Parsed {
                info: &info,
                process_running: Some(false),
                connection_responding: Some(true),
            },
        ));
        assert!(should_delete_ide_lockfile(
            IdeWorkspacePlatform::Wsl,
            IdeLockfileCleanupState::Parsed {
                info: &info,
                process_running: Some(false),
                connection_responding: Some(false),
            },
        ));
        assert!(should_delete_ide_lockfile(
            IdeWorkspacePlatform::Wsl,
            IdeLockfileCleanupState::Parsed {
                info: &info,
                process_running: Some(false),
                connection_responding: None,
            },
        ));
    }

    #[test]
    fn should_delete_ide_lockfile_checks_connection_when_pid_missing() {
        let info = cleanup_info(None);

        assert!(!should_delete_ide_lockfile(
            IdeWorkspacePlatform::Other,
            IdeLockfileCleanupState::Parsed {
                info: &info,
                process_running: None,
                connection_responding: Some(true),
            },
        ));
        assert!(should_delete_ide_lockfile(
            IdeWorkspacePlatform::Other,
            IdeLockfileCleanupState::Parsed {
                info: &info,
                process_running: None,
                connection_responding: Some(false),
            },
        ));
        assert!(should_delete_ide_lockfile(
            IdeWorkspacePlatform::Other,
            IdeLockfileCleanupState::Parsed {
                info: &info,
                process_running: None,
                connection_responding: None,
            },
        ));
    }

    #[test]
    fn stale_ide_lockfiles_to_delete_plans_deletes_without_unlinking() {
        let root =
            std::env::temp_dir().join(format!("poem-mcp-ide-stale-plan-{}", std::process::id()));
        let dir = root.join("ide");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&dir).unwrap();

        std::fs::write(
            dir.join("3000.lock"),
            r#"{"workspaceFolders":["/workspace"],"pid":111}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("3001.lock"),
            r#"{"workspaceFolders":["/workspace"],"pid":222}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("3002.lock"),
            r#"{"workspaceFolders":["/workspace"]}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("3003.lock"),
            r#"{"workspaceFolders":["/workspace"]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("bad.lock"), "/workspace").unwrap();

        let mut checked_pids = Vec::new();
        let mut checked_connections = Vec::new();
        let stale = stale_ide_lockfiles_to_delete(
            std::slice::from_ref(&dir),
            IdeWorkspacePlatform::Other,
            |_| "127.0.0.1".to_string(),
            |pid| {
                checked_pids.push(pid);
                pid == 111
            },
            |host, port| {
                checked_connections.push((host.to_string(), port));
                port == 3002
            },
        );
        let mut stale_names: Vec<_> = stale
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        stale_names.sort();
        checked_connections.sort();

        assert!(std::fs::metadata(dir.join("3001.lock")).is_ok());
        checked_pids.sort();
        assert_eq!(checked_pids, vec![111, 222]);
        assert_eq!(
            checked_connections,
            vec![
                ("127.0.0.1".to_string(), 3002),
                ("127.0.0.1".to_string(), 3003),
            ]
        );
        assert_eq!(stale_names, vec!["3001.lock", "3003.lock", "bad.lock"]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_ide_lockfiles_to_delete_uses_wsl_connection_fallback_for_dead_pid() {
        let root =
            std::env::temp_dir().join(format!("poem-mcp-ide-stale-wsl-{}", std::process::id()));
        let dir = root.join("ide");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&dir).unwrap();

        std::fs::write(
            dir.join("4000.lock"),
            r#"{"workspaceFolders":["/workspace"],"pid":123,"runningInWindows":true}"#,
        )
        .unwrap();

        let mut checked_connections = Vec::new();
        let stale = stale_ide_lockfiles_to_delete(
            std::slice::from_ref(&dir),
            IdeWorkspacePlatform::Wsl,
            |info| {
                assert!(info.running_in_windows);
                "172.20.0.1".to_string()
            },
            |_| false,
            |host, port| {
                checked_connections.push((host.to_string(), port));
                true
            },
        );

        assert!(stale.is_empty());
        assert_eq!(checked_connections, vec![("172.20.0.1".to_string(), 4000)]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cleanup_stale_ide_lockfiles_from_dirs_deletes_only_stale_files() {
        let root =
            std::env::temp_dir().join(format!("poem-mcp-ide-cleanup-stale-{}", std::process::id()));
        let dir = root.join("ide");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&dir).unwrap();

        let healthy = dir.join("5000.lock");
        let stale = dir.join("5001.lock");
        let bad = dir.join("bad.lock");
        std::fs::write(&healthy, r#"{"workspaceFolders":["/workspace"],"pid":111}"#).unwrap();
        std::fs::write(&stale, r#"{"workspaceFolders":["/workspace"],"pid":222}"#).unwrap();
        std::fs::write(&bad, "/workspace").unwrap();

        let removed = cleanup_stale_ide_lockfiles_from_dirs(
            std::slice::from_ref(&dir),
            IdeWorkspacePlatform::Other,
            |_| "127.0.0.1".to_string(),
            |pid| pid == 111,
            |_, _| false,
        );
        let mut removed_names: Vec<_> = removed
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        removed_names.sort();

        assert!(std::fs::metadata(&healthy).is_ok());
        assert!(std::fs::metadata(&stale).is_err());
        assert!(std::fs::metadata(&bad).is_err());
        assert_eq!(removed_names, vec!["5001.lock", "bad.lock"]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cleanup_stale_ide_lockfiles_from_dirs_skips_remove_errors() {
        let root = std::env::temp_dir().join(format!(
            "poem-mcp-ide-cleanup-stale-dir-{}",
            std::process::id()
        ));
        let dir = root.join("ide");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(dir.join("6000.lock")).unwrap();

        let removed = cleanup_stale_ide_lockfiles_from_dirs(
            std::slice::from_ref(&dir),
            IdeWorkspacePlatform::Other,
            |_| "127.0.0.1".to_string(),
            |_| false,
            |_, _| false,
        );

        assert!(removed.is_empty());
        assert!(std::fs::metadata(dir.join("6000.lock")).is_ok());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn detected_ide_from_lockfile_info_builds_sse_url_and_name() {
        let info = IdeLockfileInfo {
            workspace_folders: vec!["/workspace".to_string()],
            port: 3456,
            pid: None,
            ide_name: None,
            use_websocket: false,
            running_in_windows: false,
            auth_token: None,
        };

        let detected =
            detected_ide_from_lockfile_info(&info, "127.0.0.1", true, Some("cursor --wait"));

        assert_eq!(detected.name, "Cursor");
        assert_eq!(detected.url, "http://127.0.0.1:3456/sse");
        assert!(detected.is_valid);
        assert_eq!(detected.workspace_folders, vec!["/workspace"]);
    }

    fn cleanup_info(pid: Option<u32>) -> IdeLockfileInfo {
        IdeLockfileInfo {
            workspace_folders: vec!["/workspace".to_string()],
            port: 3456,
            pid,
            ide_name: None,
            use_websocket: false,
            running_in_windows: false,
            auth_token: None,
        }
    }

    #[test]
    fn detected_ides_from_lockfile_infos_filters_invalid_by_default() {
        let infos = vec![
            IdeLockfileInfo {
                workspace_folders: vec!["/workspace".to_string()],
                port: 3456,
                pid: None,
                ide_name: Some("VS Code".to_string()),
                use_websocket: false,
                running_in_windows: false,
                auth_token: None,
            },
            IdeLockfileInfo {
                workspace_folders: vec!["/other".to_string()],
                port: 4567,
                pid: None,
                ide_name: Some("Cursor".to_string()),
                use_websocket: true,
                running_in_windows: false,
                auth_token: Some("token-1".to_string()),
            },
        ];

        let detected = detected_ides_from_lockfile_infos(
            &infos,
            DetectedIdeScanOptions {
                cwd: Path::new("/workspace/src"),
                platform: IdeWorkspacePlatform::Other,
                wsl_distro_name: None,
                skip_valid_check: false,
                env_port: None,
                include_invalid: false,
                terminal_command: Some("code --wait"),
            },
            |_| "127.0.0.1".to_string(),
        );

        assert_eq!(detected.len(), 1);
        assert_eq!(detected[0].name, "VS Code");
        assert_eq!(detected[0].url, "http://127.0.0.1:3456/sse");
        assert!(detected[0].is_valid);
    }

    #[test]
    fn detected_ides_from_lockfile_infos_can_include_invalid() {
        let infos = vec![IdeLockfileInfo {
            workspace_folders: vec!["/other".to_string()],
            port: 4567,
            pid: None,
            ide_name: None,
            use_websocket: true,
            running_in_windows: false,
            auth_token: Some("token-1".to_string()),
        }];

        let detected = detected_ides_from_lockfile_infos(
            &infos,
            DetectedIdeScanOptions {
                cwd: Path::new("/workspace/src"),
                platform: IdeWorkspacePlatform::Other,
                wsl_distro_name: None,
                skip_valid_check: false,
                env_port: None,
                include_invalid: true,
                terminal_command: Some("cursor --wait"),
            },
            |_| "localhost".to_string(),
        );

        assert_eq!(detected.len(), 1);
        assert_eq!(detected[0].name, "Cursor");
        assert_eq!(detected[0].url, "ws://localhost:4567");
        assert!(!detected[0].is_valid);
        assert_eq!(detected[0].auth_token.as_deref(), Some("token-1"));
    }

    #[test]
    fn detected_ides_from_lockfile_infos_prefers_single_env_port_match() {
        let infos = vec![
            IdeLockfileInfo {
                workspace_folders: vec!["/workspace".to_string()],
                port: 3456,
                pid: None,
                ide_name: Some("Older".to_string()),
                use_websocket: false,
                running_in_windows: false,
                auth_token: None,
            },
            IdeLockfileInfo {
                workspace_folders: vec!["/elsewhere".to_string()],
                port: 4567,
                pid: None,
                ide_name: Some("Env IDE".to_string()),
                use_websocket: false,
                running_in_windows: false,
                auth_token: None,
            },
        ];

        let detected = detected_ides_from_lockfile_infos(
            &infos,
            DetectedIdeScanOptions {
                cwd: Path::new("/workspace/src"),
                platform: IdeWorkspacePlatform::Other,
                wsl_distro_name: None,
                skip_valid_check: false,
                env_port: Some(4567),
                include_invalid: false,
                terminal_command: None,
            },
            |info| format!("host-{}", info.port),
        );

        assert_eq!(detected.len(), 1);
        assert_eq!(detected[0].name, "Env IDE");
        assert_eq!(detected[0].url, "http://host-4567:4567/sse");
        assert!(detected[0].is_valid);
    }

    #[test]
    fn detected_ides_from_lockfile_infos_keeps_all_when_env_port_is_ambiguous() {
        let infos = vec![
            IdeLockfileInfo {
                workspace_folders: vec!["/workspace".to_string()],
                port: 4567,
                pid: None,
                ide_name: Some("First".to_string()),
                use_websocket: false,
                running_in_windows: false,
                auth_token: None,
            },
            IdeLockfileInfo {
                workspace_folders: vec!["/other".to_string()],
                port: 4567,
                pid: None,
                ide_name: Some("Second".to_string()),
                use_websocket: false,
                running_in_windows: false,
                auth_token: None,
            },
        ];

        let detected = detected_ides_from_lockfile_infos(
            &infos,
            DetectedIdeScanOptions {
                cwd: Path::new("/workspace/src"),
                platform: IdeWorkspacePlatform::Other,
                wsl_distro_name: None,
                skip_valid_check: false,
                env_port: Some(4567),
                include_invalid: false,
                terminal_command: None,
            },
            |_| "127.0.0.1".to_string(),
        );

        assert_eq!(detected.len(), 2);
        assert_eq!(detected[0].name, "First");
        assert_eq!(detected[1].name, "Second");
    }

    #[test]
    fn resolve_ide_host_from_route_prefers_host_override() {
        assert_eq!(
            resolve_ide_host_from_route(
                IdeWorkspacePlatform::Wsl,
                true,
                Some("192.168.1.10"),
                Some("default via 172.20.0.1 dev eth0"),
                |_| true,
            ),
            "192.168.1.10"
        );
    }

    #[test]
    fn resolve_ide_host_from_route_uses_loopback_outside_wsl_windows_ide() {
        assert_eq!(
            resolve_ide_host_from_route(
                IdeWorkspacePlatform::Other,
                true,
                None,
                Some("default via 172.20.0.1 dev eth0"),
                |_| true,
            ),
            "127.0.0.1"
        );
        assert_eq!(
            resolve_ide_host_from_route(
                IdeWorkspacePlatform::Wsl,
                false,
                None,
                Some("default via 172.20.0.1 dev eth0"),
                |_| true,
            ),
            "127.0.0.1"
        );
    }

    #[test]
    fn resolve_ide_host_from_route_uses_reachable_wsl_gateway() {
        let mut checked = Vec::new();
        let host = resolve_ide_host_from_route(
            IdeWorkspacePlatform::Wsl,
            true,
            None,
            Some("default via 172.20.0.1 dev eth0 proto kernel\n10.0.0.0/8 dev eth0"),
            |gateway| {
                checked.push(gateway.to_string());
                gateway == "172.20.0.1"
            },
        );

        assert_eq!(host, "172.20.0.1");
        assert_eq!(checked, vec!["172.20.0.1"]);
    }

    #[test]
    fn resolve_ide_host_from_route_falls_back_when_gateway_unreachable_or_missing() {
        assert_eq!(
            resolve_ide_host_from_route(
                IdeWorkspacePlatform::Wsl,
                true,
                None,
                Some("default via 172.20.0.1 dev eth0"),
                |_| false,
            ),
            "127.0.0.1"
        );
        assert_eq!(
            resolve_ide_host_from_route(
                IdeWorkspacePlatform::Wsl,
                true,
                None,
                Some("10.0.0.0/8 dev eth0"),
                |_| true,
            ),
            "127.0.0.1"
        );
    }

    #[test]
    fn detected_ide_to_mcp_config_preserves_ide_metadata() {
        let detected = DetectedIdeInfo {
            name: "VS Code".to_string(),
            url: "http://127.0.0.1:4567/sse".to_string(),
            workspace_folders: vec![r"C:\Users\me\repo".to_string()],
            port: 4567,
            is_valid: true,
            auth_token: Some("token-1".to_string()),
            ide_running_in_windows: true,
        };

        let config = detected_ide_to_mcp_config(&detected);

        assert_eq!(config.transport.as_deref(), Some("sse-ide"));
        assert_eq!(config.url.as_deref(), Some("http://127.0.0.1:4567/sse"));
        assert_eq!(config.ide_name.as_deref(), Some("VS Code"));
        assert_eq!(config.ide_running_in_windows, Some(true));
        assert_eq!(config.auth_token.as_deref(), Some("token-1"));
    }

    #[test]
    fn detected_ide_to_mcp_config_uses_ws_ide_for_websocket_url() {
        let detected = DetectedIdeInfo {
            name: "IDE".to_string(),
            url: "ws://127.0.0.1:4567".to_string(),
            workspace_folders: Vec::new(),
            port: 4567,
            is_valid: false,
            auth_token: None,
            ide_running_in_windows: false,
        };

        let config = detected_ide_to_mcp_config(&detected);

        assert_eq!(config.transport.as_deref(), Some("ws-ide"));
        assert_eq!(config.url.as_deref(), Some("ws://127.0.0.1:4567"));
    }

    #[test]
    fn ide_lockfile_matches_workspace_honors_skip_and_env_port() {
        let info = IdeLockfileInfo {
            workspace_folders: vec!["/unrelated".to_string()],
            port: 4567,
            pid: None,
            ide_name: None,
            use_websocket: false,
            running_in_windows: false,
            auth_token: None,
        };

        assert!(ide_lockfile_matches_workspace(
            &info,
            Path::new("/home/me/repo"),
            IdeWorkspacePlatform::Other,
            None,
            true,
            None,
        ));
        assert!(ide_lockfile_matches_workspace(
            &info,
            Path::new("/home/me/repo"),
            IdeWorkspacePlatform::Other,
            None,
            false,
            Some(4567),
        ));
        assert!(!ide_lockfile_matches_workspace(
            &info,
            Path::new("/home/me/repo"),
            IdeWorkspacePlatform::Other,
            None,
            false,
            Some(8910),
        ));
    }

    #[test]
    fn ide_lockfile_matches_unix_workspace_with_path_boundary() {
        let info = IdeLockfileInfo {
            workspace_folders: vec!["/home/me/repo".to_string(), "".to_string()],
            port: 4567,
            pid: None,
            ide_name: None,
            use_websocket: false,
            running_in_windows: false,
            auth_token: None,
        };

        assert!(ide_lockfile_matches_workspace(
            &info,
            Path::new("/home/me/repo/src"),
            IdeWorkspacePlatform::Other,
            None,
            false,
            None,
        ));
        assert!(ide_lockfile_matches_workspace(
            &info,
            Path::new("/home/me/repo"),
            IdeWorkspacePlatform::Other,
            None,
            false,
            None,
        ));
        assert!(!ide_lockfile_matches_workspace(
            &info,
            Path::new("/home/me/repo2"),
            IdeWorkspacePlatform::Other,
            None,
            false,
            None,
        ));
    }

    #[test]
    fn ide_lockfile_matches_windows_workspace_drive_letter_like_legacy() {
        let info = IdeLockfileInfo {
            workspace_folders: vec![r"c:\Users\me\repo".to_string()],
            port: 4567,
            pid: None,
            ide_name: None,
            use_websocket: false,
            running_in_windows: false,
            auth_token: None,
        };

        assert!(ide_lockfile_matches_workspace(
            &info,
            Path::new(r"C:\Users\me\repo\src"),
            IdeWorkspacePlatform::Windows,
            None,
            false,
            None,
        ));
        assert!(!ide_lockfile_matches_workspace(
            &info,
            Path::new(r"C:\Users\me\repo2"),
            IdeWorkspacePlatform::Windows,
            None,
            false,
            None,
        ));
    }

    #[test]
    fn ide_lockfile_matches_wsl_workspace_from_windows_ide_path() {
        let info = IdeLockfileInfo {
            workspace_folders: vec![r"C:\Users\me\repo".to_string()],
            port: 4567,
            pid: None,
            ide_name: None,
            use_websocket: false,
            running_in_windows: true,
            auth_token: None,
        };

        assert!(ide_lockfile_matches_workspace(
            &info,
            Path::new("/mnt/c/Users/me/repo/src"),
            IdeWorkspacePlatform::Wsl,
            Some("Ubuntu"),
            false,
            None,
        ));
        assert!(!ide_lockfile_matches_workspace(
            &info,
            Path::new("/mnt/c/Users/me/repo2"),
            IdeWorkspacePlatform::Wsl,
            Some("Ubuntu"),
            false,
            None,
        ));
    }

    #[test]
    fn ide_lockfile_matches_wsl_workspace_checks_unc_distro() {
        let matching = IdeLockfileInfo {
            workspace_folders: vec![r"\\wsl.localhost\Ubuntu\home\me\repo".to_string()],
            port: 4567,
            pid: None,
            ide_name: None,
            use_websocket: false,
            running_in_windows: true,
            auth_token: None,
        };
        let mismatching = IdeLockfileInfo {
            workspace_folders: vec![r"\\wsl.localhost\Debian\home\me\repo".to_string()],
            ..matching.clone()
        };

        assert!(ide_lockfile_matches_workspace(
            &matching,
            Path::new(r"\\wsl.localhost\Ubuntu\home\me\repo\src"),
            IdeWorkspacePlatform::Wsl,
            Some("Ubuntu"),
            false,
            None,
        ));
        assert!(!ide_lockfile_matches_workspace(
            &mismatching,
            Path::new(r"\\wsl.localhost\Debian\home\me\repo\src"),
            IdeWorkspacePlatform::Wsl,
            Some("Ubuntu"),
            false,
            None,
        ));
    }

    #[test]
    fn ide_server_running_in_windows_reads_legacy_env_flags() {
        let mut server = McpServerInstance::new(McpServerConfig::stdio("ide", "mcp-ide"));
        assert!(!ide_server_running_in_windows(&server));

        server
            .config
            .env
            .insert("ideRunningInWindows".to_string(), "true".to_string());
        assert!(ide_server_running_in_windows(&server));

        server
            .config
            .env
            .insert("ideRunningInWindows".to_string(), "false".to_string());
        server
            .config
            .env
            .insert("runningInWindows".to_string(), "1".to_string());
        assert!(ide_server_running_in_windows(&server));
    }

    #[test]
    fn windows_path_to_wsl_local_path_fallback_matches_legacy_converter() {
        assert_eq!(
            windows_path_to_wsl_local_path_fallback(r"C:\Users\me\repo\src\main.rs"),
            "/mnt/c/Users/me/repo/src/main.rs"
        );
        assert_eq!(
            windows_path_to_wsl_local_path_fallback(r"D:\work"),
            "/mnt/d/work"
        );
        assert_eq!(
            windows_path_to_wsl_local_path_fallback(r"\\server\share\repo"),
            "//server/share/repo"
        );
    }

    #[test]
    fn check_wsl_distro_match_matches_legacy_unc_rules() {
        assert!(check_wsl_distro_match(
            r"\\wsl.localhost\Ubuntu\home\me\repo",
            "Ubuntu"
        ));
        assert!(!check_wsl_distro_match(
            r"\\wsl.localhost\Debian\home\me\repo",
            "Ubuntu"
        ));
        assert!(check_wsl_distro_match(
            r"\\wsl$\Ubuntu\home\me\repo",
            "Ubuntu"
        ));
        assert!(check_wsl_distro_match(r"C:\Users\me\repo", "Ubuntu"));
    }

    #[test]
    fn open_diff_request_uses_mcp_tools_call_shape() {
        let request = ide_open_diff_request(
            "ide-open-1",
            IdeDiffOpenRequest::new(
                "/workspace/src/main.rs",
                "/workspace/src/main.rs",
                "fn main() {}\n",
                "✻ [Poem Code] main.rs (abc123) ⧉",
            ),
        );

        assert_eq!(request.jsonrpc, "2.0");
        assert_eq!(request.method, "tools/call");
        assert_eq!(
            request.params,
            Some(json!({
                "name": "openDiff",
                "arguments": {
                    "old_file_path": "/workspace/src/main.rs",
                    "new_file_path": "/workspace/src/main.rs",
                    "new_file_contents": "fn main() {}\n",
                    "tab_name": "✻ [Poem Code] main.rs (abc123) ⧉",
                }
            }))
        );
    }

    #[test]
    fn close_tab_request_uses_mcp_tools_call_shape() {
        let request = ide_close_tab_request("ide-close-1", "✻ [Poem Code] main.rs (abc123) ⧉");

        assert_eq!(request.jsonrpc, "2.0");
        assert_eq!(request.method, "tools/call");
        assert_eq!(
            request.params,
            Some(json!({
                "name": "close_tab",
                "arguments": {
                    "tab_name": "✻ [Poem Code] main.rs (abc123) ⧉",
                }
            }))
        );
    }

    #[test]
    fn parse_ide_tool_result_response_extracts_saved_content_array() {
        let response = McpJsonRpcWireResponse::ok(
            "ide-open-1",
            json!({
                "content": [
                    { "type": "text", "text": "FILE_SAVED" },
                    { "type": "text", "text": "saved\n" }
                ]
            }),
        );

        assert_eq!(
            parse_ide_tool_result_response(&response),
            Some(json!([
                { "type": "text", "text": "FILE_SAVED" },
                { "type": "text", "text": "saved\n" }
            ]))
        );
    }

    #[test]
    fn parse_ide_tool_result_response_accepts_direct_array_and_nested_result() {
        let direct = json!([
            { "type": "text", "text": "TAB_CLOSED" }
        ]);
        assert_eq!(parse_ide_tool_result_value(&direct), Some(direct));

        let nested = McpJsonRpcWireResponse::ok(
            "ide-open-1",
            json!({
                "result": {
                    "content": [
                        { "type": "text", "text": "DIFF_REJECTED" }
                    ]
                }
            }),
        );
        assert_eq!(
            parse_ide_tool_result_response(&nested),
            Some(json!([
                { "type": "text", "text": "DIFF_REJECTED" }
            ]))
        );
    }

    #[test]
    fn parse_ide_tool_result_response_ignores_errors_and_non_text_results() {
        let error = McpJsonRpcWireResponse::error("ide-open-1", -32000, "failed");
        assert_eq!(parse_ide_tool_result_response(&error), None);

        let non_text = McpJsonRpcWireResponse::ok(
            "ide-open-1",
            json!({
                "content": [
                    { "type": "image", "data": "abc" }
                ]
            }),
        );
        assert_eq!(parse_ide_tool_result_response(&non_text), None);
    }
}
