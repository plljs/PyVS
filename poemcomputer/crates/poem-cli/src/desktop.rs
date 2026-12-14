//! 桌面应用命令。

use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use std::path::{Path, PathBuf};
use std::process::Command;

const MIN_DESKTOP_VERSION: &str = "1.1.2396";
const DESKTOP_DOCS_URL: &str = "https://clau.de/desktop";
const DARWIN_DOWNLOAD_URL: &str =
    "https://poem.ai/api/desktop/darwin/universal/dmg/latest/redirect";
const WIN32_X64_DOWNLOAD_URL: &str = "https://poem.ai/api/desktop/win32/x64/exe/latest/redirect";

/// 桌面平台。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopPlatform {
    /// macOS。
    Darwin,
    /// Linux。
    Linux,
    /// Windows。
    Windows,
    /// 其他平台。
    Unsupported,
}

impl DesktopPlatform {
    /// 从 Rust 平台字符串创建平台枚举。
    pub fn from_os(os: &str) -> Self {
        match os {
            "macos" => Self::Darwin,
            "linux" => Self::Linux,
            "windows" => Self::Windows,
            _ => Self::Unsupported,
        }
    }

    /// 返回旧版 Node 平台名称。
    pub fn legacy_name(self) -> &'static str {
        match self {
            Self::Darwin => "darwin",
            Self::Linux => "linux",
            Self::Windows => "win32",
            Self::Unsupported => "unsupported",
        }
    }
}

/// 桌面动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopAction {
    /// 检查状态。
    Status,
    /// 打开当前会话。
    Open,
    /// 关闭或撤销 handoff。
    Close,
}

impl DesktopAction {
    /// 解析 CLI 动作。
    fn parse(action: Option<&str>) -> Result<Self, CliError> {
        match action.unwrap_or("status") {
            "status" => Ok(Self::Status),
            "open" => Ok(Self::Open),
            "close" => Ok(Self::Close),
            value => Err(CliError::Config {
                reason: t_with_params("cli.unknownDesktopAction", &[("value", value)]),
            }),
        }
    }

    /// 稳定动作名称。
    fn as_str(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Open => "open",
            Self::Close => "close",
        }
    }
}

/// 桌面安装探测计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopInstallProbe {
    /// macOS 应用目录探测。
    MacApplication { path: PathBuf },
    /// Linux 协议处理器探测。
    LinuxSchemeHandler { command: Vec<String> },
    /// Windows 注册表协议探测。
    WindowsRegistry { command: Vec<String> },
    /// Windows Squirrel 安装目录版本探测。
    WindowsSquirrelVersions { directory: PathBuf },
    /// 不支持平台。
    Unsupported,
}

impl DesktopInstallProbe {
    /// 渲染为稳定文本。
    fn render(&self) -> String {
        match self {
            Self::MacApplication { path } => format!("mac_app={}", path.display()),
            Self::LinuxSchemeHandler { command } => {
                format!("linux_scheme_handler={}", command.join(" "))
            }
            Self::WindowsRegistry { command } => {
                format!("windows_registry={}", command.join(" "))
            }
            Self::WindowsSquirrelVersions { directory } => {
                format!("windows_squirrel_versions={}", directory.display())
            }
            Self::Unsupported => "unsupported".to_string(),
        }
    }
}

/// 打开 deep link 的平台命令计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopOpenPlan {
    /// macOS open 命令。
    MacOpen { command: Vec<String> },
    /// macOS 开发模式 AppleScript。
    MacDevAppleScript { command: Vec<String> },
    /// Linux xdg-open 命令。
    LinuxXdgOpen { command: Vec<String> },
    /// Windows cmd start 命令。
    WindowsCmdStart { command: Vec<String> },
    /// 当前平台不支持。
    Unsupported,
}

/// 桌面安装状态。
///
/// 复刻 TS `DesktopInstallStatus`：
/// - 未安装时提示下载；
/// - 已安装但版本低于 `MIN_DESKTOP_VERSION` 时提示更新；
/// - 版本未知、检测失败或满足最低版本时继续 handoff。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopInstallStatus {
    /// 没有检测到桌面应用。
    NotInstalled,
    /// 检测到桌面应用，但版本太旧。
    VersionTooOld { version: String },
    /// 可以继续 handoff。
    Ready { version: String },
}

impl DesktopInstallStatus {
    /// 稳定状态名称。
    fn status_name(&self) -> &'static str {
        match self {
            Self::NotInstalled => "not-installed",
            Self::VersionTooOld { .. } => "version-too-old",
            Self::Ready { .. } => "ready",
        }
    }

    /// 返回 TS 侧 `version` 字段；未安装状态没有版本。
    fn version(&self) -> Option<&str> {
        match self {
            Self::NotInstalled => None,
            Self::VersionTooOld { version } | Self::Ready { version } => Some(version),
        }
    }
}

impl DesktopOpenPlan {
    /// 渲染为稳定文本。
    fn render(&self) -> String {
        match self {
            Self::MacOpen { command }
            | Self::MacDevAppleScript { command }
            | Self::LinuxXdgOpen { command }
            | Self::WindowsCmdStart { command } => command.join(" "),
            Self::Unsupported => "unsupported".to_string(),
        }
    }

    /// 返回待执行的平台命令。
    ///
    /// 返回值只暴露已经由 `open_plan` 生成的参数数组；调用方负责显式执行门禁。
    fn command(&self) -> Option<&[String]> {
        match self {
            Self::MacOpen { command }
            | Self::MacDevAppleScript { command }
            | Self::LinuxXdgOpen { command }
            | Self::WindowsCmdStart { command } => Some(command),
            Self::Unsupported => None,
        }
    }
}

/// 桌面 deep link 执行结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopOpenExecution {
    /// 是否请求执行。
    pub requested: bool,
    /// 是否实际执行了外部命令。
    pub executed: bool,
    /// 执行的程序名。
    pub program: Option<String>,
    /// 执行参数。
    pub args: Vec<String>,
    /// 进程退出码。
    pub exit_code: Option<i32>,
    /// 执行错误。
    pub error: Option<String>,
}

impl DesktopOpenExecution {
    /// 返回未请求执行的结果。
    fn not_requested() -> Self {
        Self {
            requested: false,
            executed: false,
            program: None,
            args: Vec::new(),
            exit_code: None,
            error: None,
        }
    }

    /// 返回执行被门禁拒绝的结果。
    fn rejected(reason: impl Into<String>) -> Self {
        Self {
            requested: true,
            executed: false,
            program: None,
            args: Vec::new(),
            exit_code: None,
            error: Some(reason.into()),
        }
    }

    /// 返回已执行结果。
    fn executed(command: &[String], exit_code: Option<i32>) -> Self {
        Self {
            requested: true,
            executed: true,
            program: command.first().cloned(),
            args: command.iter().skip(1).cloned().collect(),
            exit_code,
            error: None,
        }
    }
}

/// 桌面命令执行器。
///
/// 真实运行时使用系统进程执行器，测试使用 fake 执行器，避免打开 GUI。
pub trait DesktopCommandExecutor {
    /// 执行平台命令。
    fn run(&mut self, command: &[String]) -> Result<Option<i32>, String>;
}

/// 真实桌面命令执行器。
struct ProcessDesktopCommandExecutor;

impl DesktopCommandExecutor for ProcessDesktopCommandExecutor {
    /// 通过 `std::process::Command` 执行平台命令。
    fn run(&mut self, command: &[String]) -> Result<Option<i32>, String> {
        let Some(program) = command.first() else {
            return Err(t_with_params("desktop.openCommandEmpty", &[]));
        };
        let status = Command::new(program)
            .args(command.iter().skip(1))
            .status()
            .map_err(|error| {
                t_with_params(
                    "desktop.executeOpenFailed",
                    &[("program", program), ("error", &error.to_string())],
                )
            })?;
        Ok(status.code())
    }
}

/// 桌面 handoff 计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopHandoffPlan {
    /// 动作。
    pub action: DesktopAction,
    /// 平台。
    pub platform: DesktopPlatform,
    /// 架构。
    pub arch: String,
    /// 是否符合旧版命令可用性。
    pub supported_by_legacy_command: bool,
    /// 是否开发模式。
    pub dev_mode: bool,
    /// 最低桌面版本。
    pub min_version: String,
    /// 下载 URL。
    pub download_url: String,
    /// 文档 URL。
    pub docs_url: String,
    /// 安装探测计划。
    pub install_probes: Vec<DesktopInstallProbe>,
    /// 会话 ID。
    pub session_id: Option<String>,
    /// 工作目录。
    pub cwd: PathBuf,
    /// Deep link URL。
    pub deep_link: Option<String>,
    /// 打开计划。
    pub open_plan: DesktopOpenPlan,
    /// 安装状态判定。
    pub install_status: DesktopInstallStatus,
    /// 是否需要先刷新会话。
    pub flush_session_before_open: bool,
    /// 是否会在当前 CLI 中执行外部命令。
    pub executes_external_command: bool,
    /// open 执行结果。
    pub execution: DesktopOpenExecution,
}

impl DesktopHandoffPlan {
    /// 生成桌面 handoff 计划。
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        action: DesktopAction,
        platform: DesktopPlatform,
        arch: impl Into<String>,
        cwd: impl Into<PathBuf>,
        session_id: Option<String>,
        env_node_env: Option<&str>,
        argv_paths: &[impl AsRef<str>],
        local_app_data: Option<&str>,
    ) -> Self {
        let arch = arch.into();
        let cwd = cwd.into();
        let dev_mode = is_dev_mode(env_node_env, argv_paths);
        let protocol = if dev_mode { "poem-dev" } else { "poem" };
        let deep_link = session_id
            .as_ref()
            .map(|id| build_desktop_deep_link(protocol, id, &cwd));
        let supported_by_legacy_command = platform == DesktopPlatform::Darwin
            || (platform == DesktopPlatform::Windows && arch == "x86_64");
        let download_url = match platform {
            DesktopPlatform::Windows => WIN32_X64_DOWNLOAD_URL,
            _ => DARWIN_DOWNLOAD_URL,
        }
        .to_string();
        let install_probes = install_probes(platform, local_app_data);
        let open_plan = open_plan(platform, dev_mode, deep_link.as_deref());
        let install_status = if dev_mode {
            desktop_install_status_from_probe(true, None)
        } else {
            DesktopInstallStatus::Ready {
                version: "not_checked".to_string(),
            }
        };

        Self {
            action,
            platform,
            arch,
            supported_by_legacy_command,
            dev_mode,
            min_version: MIN_DESKTOP_VERSION.to_string(),
            download_url,
            docs_url: DESKTOP_DOCS_URL.to_string(),
            install_probes,
            session_id,
            cwd,
            deep_link,
            open_plan,
            install_status,
            flush_session_before_open: matches!(action, DesktopAction::Open),
            executes_external_command: false,
            execution: DesktopOpenExecution::not_requested(),
        }
    }

    /// 应用 open 执行结果。
    fn with_execution(mut self, execution: DesktopOpenExecution) -> Self {
        self.executes_external_command = execution.executed;
        self.execution = execution;
        self
    }

    /// 渲染 CLI 输出。
    fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push("desktop: handoff-plan".to_string());
        lines.push(format!("action={}", self.action.as_str()));
        lines.push(format!("platform={}", self.platform.legacy_name()));
        lines.push(format!("arch={}", self.arch));
        lines.push(format!(
            "supported_by_legacy_command={}",
            self.supported_by_legacy_command
        ));
        lines.push(format!("dev_mode={}", self.dev_mode));
        lines.push(format!("min_version={}", self.min_version));
        lines.push(format!("download_url={}", self.download_url));
        lines.push(format!("docs_url={}", self.docs_url));
        lines.push(format!("cwd={}", self.cwd.display()));
        lines.push(format!(
            "session={}",
            self.session_id.as_deref().unwrap_or("<none>")
        ));
        lines.push(format!(
            "deep_link={}",
            self.deep_link.as_deref().unwrap_or("<none>")
        ));
        lines.push(format!("open_plan={}", self.open_plan.render()));
        lines.push(format!(
            "install_status={}",
            self.install_status.status_name()
        ));
        lines.push(format!(
            "install_version={}",
            self.install_status.version().unwrap_or("<none>")
        ));
        lines.push(format!(
            "flush_session_before_open={}",
            self.flush_session_before_open
        ));
        lines.push(format!(
            "executes_external_command={}",
            self.executes_external_command
        ));
        lines.push(format!("execution_requested={}", self.execution.requested));
        lines.push(format!("execution_executed={}", self.execution.executed));
        lines.push(format!(
            "execution_program={}",
            self.execution.program.as_deref().unwrap_or("<none>")
        ));
        lines.push(format!("execution_args={}", self.execution.args.join(" ")));
        lines.push(format!(
            "execution_exit_code={}",
            self.execution
                .exit_code
                .map(|code| code.to_string())
                .unwrap_or_else(|| "<none>".to_string())
        ));
        lines.push(format!(
            "execution_error={}",
            self.execution.error.as_deref().unwrap_or("<none>")
        ));
        for (index, probe) in self.install_probes.iter().enumerate() {
            lines.push(format!("install_probe[{index}]={}", probe.render()));
        }
        if self.action == DesktopAction::Close {
            lines.push(
                "close_behavior=legacy_desktop_handoff_has_no_cli_close_operation".to_string(),
            );
        }
        lines.join("\n")
    }
}

/// 渲染桌面应用命令输出。
///
/// `context` 是 CLI 上下文；`action` 是可选操作。
/// 旧版 `/desktop` 渲染 `DesktopHandoff`，执行安装检测、会话刷新、deep link 打开、
/// 下载提示和成功后的 graceful shutdown。Rust 的只读 `status` 返回 handoff 能力计划；
/// `open` 只有在显式启用执行、会话存在且写权限允许时才启动外部协议处理器。
pub fn render_desktop(context: &CliContext, action: Option<&str>) -> Result<String, CliError> {
    let mut executor = ProcessDesktopCommandExecutor;
    render_desktop_with_executor(context, action, &mut executor)
}

/// 使用注入执行器渲染桌面应用命令输出。
///
/// 该函数用于测试和运行时共享同一执行门禁，避免单元测试启动真实 GUI。
fn render_desktop_with_executor(
    context: &CliContext,
    action: Option<&str>,
    executor: &mut dyn DesktopCommandExecutor,
) -> Result<String, CliError> {
    let action = DesktopAction::parse(action)?;
    let platform = DesktopPlatform::from_os(std::env::consts::OS);
    let argv_paths: [&str; 0] = [];
    let explicit_session_id = context.config.get("desktop.sessionId").cloned();
    let plan = DesktopHandoffPlan::build(
        action,
        platform,
        std::env::consts::ARCH,
        &context.workspace_root,
        explicit_session_id,
        std::env::var("NODE_ENV").ok().as_deref(),
        &argv_paths,
        std::env::var("LOCALAPPDATA").ok().as_deref(),
    );
    if action == DesktopAction::Status {
        return Ok(plan.render());
    }
    if action == DesktopAction::Close {
        return Err(CliError::InvalidInput {
            reason: t("cli.desktop.closeUnsupported"),
        });
    }
    if !desktop_execute_open(context) {
        return Err(desktop_handoff_runtime_missing_error(action));
    }
    let execution = execute_desktop_open_if_requested(context, &plan, executor);
    let plan = plan.with_execution(execution);
    if plan.execution.executed {
        Ok(plan.render())
    } else {
        Err(CliError::Config {
            reason: plan.render(),
        })
    }
}

/// 返回缺失 DesktopHandoff runtime 时的 fail-closed 错误。
fn desktop_handoff_runtime_missing_error(action: DesktopAction) -> CliError {
    CliError::Config {
        reason: t_with_params("desktop.runtimeMissing", &[("action", &action.as_str())]),
    }
}

/// 按显式配置执行桌面 open。
///
/// `desktop.executeOpen=true` 是唯一执行开关；没有该开关时保持计划模式。
/// 如果上下文不允许写操作或 open plan 不支持，会返回拒绝结果而不是伪造执行成功。
fn execute_desktop_open_if_requested(
    context: &CliContext,
    plan: &DesktopHandoffPlan,
    executor: &mut dyn DesktopCommandExecutor,
) -> DesktopOpenExecution {
    if !desktop_execute_open(context) {
        return DesktopOpenExecution::not_requested();
    }
    if plan.action != DesktopAction::Open {
        return DesktopOpenExecution::rejected(t_with_params(
            "desktop.executeOpenOnlySupportsOpen",
            &[],
        ));
    }
    if !context.allow_write {
        return DesktopOpenExecution::rejected(t_with_params(
            "desktop.executeOpenNeedsWritePermission",
            &[],
        ));
    }
    if plan.session_id.is_none() {
        return DesktopOpenExecution::rejected(t_with_params(
            "desktop.executeOpenNeedsSessionId",
            &[],
        ));
    }
    let Some(command) = plan.open_plan.command() else {
        return DesktopOpenExecution::rejected(t_with_params("desktop.noOpenPlan", &[]));
    };
    match executor.run(command) {
        Ok(exit_code) => DesktopOpenExecution::executed(command, exit_code),
        Err(error) => DesktopOpenExecution {
            requested: true,
            executed: false,
            program: command.first().cloned(),
            args: command.iter().skip(1).cloned().collect(),
            exit_code: None,
            error: Some(error),
        },
    }
}

/// 判断是否显式允许执行 desktop open。
fn desktop_execute_open(context: &CliContext) -> bool {
    context
        .config
        .get("desktop.executeOpen")
        .or_else(|| context.config.get("desktop.executeExternalCommand"))
        .map(|value| matches!(value.as_str(), "true" | "1" | "yes" | "on"))
        .unwrap_or(false)
}

/// 判断是否为旧版开发模式。
fn is_dev_mode(env_node_env: Option<&str>, argv_paths: &[impl AsRef<str>]) -> bool {
    if env_node_env == Some("development") {
        return true;
    }
    let build_dirs = [
        "/build-ant/",
        "/build-ant-native/",
        "/build-external/",
        "/build-external-native/",
    ];
    argv_paths
        .iter()
        .any(|path| build_dirs.iter().any(|dir| path.as_ref().contains(dir)))
}

/// 构建桌面 deep link。
fn build_desktop_deep_link(protocol: &str, session_id: &str, cwd: &Path) -> String {
    format!(
        "{protocol}://resume?session={}&cwd={}",
        percent_encode_url_search_param(session_id),
        percent_encode_url_search_param(&cwd.to_string_lossy())
    )
}

/// 生成平台安装探测计划。
fn install_probes(
    platform: DesktopPlatform,
    local_app_data: Option<&str>,
) -> Vec<DesktopInstallProbe> {
    match platform {
        DesktopPlatform::Darwin => vec![DesktopInstallProbe::MacApplication {
            path: PathBuf::from("/Applications/Poem.app"),
        }],
        DesktopPlatform::Linux => vec![DesktopInstallProbe::LinuxSchemeHandler {
            command: vec![
                "xdg-mime".to_string(),
                "query".to_string(),
                "default".to_string(),
                "x-scheme-handler/poem".to_string(),
            ],
        }],
        DesktopPlatform::Windows => {
            let mut probes = vec![DesktopInstallProbe::WindowsRegistry {
                command: vec![
                    "reg".to_string(),
                    "query".to_string(),
                    r"HKEY_CLASSES_ROOT\poem".to_string(),
                    "/ve".to_string(),
                ],
            }];
            if let Some(local_app_data) = local_app_data {
                probes.push(DesktopInstallProbe::WindowsSquirrelVersions {
                    directory: PathBuf::from(local_app_data).join("AnthropicClaude"),
                });
            }
            probes
        }
        DesktopPlatform::Unsupported => vec![DesktopInstallProbe::Unsupported],
    }
}

/// 根据安装探测和版本字符串复刻 TS `getDesktopInstallStatus()` 的三态判定。
fn desktop_install_status_from_probe(
    installed: bool,
    version: Option<&str>,
) -> DesktopInstallStatus {
    if !installed {
        return DesktopInstallStatus::NotInstalled;
    }

    let Some(version) = version.map(str::trim).filter(|value| !value.is_empty()) else {
        return DesktopInstallStatus::Ready {
            version: "unknown".to_string(),
        };
    };

    match (
        coerce_semver_triplet(version),
        coerce_semver_triplet(MIN_DESKTOP_VERSION),
    ) {
        (Some(actual), Some(minimum)) if actual >= minimum => DesktopInstallStatus::Ready {
            version: version.to_string(),
        },
        _ => DesktopInstallStatus::VersionTooOld {
            version: version.to_string(),
        },
    }
}

/// 最小实现 TS `semver.coerce()` 需要的数字三元组提取。
fn coerce_semver_triplet(value: &str) -> Option<(u64, u64, u64)> {
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index].is_ascii_digit() {
            let start = index;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            let major = value[start..index].parse::<u64>().ok()?;
            let mut parts = [major, 0, 0];
            for slot in parts.iter_mut().skip(1) {
                if bytes.get(index) != Some(&b'.') {
                    break;
                }
                index += 1;
                let part_start = index;
                while index < bytes.len() && bytes[index].is_ascii_digit() {
                    index += 1;
                }
                if part_start == index {
                    break;
                }
                *slot = value[part_start..index].parse::<u64>().ok()?;
            }
            return Some((parts[0], parts[1], parts[2]));
        }
        index += 1;
    }
    None
}

/// 生成打开 deep link 的命令计划。
fn open_plan(
    platform: DesktopPlatform,
    dev_mode: bool,
    deep_link: Option<&str>,
) -> DesktopOpenPlan {
    let Some(deep_link) = deep_link else {
        return DesktopOpenPlan::Unsupported;
    };
    match platform {
        DesktopPlatform::Darwin if dev_mode => DesktopOpenPlan::MacDevAppleScript {
            command: vec![
                "osascript".to_string(),
                "-e".to_string(),
                format!(r#"tell application "Electron" to open location "{deep_link}""#),
            ],
        },
        DesktopPlatform::Darwin => DesktopOpenPlan::MacOpen {
            command: vec!["open".to_string(), deep_link.to_string()],
        },
        DesktopPlatform::Linux => DesktopOpenPlan::LinuxXdgOpen {
            command: vec!["xdg-open".to_string(), deep_link.to_string()],
        },
        DesktopPlatform::Windows => DesktopOpenPlan::WindowsCmdStart {
            command: vec![
                "cmd".to_string(),
                "/c".to_string(),
                "start".to_string(),
                "".to_string(),
                deep_link.to_string(),
            ],
        },
        DesktopPlatform::Unsupported => DesktopOpenPlan::Unsupported,
    }
}

/// 按 Node `URLSearchParams` 的查询参数规则编码。
///
/// TS 旧版通过 `new URL(...).searchParams.set(...)` 构造 desktop deep link；
/// 该算法把空格编码为 `+`，并只保留 alnum、`*`、`-`、`.`、`_` 不转义。
fn percent_encode_url_search_param(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                encoded.push(char::from(*byte))
            }
            b' ' => encoded.push('+'),
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeDesktopExecutor {
        calls: Vec<Vec<String>>,
        exit_code: Option<i32>,
        error: Option<String>,
    }

    impl DesktopCommandExecutor for FakeDesktopExecutor {
        fn run(&mut self, command: &[String]) -> Result<Option<i32>, String> {
            self.calls.push(command.to_vec());
            if let Some(error) = &self.error {
                return Err(error.clone());
            }
            Ok(self.exit_code)
        }
    }

    #[test]
    fn desktop_default_status_returns_read_only_handoff_capabilities() {
        let context = CliContext::snapshot();
        let message = render_desktop(&context, None).unwrap();
        assert!(message.contains("desktop: handoff-plan"));
        assert!(message.contains("action=status"));
        assert!(message.contains("execution_requested=false"));
        assert!(message.contains("executes_external_command=false"));
    }

    #[test]
    fn desktop_open_builds_windows_legacy_deep_link_plan() {
        let plan = DesktopHandoffPlan::build(
            DesktopAction::Open,
            DesktopPlatform::Windows,
            "x86_64",
            PathBuf::from(r"D:\Work Dir"),
            Some("session 1".to_string()),
            None,
            &["poem.exe"],
            Some(r"C:\Users\me\AppData\Local"),
        );
        assert!(plan.supported_by_legacy_command);
        assert_eq!(
            plan.deep_link.as_deref(),
            Some("poem://resume?session=session+1&cwd=D%3A%5CWork+Dir")
        );
        assert!(matches!(
            plan.open_plan,
            DesktopOpenPlan::WindowsCmdStart { .. }
        ));
        assert!(plan.flush_session_before_open);
        assert!(!plan.executes_external_command);
        assert!(!plan.execution.requested);
        assert!(
            plan.render()
                .contains(r"windows_squirrel_versions=C:\Users\me\AppData\Local\AnthropicClaude")
        );
    }

    #[test]
    fn desktop_darwin_dev_mode_uses_poem_dev_and_applescript() {
        let plan = DesktopHandoffPlan::build(
            DesktopAction::Open,
            DesktopPlatform::Darwin,
            "aarch64",
            PathBuf::from("/repo"),
            Some("s".to_string()),
            Some("development"),
            &["/build-ant/poem"],
            None,
        );
        assert_eq!(
            plan.deep_link.as_deref(),
            Some("poem-dev://resume?session=s&cwd=%2Frepo")
        );
        assert!(matches!(
            plan.open_plan,
            DesktopOpenPlan::MacDevAppleScript { .. }
        ));
        assert_eq!(
            plan.install_status,
            DesktopInstallStatus::Ready {
                version: "unknown".to_string()
            }
        );
    }

    #[test]
    fn desktop_linux_keeps_legacy_command_hidden_but_probe_is_known() {
        let plan = DesktopHandoffPlan::build(
            DesktopAction::Status,
            DesktopPlatform::Linux,
            "x86_64",
            PathBuf::from("/repo"),
            None,
            None,
            &["poem"],
            None,
        );
        assert!(!plan.supported_by_legacy_command);
        assert!(matches!(
            plan.install_probes.as_slice(),
            [DesktopInstallProbe::LinuxSchemeHandler { .. }]
        ));
    }

    #[test]
    fn desktop_close_reports_unsupported_lifecycle_operation() {
        let context = CliContext::snapshot();
        let error = render_desktop(&context, Some("close")).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("desktop close is unsupported"));
        assert!(message.contains("protocol owns the handoff lifecycle"));
    }

    #[test]
    fn desktop_open_default_fails_closed_without_external_execution_gate() {
        let context = CliContext::snapshot();
        let mut executor = FakeDesktopExecutor::default();
        let error =
            render_desktop_with_executor(&context, Some("open"), &mut executor).unwrap_err();
        assert!(executor.calls.is_empty());
        assert_eq!(error.error_code(), "0xP0003041");
        assert!(matches!(
            error,
            CliError::Config { reason }
                if reason.contains("open") && reason.contains("DesktopHandoff")
        ));
    }

    #[test]
    fn desktop_open_explicit_execution_uses_injected_executor() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("desktop.executeOpen".to_string(), "true".to_string());
        context.config.insert(
            "desktop.sessionId".to_string(),
            "session-explicit".to_string(),
        );
        let mut executor = FakeDesktopExecutor {
            exit_code: Some(0),
            ..FakeDesktopExecutor::default()
        };

        let result = render_desktop_with_executor(&context, Some("open"), &mut executor).unwrap();

        assert_eq!(executor.calls.len(), 1);
        assert!(result.contains("executes_external_command=true"));
        assert!(result.contains("execution_requested=true"));
        assert!(result.contains("execution_executed=true"));
        assert!(result.contains("execution_exit_code=0"));
        assert!(result.contains("execution_error=<none>"));
    }

    #[test]
    fn desktop_open_explicit_execution_rejects_snapshot_session_fallback() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("desktop.executeOpen".to_string(), "true".to_string());
        let mut executor = FakeDesktopExecutor::default();

        let error =
            render_desktop_with_executor(&context, Some("open"), &mut executor).unwrap_err();
        let result = error.to_string();

        assert!(executor.calls.is_empty());
        assert!(result.contains("session=<none>"));
        assert!(result.contains("deep_link=<none>"));
        assert!(result.contains("execution_requested=true"));
        assert!(result.contains("execution_executed=false"));
        assert!(result.contains("execution_error="));
        assert!(!result.contains("execution_error=<none>"));
    }

    #[test]
    fn desktop_open_explicit_execution_respects_allow_write() {
        let mut context = CliContext::snapshot();
        context.allow_write = false;
        context
            .config
            .insert("desktop.executeOpen".to_string(), "true".to_string());
        let mut executor = FakeDesktopExecutor::default();

        let error =
            render_desktop_with_executor(&context, Some("open"), &mut executor).unwrap_err();
        let result = error.to_string();

        assert!(executor.calls.is_empty());
        assert!(result.contains("executes_external_command=false"));
        assert!(result.contains("execution_requested=true"));
        assert!(result.contains("execution_executed=false"));
        assert!(result.contains("execution_error="));
        assert!(!result.contains("execution_error=<none>"));
    }

    #[test]
    fn desktop_status_never_executes_even_when_open_gate_is_enabled() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("desktop.executeOpen".to_string(), "true".to_string());
        let mut executor = FakeDesktopExecutor::default();

        let result = render_desktop_with_executor(&context, Some("status"), &mut executor).unwrap();

        assert!(executor.calls.is_empty());
        assert!(result.contains("execution_requested=false"));
        assert!(result.contains("execution_executed=false"));
        assert!(result.contains("execution_error=<none>"));
    }

    #[test]
    fn desktop_rejects_unknown() {
        let context = CliContext::snapshot();
        assert!(render_desktop(&context, Some("unknown")).is_err());
    }

    #[test]
    fn query_encoder_escapes_spaces_and_path_separators() {
        assert_eq!(
            percent_encode_url_search_param(r"D:\A B\c"),
            "D%3A%5CA+B%5Cc"
        );
    }

    #[test]
    fn query_encoder_matches_url_search_params_safe_set() {
        assert_eq!(
            percent_encode_url_search_param("AZaz09*-._ ~"),
            "AZaz09*-._+%7E"
        );
    }

    #[test]
    fn desktop_install_status_matches_ts_three_state_model() {
        assert_eq!(
            desktop_install_status_from_probe(false, Some("9.9.9")),
            DesktopInstallStatus::NotInstalled
        );
        assert_eq!(
            desktop_install_status_from_probe(true, None),
            DesktopInstallStatus::Ready {
                version: "unknown".to_string()
            }
        );
        assert_eq!(
            desktop_install_status_from_probe(true, Some("")),
            DesktopInstallStatus::Ready {
                version: "unknown".to_string()
            }
        );
        assert_eq!(
            desktop_install_status_from_probe(true, Some("1.1.2395")),
            DesktopInstallStatus::VersionTooOld {
                version: "1.1.2395".to_string()
            }
        );
        assert_eq!(
            desktop_install_status_from_probe(true, Some("Poem Desktop 1.1.2396")),
            DesktopInstallStatus::Ready {
                version: "Poem Desktop 1.1.2396".to_string()
            }
        );
        assert_eq!(
            desktop_install_status_from_probe(true, Some("not-a-version")),
            DesktopInstallStatus::VersionTooOld {
                version: "not-a-version".to_string()
            }
        );
    }

    #[test]
    fn semver_coerce_matches_desktop_version_needs() {
        assert_eq!(coerce_semver_triplet("v1.2.3-beta.1"), Some((1, 2, 3)));
        assert_eq!(coerce_semver_triplet("2026.06"), Some((2026, 6, 0)));
        assert_eq!(coerce_semver_triplet("no version"), None);
    }
}
