//! IDE 集成命令。

use crate::{CliContext, CliError, ide_runtime};
use poem_i18n::{t, t_with_params};
use poem_mcp::{
    DetectedIdeInfo, IDE_CLOSE_TAB_TOOL_NAME, IDE_MCP_SERVER_NAME, IDE_OPEN_DIFF_TOOL_NAME,
    connected_ide_client_summary,
};
use poem_session::{atomic_write_bytes, atomic_write_text};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const IDE_NONE_OPTION_VALUE: &str = "None";
const CODE_EXTENSION_INSTALL_DELAY: Duration = Duration::from_millis(500);
const JETBRAINS_PLUGIN_PREFIX: &str = "poem-code-jetbrains-plugin";

/// 渲染 IDE 集成命令输出。
///
/// `context` 是 CLI 上下文；`action` 是可选操作。支持：
/// - `status`：显示当前连接和可检测 IDE；
/// - `list`：列出有效/无效 IDE lockfile；
/// - `select <port>` 或 `select:<port>`：按端口选择 IDE；
/// - `open` 或 `open <port>`：在 VS Code/Cursor/Windsurf 类 IDE 中打开当前工作区；
/// - `disconnect` / `none`：断开当前 IDE。
pub fn render_ide(context: &mut CliContext, action: Option<&str>) -> Result<String, CliError> {
    let action = action.unwrap_or("status").trim();
    let mut parts = action.split_whitespace();
    let command = parts.next().unwrap_or("status");
    let argument = parts.next();

    if let Some(port) = command.strip_prefix("select:") {
        return render_select(context, port);
    }

    match command {
        "" | "status" => render_status(context),
        "list" => render_list(context),
        "selector" => render_selector(context),
        "select" => {
            let Some(port) = argument else {
                return Err(CliError::Config {
                    reason: t("cli.ideSelectMissingPort").to_string(),
                });
            };
            render_select(context, port)
        }
        "open" => render_open(context, argument, &RealIdeOpener),
        "disconnect" | "none" => render_disconnect(context),
        "install" => render_install(
            context,
            argument,
            &RealIdeExtensionManager,
            &RealDiffToolConfigPersister,
        ),
        "uninstall" => render_uninstall(argument, &RealIdeExtensionManager),
        other => Err(CliError::Config {
            reason: t_with_params("cli.unknownIdeAction", &[("action", other)]),
        }),
    }
}

fn render_status(context: &CliContext) -> Result<String, CliError> {
    let mut lines = Vec::new();
    lines.push("ide: status".to_string());
    if let Some(summary) = current_ide_summary(context) {
        lines.push("connected=true".to_string());
        lines.push(format!("name={}", summary.display_name));
        lines.push(format!(
            "openDiff={}",
            summary.has_open_diff_tool || has_tool_in_manager(context, IDE_OPEN_DIFF_TOOL_NAME)
        ));
        lines.push(format!(
            "close_tab={}",
            summary.has_close_tab_tool || has_tool_in_manager(context, IDE_CLOSE_TAB_TOOL_NAME)
        ));
    } else {
        lines.push("connected=false".to_string());
    }
    Ok(lines.join("\n"))
}

fn render_list(context: &CliContext) -> Result<String, CliError> {
    let detection = ide_runtime::detect_ide_runtime_candidates(context, true)?;
    let mut lines = vec!["ide: list".to_string()];
    if detection.detected_ides.is_empty() {
        lines.push(t("cli.ide.noIdesDetected"));
        return Ok(lines.join("\n"));
    }

    for ide in detection.detected_ides {
        let status = if ide.is_valid {
            "available"
        } else {
            "unavailable"
        };
        let folders = if ide.workspace_folders.is_empty() {
            "-".to_string()
        } else {
            ide.workspace_folders.join(";")
        };
        lines.push(format!(
            "{status}\tport={}\tname={}\turl={}\tworkspace={}",
            ide.port, ide.name, ide.url, folders
        ));
    }
    Ok(lines.join("\n"))
}

fn render_selector(context: &CliContext) -> Result<String, CliError> {
    let detection = ide_runtime::detect_ide_runtime_candidates(context, true)?;
    let available_ides = detection
        .detected_ides
        .iter()
        .filter(|ide| ide.is_valid)
        .cloned()
        .collect::<Vec<_>>();
    let unavailable_ides = detection
        .detected_ides
        .iter()
        .filter(|ide| !ide.is_valid)
        .cloned()
        .collect::<Vec<_>>();
    let selected_ide = current_ide_summary(context).and_then(|summary| {
        available_ides
            .iter()
            .find(|ide| ide.name == summary.display_name)
            .cloned()
    });
    Ok(render_selector_model(&IdeSelectorModel::connect(
        &available_ides,
        &unavailable_ides,
        selected_ide.as_ref(),
    )))
}

fn render_selector_model(model: &IdeSelectorModel) -> String {
    let mut lines = vec![
        "ide: selector".to_string(),
        format!("selector_title={}", model.title),
        format!("cancel_message={}", model.cancel_message),
    ];
    if let Some(subtitle) = &model.subtitle {
        lines.push(format!("selector_subtitle={subtitle}"));
    }
    if let Some(default_value) = &model.default_value {
        lines.push(format!("default_value={default_value}"));
    }
    for option in &model.options {
        lines.push(format!(
            "option\tvalue={}\tlabel={}\tdescription={}",
            option.value,
            option.label,
            option.description.as_deref().unwrap_or_default()
        ));
    }
    if !model.unavailable_messages.is_empty() {
        lines.push(format!(
            "unavailable_count={}",
            model.unavailable_messages.len()
        ));
        for message in &model.unavailable_messages {
            lines.push(format!("unavailable={message}"));
        }
    }
    lines.join("\n")
}

fn render_select(context: &mut CliContext, port: &str) -> Result<String, CliError> {
    let port = port.trim().parse::<u16>().map_err(|_| CliError::Config {
        reason: t_with_params("cli.idePortInvalid", &[("port", port)]),
    })?;
    let summary = ide_runtime::select_ide_runtime_by_port(context, port)?;
    let status = if summary.connected {
        "connected"
    } else {
        "configured"
    };
    Ok(format!(
        "ide: {status}\naction=select\nname={}\nport={}\nurl={}",
        summary.ide_name, summary.port, summary.url
    ))
}

fn render_open(
    context: &CliContext,
    port: Option<&str>,
    opener: &impl IdeOpener,
) -> Result<String, CliError> {
    let detection = ide_runtime::detect_ide_runtime_candidates(context, true)?;
    let available_ides = detection
        .detected_ides
        .into_iter()
        .filter(|ide| ide.is_valid)
        .collect::<Vec<_>>();
    render_open_with_candidates(
        &available_ides,
        port,
        &context.workspace_root,
        "project",
        opener,
    )
}

fn render_open_with_candidates(
    available_ides: &[DetectedIdeInfo],
    port: Option<&str>,
    target_path: &Path,
    target_type: &str,
    opener: &impl IdeOpener,
) -> Result<String, CliError> {
    if available_ides.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.ide.noIdesDetected"),
        });
    }

    let selected = if let Some(port) = port {
        let parsed_port = port.trim().parse::<u16>().map_err(|_| CliError::Config {
            reason: t_with_params("cli.idePortInvalid", &[("port", port)]),
        })?;
        available_ides.iter().find(|ide| ide.port == parsed_port)
    } else if available_ides.len() == 1 {
        available_ides.first()
    } else {
        return Err(CliError::Config {
            reason: t_with_params(
                "cli.ideOpenMultipleFailClosed",
                &[("candidates", &render_open_multiple(available_ides))],
            ),
        });
    };

    let Some(selected) = selected else {
        return Err(CliError::Config {
            reason: t_with_params(
                "cli.ideOpenPortNotFound",
                &[("port", &port.unwrap_or_default().to_string())],
            ),
        });
    };

    if is_code_family_ide(&selected.name) {
        if opener.open(target_path)? {
            Ok(format!(
                "Opened {target_type} in {}.\npath={}",
                selected.name,
                target_path.display()
            ))
        } else {
            Err(CliError::Config {
                reason: t_with_params(
                    "cli.ide.openFailed",
                    &[
                        ("name", selected.name.as_str()),
                        ("path", target_path.display().to_string().as_str()),
                    ],
                ),
            })
        }
    } else {
        Err(CliError::Config {
            reason: format!(
                "ide open: fail-closed\nide={}\ntarget_type={target_type}\ntarget={}\nreason=Rust CLI has no JetBrains/non-Code-family opener runtime wired and did not open the target; use the IDE UI manually instead of treating this command as successful execution.",
                selected.name,
                target_path.display()
            ),
        })
    }
}

fn render_open_multiple(available_ides: &[DetectedIdeInfo]) -> String {
    let model = IdeSelectorModel::open(available_ides);
    let mut lines = vec![
        "ide: open".to_string(),
        "multiple=true".to_string(),
        format!("selector_title={}", model.title),
        format!("cancel_message={}", model.cancel_message),
    ];
    for option in model.options {
        lines.push(format!(
            "option\tvalue={}\tlabel={}\tdescription={}",
            option.value,
            option.label,
            option.description.unwrap_or_default()
        ));
    }
    lines.push(format!("message={}", t("cli.ide.openHint")));
    lines.join("\n")
}

fn is_code_family_ide(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("vscode")
        || name.contains("vs code")
        || name.contains("visual studio code")
        || name.contains("cursor")
        || name.contains("windsurf")
}

trait IdeOpener {
    fn open(&self, target_path: &Path) -> Result<bool, CliError>;
}

struct RealIdeOpener;

impl IdeOpener for RealIdeOpener {
    fn open(&self, target_path: &Path) -> Result<bool, CliError> {
        let status = Command::new("code")
            .arg(target_path)
            .status()
            .map_err(|error| CliError::Config {
                reason: t_with_params("cli.cannotStartCode", &[("error", &error.to_string())]),
            })?;
        Ok(status.success())
    }
}

fn render_install(
    context: &mut CliContext,
    ide_argument: Option<&str>,
    manager: &impl IdeExtensionManager,
    diff_tool_persister: &impl DiffToolConfigPersister,
) -> Result<String, CliError> {
    let result =
        install_ide_extension_with_manager(context, ide_argument, manager, diff_tool_persister)?;
    result.render_output()
}

/// 为启动期自动安装 IDE 扩展/插件。
///
/// `ide_type` 来自旧版 `getTerminalIdeType()` 或外部终端显式目标；返回结构化状态供
/// TUI onboarding、/status 和通知链路消费。
pub(crate) fn install_ide_extension_for_startup(
    context: &mut CliContext,
    ide_type: &str,
) -> Result<IdeExtensionInstallOutcome, CliError> {
    let ide = parse_ide_type(ide_type)?;
    if ide.kind == IdeKind::JetBrains {
        let installed = is_jetbrains_plugin_installed(ide.ide_type)?;
        return Ok(IdeExtensionInstallOutcome {
            ide_type: ide.ide_type.to_string(),
            display_name: ide.display_name.to_string(),
            command: None,
            manual_url: Some("https://docs.poem.com/s/poem-code-jetbrains".to_string()),
            status: IdeExtensionInstallationStatus {
                installed,
                error: None,
                installed_version: None,
                ide_type: Some(ide.ide_type.to_string()),
            },
        });
    }
    install_ide_extension_with_manager(
        context,
        Some(ide_type),
        &RealIdeExtensionManager,
        &RealDiffToolConfigPersister,
    )
}

fn install_ide_extension_with_manager(
    context: &mut CliContext,
    ide_argument: Option<&str>,
    manager: &impl IdeExtensionManager,
    diff_tool_persister: &impl DiffToolConfigPersister,
) -> Result<IdeExtensionInstallOutcome, CliError> {
    let ide = select_ide_for_extension_action(ide_argument, manager, "install")?;
    let status = match ide.kind {
        IdeKind::CodeFamily => {
            let result = manager.install_extension(ide.ide_type)?;
            if result.success {
                apply_diff_tool_auto_if_unset(context, diff_tool_persister)?;
                IdeExtensionInstallationStatus::installed(ide.ide_type, result.version.clone())
            } else {
                IdeExtensionInstallationStatus::failed(
                    ide.ide_type,
                    result.message.unwrap_or_else(|| t("cli.ide.installFailed")),
                )
            }
        }
        IdeKind::JetBrains => IdeExtensionInstallationStatus::installed(ide.ide_type, None),
    };
    Ok(IdeExtensionInstallOutcome {
        ide_type: ide.ide_type.to_string(),
        display_name: ide.display_name.to_string(),
        command: (ide.kind == IdeKind::CodeFamily).then(|| ide_cli_command(ide.ide_type)),
        manual_url: (ide.kind == IdeKind::JetBrains)
            .then(|| "https://docs.poem.com/s/poem-code-jetbrains".to_string()),
        status,
    })
}

fn apply_diff_tool_auto_if_unset(
    context: &mut CliContext,
    persister: &impl DiffToolConfigPersister,
) -> Result<(), CliError> {
    if !context.config.contains_key("diffTool") {
        persister.persist_diff_tool_auto_if_unset()?;
        context
            .config
            .insert("diffTool".to_string(), "auto".to_string());
    }
    Ok(())
}

fn render_uninstall(
    ide_argument: Option<&str>,
    manager: &impl IdeExtensionManager,
) -> Result<String, CliError> {
    let ide = select_ide_for_extension_action(ide_argument, manager, "uninstall")?;
    match ide.kind {
        IdeKind::CodeFamily => {
            let result = manager.uninstall_extension(ide.ide_type)?;
            if result.success {
                Ok(format!(
                    "ide: uninstalled\naction=uninstall\nide={}\nextension={}\ncommand={}",
                    ide.display_name,
                    extension_id(),
                    ide_cli_command(ide.ide_type)
                ))
            } else {
                Err(CliError::Config {
                    reason: format!(
                        "ide: failed\naction=uninstall\nide={}\nmessage={}",
                        ide.display_name,
                        result
                            .message
                            .unwrap_or_else(|| t("cli.ide.uninstallFailed"))
                    ),
                })
            }
        }
        IdeKind::JetBrains => Err(CliError::Config {
            reason: format!(
                "ide: fail-closed\naction=uninstall\nide={}\nmessage=JetBrains plugin removal requires the IDE plugin manager/manual runtime; Rust CLI did not remove the plugin and will not report manual instructions as a successful uninstall.",
                ide.display_name
            ),
        }),
    }
}

fn select_ide_for_extension_action(
    ide_argument: Option<&str>,
    manager: &impl IdeExtensionManager,
    action: &str,
) -> Result<&'static IdeDefinition, CliError> {
    if let Some(argument) = ide_argument {
        return parse_ide_type(argument);
    }

    let running_ides = manager.detect_running_ides()?;
    if running_ides.is_empty() {
        return Err(CliError::Config {
            reason: t_with_params("ide.noRunningIde", &[("action", action)]),
        });
    }
    if running_ides.len() == 1 {
        return Ok(running_ides[0]);
    }

    Err(CliError::Config {
        reason: render_extension_multiple(&running_ides, action),
    })
}

fn render_extension_multiple(running_ides: &[&'static IdeDefinition], action: &str) -> String {
    let model = IdeSelectorModel::running_extension(action, running_ides);
    let mut lines = vec![
        t_with_params("cli.multipleRunningIdesDetected", &[("action", action)]),
        format!("selector_title={}", model.title),
        format!("cancel_message={}", model.cancel_message),
    ];
    for option in model.options {
        lines.push(format!(
            "option\tvalue={}\tlabel={}\tdescription={}",
            option.value,
            option.label,
            option.description.unwrap_or_default()
        ));
    }
    lines.join("\n")
}

fn parse_ide_type(value: &str) -> Result<&'static IdeDefinition, CliError> {
    let normalized = normalize_ide_argument(value);
    IDE_DEFINITIONS
        .iter()
        .find(|ide| {
            ide.ide_type == normalized || ide.aliases.iter().any(|alias| *alias == normalized)
        })
        .ok_or_else(|| CliError::Config {
            reason: t_with_params("cli.unknownIdeType", &[("value", value)]),
        })
}

fn normalize_ide_argument(value: &str) -> String {
    value
        .trim()
        .to_ascii_lowercase()
        .replace([' ', '-', '_'], "")
}

fn ide_cli_command(ide_type: &str) -> String {
    let suffix = if cfg!(windows) { ".cmd" } else { "" };
    match ide_type {
        "vscode" => format!("code{suffix}"),
        "cursor" => format!("cursor{suffix}"),
        "windsurf" => format!("windsurf{suffix}"),
        other => other.to_string(),
    }
}

fn extension_id() -> &'static str {
    if internal_extension_mode() {
        "poemai.poem-code-internal"
    } else {
        "poemai.poem-code"
    }
}

fn internal_extension_mode() -> bool {
    std::env::var("USER_TYPE").is_ok_and(|value| value == "ant")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdeKind {
    CodeFamily,
    JetBrains,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IdeDefinition {
    ide_type: &'static str,
    display_name: &'static str,
    kind: IdeKind,
    process_keywords_windows: &'static [&'static str],
    process_keywords_unix: &'static [&'static str],
    aliases: &'static [&'static str],
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct IdeExtensionActionResult {
    success: bool,
    version: Option<String>,
    message: Option<String>,
}

/// IDE 扩展/插件安装状态。
///
/// 对齐旧 TS `IDEExtensionInstallationStatus`，供 onboarding、/status 和通知判断复用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IdeExtensionInstallationStatus {
    pub(crate) installed: bool,
    pub(crate) error: Option<String>,
    pub(crate) installed_version: Option<String>,
    pub(crate) ide_type: Option<String>,
}

impl IdeExtensionInstallationStatus {
    pub(crate) fn installed(ide_type: impl Into<String>, version: Option<String>) -> Self {
        Self {
            installed: true,
            error: None,
            installed_version: version,
            ide_type: Some(ide_type.into()),
        }
    }

    pub(crate) fn failed(ide_type: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            installed: false,
            error: Some(error.into()),
            installed_version: None,
            ide_type: Some(ide_type.into()),
        }
    }
}

/// IDE 扩展/插件安装结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IdeExtensionInstallOutcome {
    pub(crate) ide_type: String,
    pub(crate) display_name: String,
    pub(crate) command: Option<String>,
    pub(crate) manual_url: Option<String>,
    pub(crate) status: IdeExtensionInstallationStatus,
}

impl IdeExtensionInstallOutcome {
    fn render_output(self) -> Result<String, CliError> {
        if self.status.installed {
            if let Some(url) = self.manual_url {
                return Err(CliError::Config {
                    reason: format!(
                        "ide: fail-closed\naction=install\nide={}\nmessage=JetBrains plugin installation requires the legacy TS/manual installer flow; Rust CLI did not install the plugin and will not report manual instructions as a successful install.\nurl={url}",
                        self.display_name
                    ),
                });
            }

            let mut lines = vec![
                "ide: installed".to_string(),
                "action=install".to_string(),
                format!("ide={}", self.display_name),
                format!("extension={}", extension_id()),
                format!("command={}", self.command.unwrap_or_default()),
            ];
            if let Some(version) = self.status.installed_version {
                lines.push(format!("version={version}"));
            }
            return Ok(lines.join("\n"));
        }

        Err(CliError::Config {
            reason: format!(
                "ide: failed\naction=install\nide={}\nmessage={}",
                self.display_name,
                self.status
                    .error
                    .unwrap_or_else(|| t("cli.ide.installFailed"))
            ),
        })
    }
}

/// onboarding 弹窗的纯文本模型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IdeOnboardingModel {
    pub(crate) title: String,
    pub(crate) subtitle: Option<String>,
    pub(crate) bullets: Vec<String>,
    pub(crate) footer: String,
}

/// `/status` 中 IDE 属性的纯文本模型。
///
/// **接入状态：** 这一组模型与 `build_ide_status_*` 目前只被本文件测试使用，
/// 生产路径未消费。保留是因为它们完整描述了 IDE 状态通知的语义；如果确定
/// 不再接入 `/status` 通知，应连同测试一并删除。
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IdeStatusProperty {
    pub(crate) label: String,
    pub(crate) value: String,
}

/// IDE 连接状态摘要，用于复刻旧 `useIDEStatusIndicator` 的通知判定。
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdeConnectionIndicatorStatus {
    Connected,
    Disconnected,
}

/// IDE 选择上下文摘要。
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct IdeSelectionContext {
    pub(crate) file_path: Option<String>,
    pub(crate) text: Option<String>,
    pub(crate) line_count: usize,
}

/// IDE 状态通知的纯模型。
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IdeStatusNotificationModel {
    pub(crate) show_install_error: bool,
    pub(crate) show_jetbrains_info: bool,
    pub(crate) show_disconnected: bool,
    pub(crate) show_hint: bool,
}

/// 构建 onboarding 弹窗文本。
pub(crate) fn build_ide_onboarding_model(
    installation_status: Option<&IdeExtensionInstallationStatus>,
    terminal_ide_type: Option<&str>,
    is_macos: bool,
) -> IdeOnboardingModel {
    let ide_type = installation_status
        .and_then(|status| status.ide_type.as_deref())
        .or(terminal_ide_type)
        .unwrap_or("vscode");
    let ide_name = ide_display_name(ide_type);
    let plugin_or_extension = ide_plugin_or_extension(ide_type);
    let mention_shortcut = if is_macos {
        "Cmd+Option+K"
    } else {
        "Ctrl+Alt+K"
    };
    IdeOnboardingModel {
        title: t_with_params(
            "tui.ide.onboarding.title",
            &[("ideName", ide_name.as_str())],
        ),
        subtitle: installation_status
            .and_then(|status| status.installed_version.as_deref())
            .map(|version| {
                t_with_params(
                    "tui.ide.onboarding.installed",
                    &[("kind", plugin_or_extension), ("version", version)],
                )
            }),
        bullets: vec![
            t("tui.ide.onboarding.bulletContext"),
            t("tui.ide.onboarding.bulletReview"),
            t("tui.ide.onboarding.bulletQuickLaunch"),
            t_with_params(
                "tui.ide.onboarding.bulletMention",
                &[("shortcut", mention_shortcut)],
            ),
        ],
        footer: t("tui.ide.onboarding.footer"),
    }
}

/// 构建旧版 `/status` 的 IDE 属性文本。
#[allow(dead_code)]
pub(crate) fn build_ide_status_properties(
    ide_client: Option<ConnectedIdeStatus<'_>>,
    installation_status: Option<&IdeExtensionInstallationStatus>,
) -> Vec<IdeStatusProperty> {
    if let Some(status) = installation_status {
        let ide_type = status.ide_type.as_deref().unwrap_or("vscode");
        let ide_name = ide_display_name(ide_type);
        let plugin_or_extension = ide_plugin_or_extension(ide_type);
        if let Some(error) = &status.error {
            return vec![IdeStatusProperty {
                label: "IDE".to_string(),
                value: format!(
                    "✖ Error installing {ide_name} {plugin_or_extension}: {error}\nPlease restart your IDE and try again."
                ),
            }];
        }
        if status.installed {
            if let Some(client) = ide_client.filter(|client| client.connected) {
                if status.installed_version.as_deref() != client.server_version {
                    return vec![IdeStatusProperty {
                        label: "IDE".to_string(),
                        value: format!(
                            "Connected to {ide_name} {plugin_or_extension} version {} (server version: {})",
                            status.installed_version.as_deref().unwrap_or_default(),
                            client.server_version.unwrap_or_default()
                        ),
                    }];
                }
                return vec![IdeStatusProperty {
                    label: "IDE".to_string(),
                    value: format!(
                        "Connected to {ide_name} {plugin_or_extension} version {}",
                        status.installed_version.as_deref().unwrap_or_default()
                    ),
                }];
            }
            return vec![IdeStatusProperty {
                label: "IDE".to_string(),
                value: format!("Installed {ide_name} {plugin_or_extension}"),
            }];
        }
    } else if let Some(client) = ide_client {
        let ide_name = client.ide_name.unwrap_or("IDE");
        if client.connected {
            return vec![IdeStatusProperty {
                label: "IDE".to_string(),
                value: format!("Connected to {ide_name} extension"),
            }];
        }
        return vec![IdeStatusProperty {
            label: "IDE".to_string(),
            value: format!("✖ Not connected to {ide_name}"),
        }];
    }
    Vec::new()
}

/// 旧版 `useIDEStatusIndicator` 的通知判定核心。
#[allow(dead_code)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_ide_status_notification_model(
    installation_status: Option<&IdeExtensionInstallationStatus>,
    connection_status: Option<IdeConnectionIndicatorStatus>,
    ide_name: Option<&str>,
    selection: Option<&IdeSelectionContext>,
    is_supported_terminal: bool,
    is_remote_mode: bool,
    hint_already_shown: bool,
    hint_shown_count: u32,
) -> IdeStatusNotificationModel {
    const MAX_IDE_HINT_SHOW_COUNT: u32 = 5;
    if is_remote_mode {
        return IdeStatusNotificationModel {
            show_install_error: false,
            show_jetbrains_info: false,
            show_disconnected: false,
            show_hint: false,
        };
    }

    let is_jetbrains = installation_status
        .and_then(|status| status.ide_type.as_deref())
        .is_some_and(is_jetbrains_ide_type);
    let show_error_or_jetbrains_info = installation_status
        .and_then(|status| status.error.as_ref())
        .is_some()
        || is_jetbrains;
    let should_show_selection = connection_status == Some(IdeConnectionIndicatorStatus::Connected)
        && selection.is_some_and(|selection| {
            selection.file_path.is_some()
                || (selection.text.as_ref().is_some_and(|text| !text.is_empty())
                    && selection.line_count > 0)
        });
    let should_show_connected = connection_status == Some(IdeConnectionIndicatorStatus::Connected)
        && !should_show_selection;
    let show_install_error = show_error_or_jetbrains_info
        && !is_jetbrains
        && !should_show_connected
        && !should_show_selection;
    let show_jetbrains_info = show_error_or_jetbrains_info
        && is_jetbrains
        && !should_show_connected
        && !should_show_selection;
    let show_disconnected = !show_install_error
        && !show_jetbrains_info
        && connection_status == Some(IdeConnectionIndicatorStatus::Disconnected)
        && ide_name.is_some();
    let show_hint = !is_supported_terminal
        && connection_status.is_none()
        && !show_jetbrains_info
        && !hint_already_shown
        && hint_shown_count < MAX_IDE_HINT_SHOW_COUNT;
    IdeStatusNotificationModel {
        show_install_error,
        show_jetbrains_info,
        show_disconnected,
        show_hint,
    }
}

/// 当前已连接 IDE 的状态摘要。
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConnectedIdeStatus<'a> {
    pub(crate) connected: bool,
    pub(crate) ide_name: Option<&'a str>,
    pub(crate) server_version: Option<&'a str>,
}

pub(crate) fn ide_plugin_or_extension(ide_type: &str) -> &'static str {
    if is_jetbrains_ide_type(ide_type) {
        "plugin"
    } else {
        "extension"
    }
}

pub(crate) fn ide_display_name(ide_type: &str) -> String {
    parse_ide_type(ide_type)
        .map(|definition| definition.display_name.to_string())
        .unwrap_or_else(|_| ide_type.to_string())
}

pub(crate) fn is_jetbrains_ide_type(ide_type: &str) -> bool {
    parse_ide_type(ide_type).is_ok_and(|definition| definition.kind == IdeKind::JetBrains)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IdeSelectorOption {
    pub(crate) value: String,
    pub(crate) label: String,
    pub(crate) description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IdeSelectorModel {
    pub(crate) title: String,
    pub(crate) subtitle: Option<String>,
    pub(crate) cancel_message: String,
    pub(crate) default_value: Option<String>,
    pub(crate) options: Vec<IdeSelectorOption>,
    pub(crate) unavailable_messages: Vec<String>,
}

impl IdeSelectorModel {
    fn connect(
        available_ides: &[DetectedIdeInfo],
        unavailable_ides: &[DetectedIdeInfo],
        selected_ide: Option<&DetectedIdeInfo>,
    ) -> Self {
        let mut options = ide_options_with_workspace_descriptions(available_ides);
        options.push(IdeSelectorOption {
            value: IDE_NONE_OPTION_VALUE.to_string(),
            label: IDE_NONE_OPTION_VALUE.to_string(),
            description: None,
        });
        let unavailable_messages = unavailable_ides
            .iter()
            .map(|ide| {
                format!(
                    "{}: {}",
                    ide.name,
                    format_workspace_folders(&ide.workspace_folders, 100)
                )
            })
            .collect();
        Self {
            title: t("tui.ide.model.select"),
            subtitle: Some(t("tui.ide.model.connect")),
            cancel_message: t("tui.ide.model.cancelConnect"),
            default_value: Some(
                selected_ide
                    .map(|ide| ide.port.to_string())
                    .unwrap_or_else(|| IDE_NONE_OPTION_VALUE.to_string()),
            ),
            options,
            unavailable_messages,
        }
    }

    pub(crate) fn open(available_ides: &[DetectedIdeInfo]) -> Self {
        Self {
            title: t("tui.ide.model.selectToOpen"),
            subtitle: None,
            cancel_message: t("tui.ide.model.cancelOpen"),
            default_value: available_ides.first().map(|ide| ide.port.to_string()),
            options: available_ides
                .iter()
                .map(|ide| IdeSelectorOption {
                    value: ide.port.to_string(),
                    label: ide.name.clone(),
                    description: None,
                })
                .collect(),
            unavailable_messages: Vec::new(),
        }
    }

    fn running_extension(action: &str, running_ides: &[&'static IdeDefinition]) -> Self {
        let title = if action == "install" {
            t("tui.ide.model.selectToInstall")
        } else {
            t("tui.ide.model.selectToUninstall")
        };
        Self {
            title,
            subtitle: None,
            cancel_message: t("tui.ide.model.cancelExtension"),
            default_value: running_ides.first().map(|ide| ide.ide_type.to_string()),
            options: running_ides
                .iter()
                .map(|ide| IdeSelectorOption {
                    value: ide.ide_type.to_string(),
                    label: ide.display_name.to_string(),
                    description: None,
                })
                .collect(),
            unavailable_messages: Vec::new(),
        }
    }
}

/// 构建旧版 `/ide` 连接选择器模型。
///
/// 返回值只描述 TUI 选择器状态，不修改当前 IDE 连接；确认选择后仍应调用
/// `/ide select <port>` 或 `/ide disconnect` 的现有命令路径。
pub(crate) fn build_connect_selector_model(
    context: &CliContext,
) -> Result<IdeSelectorModel, CliError> {
    let detection = ide_runtime::detect_ide_runtime_candidates(context, true)?;
    let available_ides = detection
        .detected_ides
        .iter()
        .filter(|ide| ide.is_valid)
        .cloned()
        .collect::<Vec<_>>();
    let unavailable_ides = detection
        .detected_ides
        .iter()
        .filter(|ide| !ide.is_valid)
        .cloned()
        .collect::<Vec<_>>();
    let selected_ide = current_ide_summary(context).and_then(|summary| {
        available_ides
            .iter()
            .find(|ide| ide.name == summary.display_name)
            .cloned()
    });
    Ok(IdeSelectorModel::connect(
        &available_ides,
        &unavailable_ides,
        selected_ide.as_ref(),
    ))
}

/// 构建旧版 `/ide open` 多候选选择器模型。
///
/// 当没有可用 IDE 时返回 `None`，调用方应显示旧版无 IDE 文案；当只有一个 IDE
/// 时也返回 `None`，调用方可直接走现有 `/ide open` 自动打开路径。
pub(crate) fn build_open_selector_model(
    context: &CliContext,
) -> Result<Option<IdeSelectorModel>, CliError> {
    let detection = ide_runtime::detect_ide_runtime_candidates(context, true)?;
    let available_ides = detection
        .detected_ides
        .into_iter()
        .filter(|ide| ide.is_valid)
        .collect::<Vec<_>>();
    if available_ides.len() > 1 {
        Ok(Some(IdeSelectorModel::open(&available_ides)))
    } else {
        Ok(None)
    }
}

/// 构建旧版 `RunningIDESelector` 对应的安装选择器模型。
///
/// 只有检测到多个正在运行的 IDE 时才返回 `Some`；没有或只有一个 IDE 时调用方应继续走
/// `/ide install` 的旧命令路径，保持自动安装或错误提示行为。
pub(crate) fn build_install_running_selector_model() -> Result<Option<IdeSelectorModel>, CliError> {
    let running_ides = RealIdeExtensionManager.detect_running_ides()?;
    if running_ides.len() > 1 {
        Ok(Some(IdeSelectorModel::running_extension(
            "install",
            &running_ides,
        )))
    } else {
        Ok(None)
    }
}

fn ide_options_with_workspace_descriptions(ides: &[DetectedIdeInfo]) -> Vec<IdeSelectorOption> {
    let mut counts = std::collections::BTreeMap::<&str, usize>::new();
    for ide in ides {
        *counts.entry(ide.name.as_str()).or_default() += 1;
    }
    ides.iter()
        .map(|ide| {
            let has_multiple_instances = counts.get(ide.name.as_str()).copied().unwrap_or(0) > 1;
            let show_workspace = has_multiple_instances && !ide.workspace_folders.is_empty();
            IdeSelectorOption {
                value: ide.port.to_string(),
                label: ide.name.clone(),
                description: show_workspace
                    .then(|| format_workspace_folders(&ide.workspace_folders, 100)),
            }
        })
        .collect()
}

fn format_workspace_folders(folders: &[String], max_length: usize) -> String {
    if folders.is_empty() {
        return String::new();
    }

    let joined = folders.join(", ");
    if joined.chars().count() <= max_length {
        return joined;
    }

    let mut truncated = joined
        .chars()
        .take(max_length.saturating_sub(3))
        .collect::<String>();
    truncated.push_str("...");
    truncated
}

trait IdeExtensionManager {
    fn detect_running_ides(&self) -> Result<Vec<&'static IdeDefinition>, CliError>;
    fn install_extension(&self, ide_type: &str) -> Result<IdeExtensionActionResult, CliError>;
    fn uninstall_extension(&self, ide_type: &str) -> Result<IdeExtensionActionResult, CliError>;
}

trait DiffToolConfigPersister {
    fn persist_diff_tool_auto_if_unset(&self) -> Result<(), CliError>;
}

struct RealIdeExtensionManager;

struct RealDiffToolConfigPersister;

impl IdeExtensionManager for RealIdeExtensionManager {
    fn detect_running_ides(&self) -> Result<Vec<&'static IdeDefinition>, CliError> {
        let output = running_process_snapshot()?;
        let normalized = output.to_ascii_lowercase();
        Ok(IDE_DEFINITIONS
            .iter()
            .filter(|ide| {
                let keywords = if cfg!(windows) {
                    ide.process_keywords_windows
                } else {
                    ide.process_keywords_unix
                };
                keywords
                    .iter()
                    .any(|keyword| normalized.contains(&keyword.to_ascii_lowercase()))
            })
            .collect())
    }

    fn install_extension(&self, ide_type: &str) -> Result<IdeExtensionActionResult, CliError> {
        let command = ide_cli_command(ide_type);
        if internal_extension_mode() {
            return install_from_artifactory(&command, &RealArtifactoryClient);
        }

        let current_version = env!("CARGO_PKG_VERSION").to_string();
        if let Some(installed_version) = installed_code_extension_version(&command)?
            && !version_is_older(&installed_version, &current_version)
        {
            return Ok(IdeExtensionActionResult {
                success: true,
                version: Some(installed_version),
                message: Some("already-installed".to_string()),
            });
        }
        thread::sleep(CODE_EXTENSION_INSTALL_DELAY);
        run_code_family_extension_command(
            ide_type,
            &["--force", "--install-extension", extension_id()],
            Some(current_version),
        )
    }

    fn uninstall_extension(&self, ide_type: &str) -> Result<IdeExtensionActionResult, CliError> {
        run_code_family_extension_command(
            ide_type,
            &["--uninstall-extension", extension_id()],
            None,
        )
    }
}

impl DiffToolConfigPersister for RealDiffToolConfigPersister {
    fn persist_diff_tool_auto_if_unset(&self) -> Result<(), CliError> {
        let path = global_config_path();
        persist_diff_tool_auto_if_unset_at_path(&path)
    }
}

fn running_process_snapshot() -> Result<String, CliError> {
    let output = if cfg!(windows) {
        Command::new("tasklist").output()
    } else {
        Command::new("ps").args(["aux"]).output()
    }
    .map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.cannotDetectRunningIde",
            &[("error", &error.to_string())],
        ),
    })?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    Ok(format!("{stdout}\n{stderr}"))
}

fn global_config_path() -> PathBuf {
    let config_home = std::env::var_os("POEM_CONFIG_DIR")
        .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR"))
        .map(PathBuf::from)
        .unwrap_or_else(home_dir);
    let legacy_path = config_home.join(".config.json");
    if legacy_path.is_file() {
        legacy_path
    } else {
        config_home.join(".poem.json")
    }
}

fn persist_diff_tool_auto_if_unset_at_path(config_path: &Path) -> Result<(), CliError> {
    let mut value = if config_path.is_file() {
        let source = fs::read_to_string(config_path).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.cannotReadGlobalConfig",
                &[("error", &error.to_string())],
            ),
        })?;
        serde_json::from_str::<serde_json::Value>(&source).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.globalConfigJsonParseFailed",
                &[("error", &error.to_string())],
            ),
        })?
    } else {
        serde_json::Value::Object(serde_json::Map::new())
    };

    let Some(root) = value.as_object_mut() else {
        return Err(CliError::Config {
            reason: t("cli.globalConfigRootMustBeObject").to_string(),
        });
    };
    if root.contains_key("diffTool") {
        return Ok(());
    }
    root.insert(
        "diffTool".to_string(),
        serde_json::Value::String("auto".to_string()),
    );
    write_json_file_atomic(config_path, &value)
}

fn write_json_file_atomic(config_path: &Path, value: &serde_json::Value) -> Result<(), CliError> {
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.cannotCreateGlobalConfigDir",
                &[("error", &error.to_string())],
            ),
        })?;
    }
    let json = serde_json::to_string_pretty(value).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.cannotSerializeGlobalConfig",
            &[("error", &error.to_string())],
        ),
    })?;
    atomic_write_text(config_path, &json).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.cannotWriteGlobalConfig",
            &[("error", &error.to_string())],
        ),
    })
}

fn installed_code_extension_version(command: &str) -> Result<Option<String>, CliError> {
    let mut process = Command::new(command);
    process.args(["--list-extensions", "--show-versions"]);
    if cfg!(target_os = "linux") {
        process.env("DISPLAY", "");
    }
    let output = process.output().map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.cannotReadIdeExtensionList",
            &[("error", &error.to_string())],
        ),
    })?;
    if !output.status.success() {
        return Ok(None);
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_installed_extension_version(&stdout, extension_id()))
}

fn is_jetbrains_plugin_installed(ide_type: &str) -> Result<bool, CliError> {
    Ok(detect_jetbrains_plugin_directories(
        ide_type,
        &home_dir(),
        std::env::var_os("APPDATA").map(PathBuf::from),
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        std::env::consts::OS,
    )
    .into_iter()
    .any(|dir| dir.join(JETBRAINS_PLUGIN_PREFIX).exists()))
}

fn detect_jetbrains_plugin_directories(
    ide_type: &str,
    home_dir: &Path,
    app_data: Option<PathBuf>,
    local_app_data: Option<PathBuf>,
    platform: &str,
) -> Vec<PathBuf> {
    let patterns = jetbrains_directory_patterns(ide_type);
    if patterns.is_empty() {
        return Vec::new();
    }

    let base_dirs = build_common_jetbrains_plugin_base_dirs(
        ide_type,
        home_dir,
        app_data,
        local_app_data,
        platform,
    );
    let mut found = Vec::new();
    for base_dir in base_dirs {
        let Ok(entries) = fs::read_dir(&base_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let entry_name = entry.file_name().to_string_lossy().to_string();
            if !patterns
                .iter()
                .any(|pattern| entry_name.starts_with(pattern))
            {
                continue;
            }
            let entry_path = entry.path();
            if platform == "linux" {
                if entry_path.is_dir() {
                    push_unique_path(&mut found, entry_path);
                }
                continue;
            }
            let plugin_dir = entry_path.join("plugins");
            if plugin_dir.is_dir() {
                push_unique_path(&mut found, plugin_dir);
            }
        }
    }
    found
}

fn build_common_jetbrains_plugin_base_dirs(
    ide_type: &str,
    home_dir: &Path,
    app_data: Option<PathBuf>,
    local_app_data: Option<PathBuf>,
    platform: &str,
) -> Vec<PathBuf> {
    let app_data = app_data.unwrap_or_else(|| home_dir.join("AppData").join("Roaming"));
    let local_app_data = local_app_data.unwrap_or_else(|| home_dir.join("AppData").join("Local"));
    match platform {
        "macos" => {
            let mut dirs = vec![
                home_dir
                    .join("Library")
                    .join("Application Support")
                    .join("JetBrains"),
                home_dir.join("Library").join("Application Support"),
            ];
            if ide_type.eq_ignore_ascii_case("androidstudio") {
                dirs.push(
                    home_dir
                        .join("Library")
                        .join("Application Support")
                        .join("Google"),
                );
            }
            dirs
        }
        "windows" => {
            let mut dirs = vec![
                app_data.join("JetBrains"),
                local_app_data.join("JetBrains"),
                app_data,
            ];
            if ide_type.eq_ignore_ascii_case("androidstudio") {
                dirs.push(local_app_data.join("Google"));
            }
            dirs
        }
        "linux" => {
            let mut dirs = vec![
                home_dir.join(".config").join("JetBrains"),
                home_dir.join(".local").join("share").join("JetBrains"),
            ];
            for pattern in jetbrains_directory_patterns(ide_type) {
                dirs.push(home_dir.join(format!(".{pattern}")));
            }
            if ide_type.eq_ignore_ascii_case("androidstudio") {
                dirs.push(home_dir.join(".config").join("Google"));
            }
            dirs
        }
        _ => Vec::new(),
    }
}

fn jetbrains_directory_patterns(ide_type: &str) -> &'static [&'static str] {
    match ide_type.to_ascii_lowercase().as_str() {
        "pycharm" => &["PyCharm"],
        "intellij" => &["IntelliJIdea", "IdeaIC"],
        "webstorm" => &["WebStorm"],
        "phpstorm" => &["PhpStorm"],
        "rubymine" => &["RubyMine"],
        "clion" => &["CLion"],
        "goland" => &["GoLand"],
        "rider" => &["Rider"],
        "datagrip" => &["DataGrip"],
        "appcode" => &["AppCode"],
        "dataspell" => &["DataSpell"],
        "aqua" => &["Aqua"],
        "gateway" => &["Gateway"],
        "fleet" => &["Fleet"],
        "androidstudio" => &["AndroidStudio"],
        _ => &[],
    }
}

fn push_unique_path(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if !paths.iter().any(|existing| existing == &path) {
        paths.push(path);
    }
}

fn install_from_artifactory(
    command: &str,
    client: &impl ArtifactoryClient,
) -> Result<IdeExtensionActionResult, CliError> {
    let auth_token = read_artifactory_auth_token_from_home()?;
    install_from_artifactory_with_token(command, client, &auth_token)
}

fn install_from_artifactory_with_token(
    command: &str,
    client: &impl ArtifactoryClient,
    auth_token: &str,
) -> Result<IdeExtensionActionResult, CliError> {
    install_from_artifactory_with_token_and_installer(
        command,
        client,
        auth_token,
        &RealIdeVsixInstaller,
    )
}

fn install_from_artifactory_with_token_and_installer(
    command: &str,
    client: &impl ArtifactoryClient,
    auth_token: &str,
    installer: &impl IdeVsixInstaller,
) -> Result<IdeExtensionActionResult, CliError> {
    if auth_token.trim().is_empty() {
        return Err(CliError::Config {
            reason: t("cli.missingArtifactoryNpmAuthToken").to_string(),
        });
    }

    let version_body = client.get_text(ARTIFACTORY_STABLE_VERSION_URL, auth_token)?;
    let version = version_body.trim();
    if version.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.artifactoryStableVersionResponseEmpty").to_string(),
        });
    }

    let vsix_url = artifactory_vsix_url(version);
    let vsix_bytes = client.get_bytes(&vsix_url, auth_token)?;
    let temp_path = artifactory_temp_vsix_path(version);
    atomic_write_bytes(&temp_path, &vsix_bytes).map_err(|error| CliError::Config {
        reason: t_with_params("cli.cannotWriteTempVsix", &[("error", &error.to_string())]),
    })?;

    let temp_path_text = temp_path.to_string_lossy().to_string();
    let result = installer.install_vsix(command, &temp_path_text, version);
    let _ = fs::remove_file(&temp_path);
    result
}

fn read_artifactory_auth_token_from_home() -> Result<String, CliError> {
    let npmrc_path = home_dir().join(".npmrc");
    let content = fs::read_to_string(&npmrc_path).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.cannotReadNpmAuthentication",
            &[("error", &error.to_string())],
        ),
    })?;
    parse_artifactory_auth_token(&content).ok_or_else(|| CliError::Config {
        reason: t("cli.missingArtifactoryNpmAuthToken").to_string(),
    })
}

fn parse_artifactory_auth_token(npmrc_content: &str) -> Option<String> {
    npmrc_content.lines().find_map(|line| {
        line.trim()
            .strip_prefix("//artifactory.infra.ant.dev/artifactory/api/npm/npm-all/:_authToken=")
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .map(str::to_string)
    })
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn artifactory_vsix_url(version: &str) -> String {
    format!("{ARTIFACTORY_RELEASE_BASE_URL}/{version}/poem-code.vsix")
}

fn artifactory_temp_vsix_path(version: &str) -> PathBuf {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    poem_config::cache_migration::temporary_directory()
        .join(format!("poem-code-{version}-{millis}.vsix"))
}

fn parse_installed_extension_version(stdout: &str, target_extension_id: &str) -> Option<String> {
    stdout.lines().find_map(|line| {
        let (extension_id, version) = line.trim().split_once('@')?;
        if extension_id == target_extension_id && !version.trim().is_empty() {
            Some(version.trim().to_string())
        } else {
            None
        }
    })
}

fn version_is_older(installed: &str, bundled: &str) -> bool {
    parse_version_parts(installed) < parse_version_parts(bundled)
}

fn parse_version_parts(version: &str) -> Vec<u64> {
    version
        .split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect()
}

fn run_code_family_extension_command(
    ide_type: &str,
    args: &[&str],
    success_version: Option<String>,
) -> Result<IdeExtensionActionResult, CliError> {
    let command = ide_cli_command(ide_type);
    run_code_command_with_args(&command, args, success_version)
}

fn run_code_command_with_args(
    command: &str,
    args: &[&str],
    success_version: Option<String>,
) -> Result<IdeExtensionActionResult, CliError> {
    let mut process = Command::new(command);
    process.args(args);
    if cfg!(target_os = "linux") {
        process.env("DISPLAY", "");
    }
    let output = process.output().map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.cannotExecuteCommand",
            &[("command", command), ("error", &error.to_string())],
        ),
    })?;
    if output.status.success() {
        Ok(IdeExtensionActionResult {
            success: true,
            version: success_version,
            message: None,
        })
    } else {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        Ok(IdeExtensionActionResult {
            success: false,
            version: None,
            message: Some(format!(
                "exit={}; stdout={}; stderr={}",
                output.status.code().unwrap_or(-1),
                stdout.trim(),
                stderr.trim()
            )),
        })
    }
}

trait ArtifactoryClient {
    fn get_text(&self, url: &str, auth_token: &str) -> Result<String, CliError>;
    fn get_bytes(&self, url: &str, auth_token: &str) -> Result<Vec<u8>, CliError>;
}

trait IdeVsixInstaller {
    fn install_vsix(
        &self,
        command: &str,
        vsix_path: &str,
        version: &str,
    ) -> Result<IdeExtensionActionResult, CliError>;
}

struct RealArtifactoryClient;

struct RealIdeVsixInstaller;

impl ArtifactoryClient for RealArtifactoryClient {
    fn get_text(&self, url: &str, auth_token: &str) -> Result<String, CliError> {
        let response = reqwest::blocking::Client::new()
            .get(url)
            .bearer_auth(auth_token)
            .send()
            .map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.ide.fetchVersionFailed",
                    &[("error", error.to_string().as_str())],
                ),
            })?
            .error_for_status()
            .map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.ide.fetchVersionFailed",
                    &[("error", error.to_string().as_str())],
                ),
            })?;
        response.text().map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.ide.readArtifactoryFailed",
                &[("error", error.to_string().as_str())],
            ),
        })
    }

    fn get_bytes(&self, url: &str, auth_token: &str) -> Result<Vec<u8>, CliError> {
        let response = reqwest::blocking::Client::new()
            .get(url)
            .bearer_auth(auth_token)
            .send()
            .map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.ide.downloadVsixFailed",
                    &[("error", error.to_string().as_str())],
                ),
            })?
            .error_for_status()
            .map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.ide.downloadVsixFailed",
                    &[("error", error.to_string().as_str())],
                ),
            })?;
        response
            .bytes()
            .map(|bytes| bytes.to_vec())
            .map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.ide.readVsixFailed",
                    &[("error", error.to_string().as_str())],
                ),
            })
    }
}

impl IdeVsixInstaller for RealIdeVsixInstaller {
    fn install_vsix(
        &self,
        command: &str,
        vsix_path: &str,
        version: &str,
    ) -> Result<IdeExtensionActionResult, CliError> {
        run_code_command_with_args(
            command,
            &["--force", "--install-extension", vsix_path],
            Some(version.to_string()),
        )
    }
}

const ARTIFACTORY_RELEASE_BASE_URL: &str = "https://artifactory.infra.ant.dev/artifactory/armorcode-poem-code-internal/poem-vscode-releases";
const ARTIFACTORY_STABLE_VERSION_URL: &str = "https://artifactory.infra.ant.dev/artifactory/armorcode-poem-code-internal/poem-vscode-releases/stable";

const IDE_DEFINITIONS: &[IdeDefinition] = &[
    IdeDefinition {
        ide_type: "cursor",
        display_name: "Cursor",
        kind: IdeKind::CodeFamily,
        process_keywords_windows: &["cursor.exe"],
        process_keywords_unix: &["cursor"],
        aliases: &["cursor"],
    },
    IdeDefinition {
        ide_type: "windsurf",
        display_name: "Windsurf",
        kind: IdeKind::CodeFamily,
        process_keywords_windows: &["windsurf.exe"],
        process_keywords_unix: &["windsurf"],
        aliases: &["windsurf"],
    },
    IdeDefinition {
        ide_type: "vscode",
        display_name: "VS Code",
        kind: IdeKind::CodeFamily,
        process_keywords_windows: &["code.exe"],
        process_keywords_unix: &["visual studio code", "code helper", " code "],
        aliases: &["vscode", "code", "visualstudiocode"],
    },
    IdeDefinition {
        ide_type: "intellij",
        display_name: "IntelliJ IDEA",
        kind: IdeKind::JetBrains,
        process_keywords_windows: &["idea64.exe"],
        process_keywords_unix: &["intellij", "idea"],
        aliases: &["intellij", "idea", "intellijidea"],
    },
    IdeDefinition {
        ide_type: "pycharm",
        display_name: "PyCharm",
        kind: IdeKind::JetBrains,
        process_keywords_windows: &["pycharm64.exe"],
        process_keywords_unix: &["pycharm"],
        aliases: &["pycharm"],
    },
    IdeDefinition {
        ide_type: "webstorm",
        display_name: "WebStorm",
        kind: IdeKind::JetBrains,
        process_keywords_windows: &["webstorm64.exe"],
        process_keywords_unix: &["webstorm"],
        aliases: &["webstorm"],
    },
    IdeDefinition {
        ide_type: "phpstorm",
        display_name: "PhpStorm",
        kind: IdeKind::JetBrains,
        process_keywords_windows: &["phpstorm64.exe"],
        process_keywords_unix: &["phpstorm"],
        aliases: &["phpstorm"],
    },
    IdeDefinition {
        ide_type: "rubymine",
        display_name: "RubyMine",
        kind: IdeKind::JetBrains,
        process_keywords_windows: &["rubymine64.exe"],
        process_keywords_unix: &["rubymine"],
        aliases: &["rubymine"],
    },
    IdeDefinition {
        ide_type: "clion",
        display_name: "CLion",
        kind: IdeKind::JetBrains,
        process_keywords_windows: &["clion64.exe"],
        process_keywords_unix: &["clion"],
        aliases: &["clion"],
    },
    IdeDefinition {
        ide_type: "goland",
        display_name: "GoLand",
        kind: IdeKind::JetBrains,
        process_keywords_windows: &["goland64.exe"],
        process_keywords_unix: &["goland"],
        aliases: &["goland"],
    },
    IdeDefinition {
        ide_type: "rider",
        display_name: "Rider",
        kind: IdeKind::JetBrains,
        process_keywords_windows: &["rider64.exe"],
        process_keywords_unix: &["rider"],
        aliases: &["rider"],
    },
    IdeDefinition {
        ide_type: "datagrip",
        display_name: "DataGrip",
        kind: IdeKind::JetBrains,
        process_keywords_windows: &["datagrip64.exe"],
        process_keywords_unix: &["datagrip"],
        aliases: &["datagrip"],
    },
    IdeDefinition {
        ide_type: "appcode",
        display_name: "AppCode",
        kind: IdeKind::JetBrains,
        process_keywords_windows: &["appcode.exe"],
        process_keywords_unix: &["appcode"],
        aliases: &["appcode"],
    },
    IdeDefinition {
        ide_type: "dataspell",
        display_name: "DataSpell",
        kind: IdeKind::JetBrains,
        process_keywords_windows: &["dataspell64.exe"],
        process_keywords_unix: &["dataspell"],
        aliases: &["dataspell"],
    },
    IdeDefinition {
        ide_type: "aqua",
        display_name: "Aqua",
        kind: IdeKind::JetBrains,
        process_keywords_windows: &["aqua64.exe"],
        process_keywords_unix: &[],
        aliases: &["aqua"],
    },
    IdeDefinition {
        ide_type: "gateway",
        display_name: "Gateway",
        kind: IdeKind::JetBrains,
        process_keywords_windows: &["gateway64.exe"],
        process_keywords_unix: &[],
        aliases: &["gateway"],
    },
    IdeDefinition {
        ide_type: "fleet",
        display_name: "Fleet",
        kind: IdeKind::JetBrains,
        process_keywords_windows: &["fleet.exe"],
        process_keywords_unix: &[],
        aliases: &["fleet"],
    },
    IdeDefinition {
        ide_type: "androidstudio",
        display_name: "Android Studio",
        kind: IdeKind::JetBrains,
        process_keywords_windows: &["studio64.exe"],
        process_keywords_unix: &["android-studio"],
        aliases: &["androidstudio", "android"],
    },
];

fn render_disconnect(context: &mut CliContext) -> Result<String, CliError> {
    let summary = ide_runtime::disconnect_ide_runtime(context)?;
    if summary.had_server {
        Ok(format!(
            "ide: disconnected\naction=disconnect\nname={}",
            summary.ide_name.unwrap_or_else(|| "IDE".to_string())
        ))
    } else {
        Err(CliError::Config {
            reason: "ide: disconnected\naction=disconnect\nmessage=No IDE selected.".to_string(),
        })
    }
}

fn current_ide_summary(context: &CliContext) -> Option<poem_mcp::ConnectedIdeClientSummary> {
    let manager = context.mcp_server_manager.as_ref()?;
    let manager = manager.lock().ok()?;
    connected_ide_client_summary(&manager, None)
}

fn has_tool_in_manager(context: &CliContext, tool_name: &str) -> bool {
    let Some(manager) = context.mcp_server_manager.as_ref() else {
        return false;
    };
    let Ok(manager) = manager.lock() else {
        return false;
    };
    manager
        .get_server(IDE_MCP_SERVER_NAME)
        .is_some_and(|server| server.tools.iter().any(|tool| tool == tool_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_mcp::{McpServerConfig, McpServerManager, ServerState};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    struct TestIdeOpener {
        success: bool,
    }

    struct TestIdeExtensionManager {
        running: Vec<&'static IdeDefinition>,
        install_result: IdeExtensionActionResult,
        uninstall_result: IdeExtensionActionResult,
    }

    struct TestArtifactoryClient {
        version_body: String,
        vsix_bytes: Vec<u8>,
    }

    struct TestIdeVsixInstaller {
        expected_bytes: Vec<u8>,
        installed_path: Arc<Mutex<Option<PathBuf>>>,
    }

    struct TestDiffToolConfigPersister {
        calls: Arc<Mutex<usize>>,
        error: Option<String>,
    }

    impl IdeOpener for TestIdeOpener {
        fn open(&self, _target_path: &Path) -> Result<bool, CliError> {
            Ok(self.success)
        }
    }

    impl IdeExtensionManager for TestIdeExtensionManager {
        fn detect_running_ides(&self) -> Result<Vec<&'static IdeDefinition>, CliError> {
            Ok(self.running.clone())
        }

        fn install_extension(&self, _ide_type: &str) -> Result<IdeExtensionActionResult, CliError> {
            Ok(self.install_result.clone())
        }

        fn uninstall_extension(
            &self,
            _ide_type: &str,
        ) -> Result<IdeExtensionActionResult, CliError> {
            Ok(self.uninstall_result.clone())
        }
    }

    impl ArtifactoryClient for TestArtifactoryClient {
        fn get_text(&self, url: &str, auth_token: &str) -> Result<String, CliError> {
            assert_eq!(url, ARTIFACTORY_STABLE_VERSION_URL);
            assert_eq!(auth_token, "token-123");
            Ok(self.version_body.clone())
        }

        fn get_bytes(&self, url: &str, auth_token: &str) -> Result<Vec<u8>, CliError> {
            assert_eq!(
                url,
                "https://artifactory.infra.ant.dev/artifactory/armorcode-poem-code-internal/poem-vscode-releases/1.2.3/poem-code.vsix"
            );
            assert_eq!(auth_token, "token-123");
            Ok(self.vsix_bytes.clone())
        }
    }

    impl IdeVsixInstaller for TestIdeVsixInstaller {
        fn install_vsix(
            &self,
            command: &str,
            vsix_path: &str,
            version: &str,
        ) -> Result<IdeExtensionActionResult, CliError> {
            assert_eq!(command, "code");
            assert_eq!(version, "1.2.3");
            let path = PathBuf::from(vsix_path);
            assert_eq!(std::fs::read(&path).unwrap(), self.expected_bytes);
            *self.installed_path.lock().unwrap() = Some(path);
            Ok(IdeExtensionActionResult {
                success: true,
                version: Some(version.to_string()),
                message: None,
            })
        }
    }

    impl DiffToolConfigPersister for TestDiffToolConfigPersister {
        fn persist_diff_tool_auto_if_unset(&self) -> Result<(), CliError> {
            *self.calls.lock().unwrap() += 1;
            if let Some(error) = &self.error {
                return Err(CliError::Config {
                    reason: error.clone(),
                });
            }
            Ok(())
        }
    }

    fn test_diff_tool_persister() -> (TestDiffToolConfigPersister, Arc<Mutex<usize>>) {
        let calls = Arc::new(Mutex::new(0));
        (
            TestDiffToolConfigPersister {
                calls: calls.clone(),
                error: None,
            },
            calls,
        )
    }

    fn failing_diff_tool_persister(
        reason: &str,
    ) -> (TestDiffToolConfigPersister, Arc<Mutex<usize>>) {
        let calls = Arc::new(Mutex::new(0));
        (
            TestDiffToolConfigPersister {
                calls: calls.clone(),
                error: Some(reason.to_string()),
            },
            calls,
        )
    }

    fn test_extension_manager(running: Vec<&'static IdeDefinition>) -> TestIdeExtensionManager {
        TestIdeExtensionManager {
            running,
            install_result: IdeExtensionActionResult {
                success: true,
                version: Some("1.2.3".to_string()),
                message: None,
            },
            uninstall_result: IdeExtensionActionResult {
                success: true,
                version: None,
                message: None,
            },
        }
    }

    fn test_temp_root(prefix: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{prefix}-{nonce}"))
    }

    fn detected_ide(name: &str, port: u16, is_valid: bool) -> DetectedIdeInfo {
        DetectedIdeInfo {
            name: name.to_string(),
            url: format!("ws://127.0.0.1:{port}"),
            workspace_folders: vec!["/repo".to_string()],
            port,
            is_valid,
            auth_token: None,
            ide_running_in_windows: false,
        }
    }

    fn ide_definition(ide_type: &str) -> &'static IdeDefinition {
        parse_ide_type(ide_type).unwrap()
    }

    #[test]
    fn ide_default_status_reports_disconnected() {
        let mut context = CliContext::snapshot();
        let result = render_ide(&mut context, None).unwrap();
        assert!(result.contains("ide: status"));
        assert!(result.contains("connected=false"));
    }

    #[test]
    fn ide_status_reports_connected_manager() {
        let mut manager = McpServerManager::new();
        manager.add_server(McpServerConfig::stdio("ide", "mcp-ide").with_env("ideName", "Cursor"));
        let server = manager.get_server_mut("ide").unwrap();
        server.set_state(ServerState::Ready);
        server.tools = vec!["openDiff".to_string(), "close_tab".to_string()];
        let mut context =
            CliContext::snapshot().with_mcp_server_manager(Arc::new(Mutex::new(manager)));

        let result = render_ide(&mut context, Some("status")).unwrap();

        assert!(result.contains("connected=true"));
        assert!(result.contains("name=Cursor"));
        assert!(result.contains("openDiff=true"));
        assert!(result.contains("close_tab=true"));
    }

    #[test]
    fn ide_disconnect_removes_ide_server() {
        let mut manager = McpServerManager::new();
        manager.add_server(McpServerConfig::stdio("ide", "mcp-ide").with_env("ideName", "VS Code"));
        let manager = Arc::new(Mutex::new(manager));
        let mut context = CliContext::snapshot().with_mcp_server_manager(manager.clone());

        let result = render_ide(&mut context, Some("disconnect")).unwrap();

        assert!(result.contains("ide: disconnected"));
        assert!(manager.lock().unwrap().get_server("ide").is_none());
    }

    #[test]
    fn ide_disconnect_without_selected_ide_is_error_not_success_text() {
        let mut context = CliContext::snapshot();
        let error = render_ide(&mut context, Some("disconnect")).unwrap_err();
        let message = error.to_string();

        assert!(message.contains("ide: disconnected"));
        assert!(message.contains("message=No IDE selected."));
    }

    #[test]
    fn ide_open_reports_no_available_ide() {
        let error = render_open_with_candidates(
            &[],
            None,
            &PathBuf::from("repo"),
            "project",
            &TestIdeOpener { success: true },
        )
        .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("No IDEs with Poem Code extension detected.")
        );
    }

    #[test]
    fn ide_open_single_code_family_launches_code() {
        let ides = vec![detected_ide("Cursor", 48123, true)];
        let result = render_open_with_candidates(
            &ides,
            None,
            &PathBuf::from("repo"),
            "project",
            &TestIdeOpener { success: true },
        )
        .unwrap();

        assert!(result.contains("Opened project in Cursor."));
        assert!(result.contains("path=repo"));
    }

    #[test]
    fn ide_open_code_family_reports_launch_failure() {
        let ides = vec![detected_ide("VS Code", 48123, true)];
        let error = render_open_with_candidates(
            &ides,
            None,
            &PathBuf::from("repo"),
            "project",
            &TestIdeOpener { success: false },
        )
        .unwrap_err();

        assert!(error.to_string().contains("Failed to open VS Code: repo"));
    }

    #[test]
    fn ide_open_non_code_family_fails_closed_instead_of_manual_success() {
        let ides = vec![detected_ide("IntelliJ IDEA", 48123, true)];
        let error = render_open_with_candidates(
            &ides,
            None,
            &PathBuf::from("repo"),
            "project",
            &TestIdeOpener { success: true },
        )
        .unwrap_err();
        let result = error.to_string();

        assert!(result.contains("ide open: fail-closed"));
        assert!(result.contains("ide=IntelliJ IDEA"));
        assert!(result.contains("target=repo"));
        assert!(result.contains("did not open"));
    }

    #[test]
    fn ide_open_multiple_fails_closed_with_selector_model() {
        // 本测试断言旧 TS 英文文案，必须显式固定线程 locale，
        // 否则依赖全局单例被其他测试先行修改，串行执行时会失败。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let ides = vec![
            detected_ide("VS Code", 48123, true),
            detected_ide("Cursor", 48124, true),
        ];
        let error = render_open_with_candidates(
            &ides,
            None,
            &PathBuf::from("repo"),
            "project",
            &TestIdeOpener { success: true },
        )
        .unwrap_err();
        let result = error.to_string();

        assert!(result.contains("ide: open"));
        assert!(result.contains("multiple=true"));
        assert!(result.contains("selector_title=Select IDE to open"));
        assert!(result.contains("cancel_message=Exited without opening IDE"));
        assert!(result.contains("option\tvalue=48123\tlabel=VS Code\tdescription="));
        assert!(result.contains("option\tvalue=48124\tlabel=Cursor\tdescription="));
        assert!(result.contains("Use /ide open <port>"));
        assert!(result.contains("ide open: fail-closed"));
        assert!(result.contains("does not treat selector model text as having opened IDE"));
    }

    #[test]
    fn ide_open_selector_model_defaults_to_first_ide() {
        // 本测试断言旧 TS 英文文案，必须显式固定线程 locale，
        // 否则依赖全局单例被其他测试先行修改，串行执行时会失败。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let ides = vec![
            detected_ide("VS Code", 48123, true),
            detected_ide("Cursor", 48124, true),
        ];

        let model = IdeSelectorModel::open(&ides);

        assert_eq!(model.title, "Select IDE to open");
        assert_eq!(model.cancel_message, "Exited without opening IDE");
        assert_eq!(model.default_value.as_deref(), Some("48123"));
        assert_eq!(
            model.options,
            vec![
                IdeSelectorOption {
                    value: "48123".to_string(),
                    label: "VS Code".to_string(),
                    description: None,
                },
                IdeSelectorOption {
                    value: "48124".to_string(),
                    label: "Cursor".to_string(),
                    description: None,
                },
            ]
        );
    }

    #[test]
    fn ide_connect_selector_includes_none_and_duplicate_workspace_descriptions() {
        // 本测试断言旧 TS 英文文案，必须显式固定线程 locale，
        // 否则依赖全局单例被其他测试先行修改，串行执行时会失败。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let available = vec![
            DetectedIdeInfo {
                name: "VS Code".to_string(),
                url: "ws://127.0.0.1:48123".to_string(),
                workspace_folders: vec!["/repo-a".to_string()],
                port: 48123,
                is_valid: true,
                auth_token: None,
                ide_running_in_windows: false,
            },
            DetectedIdeInfo {
                name: "VS Code".to_string(),
                url: "ws://127.0.0.1:48124".to_string(),
                workspace_folders: vec!["/repo-b".to_string()],
                port: 48124,
                is_valid: true,
                auth_token: None,
                ide_running_in_windows: false,
            },
            DetectedIdeInfo {
                name: "Cursor".to_string(),
                url: "ws://127.0.0.1:48125".to_string(),
                workspace_folders: vec!["/repo-c".to_string()],
                port: 48125,
                is_valid: true,
                auth_token: None,
                ide_running_in_windows: false,
            },
        ];
        let unavailable = vec![DetectedIdeInfo {
            name: "IntelliJ IDEA".to_string(),
            url: "ws://127.0.0.1:48126".to_string(),
            workspace_folders: vec!["/other".to_string()],
            port: 48126,
            is_valid: false,
            auth_token: None,
            ide_running_in_windows: false,
        }];

        let model = IdeSelectorModel::connect(&available, &unavailable, Some(&available[1]));

        assert_eq!(model.title, "Select IDE");
        assert_eq!(model.subtitle.as_deref(), Some("Connect to IDE"));
        assert_eq!(model.cancel_message, "IDE selection cancelled");
        assert_eq!(model.default_value.as_deref(), Some("48124"));
        assert_eq!(model.options.len(), 4);
        assert_eq!(model.options[0].description.as_deref(), Some("/repo-a"));
        assert_eq!(model.options[1].description.as_deref(), Some("/repo-b"));
        assert_eq!(model.options[2].description, None);
        assert_eq!(model.options[3].value, IDE_NONE_OPTION_VALUE);
        assert_eq!(model.unavailable_messages, vec!["IntelliJ IDEA: /other"]);
    }

    #[test]
    fn ide_open_port_selects_matching_candidate() {
        let ides = vec![
            detected_ide("VS Code", 48123, true),
            detected_ide("Cursor", 48124, true),
        ];
        let result = render_open_with_candidates(
            &ides,
            Some("48124"),
            &PathBuf::from("repo"),
            "project",
            &TestIdeOpener { success: true },
        )
        .unwrap();

        assert!(result.contains("Opened project in Cursor."));
    }

    #[test]
    fn ide_open_rejects_unknown_port() {
        let ides = vec![detected_ide("Cursor", 48124, true)];
        let error = render_open_with_candidates(
            &ides,
            Some("48125"),
            &PathBuf::from("repo"),
            "project",
            &TestIdeOpener { success: true },
        )
        .unwrap_err();

        assert!(matches!(error, CliError::Config { .. }));
    }

    #[test]
    fn ide_install_explicit_code_family_installs_extension() {
        let manager = test_extension_manager(Vec::new());
        let (persister, _) = test_diff_tool_persister();
        let mut context = CliContext::snapshot();
        let result = render_install(&mut context, Some("cursor"), &manager, &persister).unwrap();

        assert!(result.contains("ide: installed"));
        assert!(result.contains("action=install"));
        assert!(result.contains("ide=Cursor"));
        assert!(result.contains("extension=poemai.poem-code"));
        assert!(result.contains("version=1.2.3"));
    }

    #[test]
    fn ide_install_autodetects_single_running_ide() {
        let manager = test_extension_manager(vec![ide_definition("windsurf")]);
        let (persister, _) = test_diff_tool_persister();
        let mut context = CliContext::snapshot();
        let result = render_install(&mut context, None, &manager, &persister).unwrap();

        assert!(result.contains("ide: installed"));
        assert!(result.contains("ide=Windsurf"));
    }

    #[test]
    fn ide_install_multiple_running_ides_requires_explicit_choice() {
        // 本测试断言旧 TS 英文文案，必须显式固定线程 locale，
        // 否则依赖全局单例被其他测试先行修改，串行执行时会失败。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let manager =
            test_extension_manager(vec![ide_definition("vscode"), ide_definition("cursor")]);
        let (persister, _) = test_diff_tool_persister();
        let mut context = CliContext::snapshot();
        let error = render_install(&mut context, None, &manager, &persister).unwrap_err();

        let CliError::Config { reason } = error else {
            panic!("expected config error");
        };
        assert!(reason.contains("/ide install <ide>"));
        assert!(reason.contains("selector_title=Select IDE to install extension"));
        assert!(reason.contains("cancel_message=No IDE selected."));
        assert!(reason.contains("option\tvalue=vscode\tlabel=VS Code\tdescription="));
        assert!(reason.contains("option\tvalue=cursor\tlabel=Cursor\tdescription="));
    }

    #[test]
    fn ide_running_extension_selector_uses_display_names_and_default() {
        // 本测试断言旧 TS 英文文案，必须显式固定线程 locale，
        // 否则依赖全局单例被其他测试先行修改，串行执行时会失败。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let running = vec![ide_definition("windsurf"), ide_definition("pycharm")];

        let model = IdeSelectorModel::running_extension("install", &running);

        assert_eq!(model.title, "Select IDE to install extension");
        assert_eq!(model.cancel_message, "No IDE selected.");
        assert_eq!(model.default_value.as_deref(), Some("windsurf"));
        assert_eq!(
            model.options,
            vec![
                IdeSelectorOption {
                    value: "windsurf".to_string(),
                    label: "Windsurf".to_string(),
                    description: None,
                },
                IdeSelectorOption {
                    value: "pycharm".to_string(),
                    label: "PyCharm".to_string(),
                    description: None,
                },
            ]
        );
    }

    #[test]
    fn ide_running_extension_selector_cancel_message_matches_legacy_install() {
        // 本测试断言旧 TS 英文文案，必须显式固定线程 locale，
        // 否则依赖全局单例被其他测试先行修改，串行执行时会失败。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let running = vec![ide_definition("vscode"), ide_definition("cursor")];

        let model = IdeSelectorModel::running_extension("install", &running);

        assert_eq!(model.title, "Select IDE to install extension");
        assert_eq!(model.cancel_message, "No IDE selected.");
        assert_eq!(model.default_value.as_deref(), Some("vscode"));
    }

    #[test]
    fn workspace_folder_formatter_truncates_with_ellipsis() {
        let folders = vec![
            "/very/long/workspace/path/a".to_string(),
            "/very/long/workspace/path/b".to_string(),
        ];

        assert_eq!(format_workspace_folders(&folders, 16), "/very/long/wo...");
    }

    #[test]
    fn ide_install_jetbrains_fails_closed_instead_of_manual_success() {
        let manager = test_extension_manager(Vec::new());
        let (persister, _) = test_diff_tool_persister();
        let mut context = CliContext::snapshot();
        let error =
            render_install(&mut context, Some("intellij"), &manager, &persister).unwrap_err();
        let result = error.to_string();

        assert!(result.contains("ide: fail-closed"));
        assert!(result.contains("action=install"));
        assert!(result.contains("ide=IntelliJ IDEA"));
        assert!(result.contains("poem-code-jetbrains"));
        assert!(result.contains("did not install"));
    }

    #[test]
    fn ide_install_reports_failure_without_faking_success() {
        let manager = TestIdeExtensionManager {
            running: Vec::new(),
            install_result: IdeExtensionActionResult {
                success: false,
                version: None,
                message: Some("cli failed".to_string()),
            },
            uninstall_result: IdeExtensionActionResult {
                success: true,
                version: None,
                message: None,
            },
        };
        let (persister, _) = test_diff_tool_persister();
        let mut context = CliContext::snapshot();
        let error = render_install(&mut context, Some("vscode"), &manager, &persister).unwrap_err();
        let result = error.to_string();

        assert!(result.contains("ide: failed"));
        assert!(result.contains("action=install"));
        assert!(result.contains("message=cli failed"));
    }

    #[test]
    fn ide_install_success_sets_diff_tool_auto_when_unset() {
        let manager = test_extension_manager(Vec::new());
        let (persister, calls) = test_diff_tool_persister();
        let mut context = CliContext::snapshot();
        context.config.remove("diffTool");

        let result = render_install(&mut context, Some("cursor"), &manager, &persister).unwrap();

        assert!(result.contains("ide: installed"));
        assert_eq!(
            context.config.get("diffTool").map(String::as_str),
            Some("auto")
        );
        assert_eq!(*calls.lock().unwrap(), 1);
    }

    #[test]
    fn ide_install_does_not_set_diff_tool_auto_when_persistence_fails() {
        let manager = test_extension_manager(Vec::new());
        let (persister, calls) = failing_diff_tool_persister("diffTool persist failed");
        let mut context = CliContext::snapshot();
        context.config.remove("diffTool");

        let error = render_install(&mut context, Some("cursor"), &manager, &persister).unwrap_err();

        assert!(error.to_string().contains("diffTool persist failed"));
        assert!(!context.config.contains_key("diffTool"));
        assert_eq!(*calls.lock().unwrap(), 1);
    }

    #[test]
    fn ide_install_success_does_not_override_existing_diff_tool() {
        let manager = test_extension_manager(Vec::new());
        let (persister, calls) = test_diff_tool_persister();
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("diffTool".to_string(), "terminal".to_string());

        let result = render_install(&mut context, Some("cursor"), &manager, &persister).unwrap();

        assert!(result.contains("ide: installed"));
        assert_eq!(
            context.config.get("diffTool").map(String::as_str),
            Some("terminal")
        );
        assert_eq!(*calls.lock().unwrap(), 0);
    }

    #[test]
    fn ide_install_failure_does_not_set_diff_tool_auto() {
        let manager = TestIdeExtensionManager {
            running: Vec::new(),
            install_result: IdeExtensionActionResult {
                success: false,
                version: None,
                message: Some("cli failed".to_string()),
            },
            uninstall_result: IdeExtensionActionResult {
                success: true,
                version: None,
                message: None,
            },
        };
        let (persister, calls) = test_diff_tool_persister();
        let mut context = CliContext::snapshot();
        context.config.remove("diffTool");

        let error = render_install(&mut context, Some("vscode"), &manager, &persister).unwrap_err();
        let result = error.to_string();

        assert!(result.contains("ide: failed"));
        assert!(!context.config.contains_key("diffTool"));
        assert_eq!(*calls.lock().unwrap(), 0);
    }

    #[test]
    fn ide_onboarding_model_matches_legacy_vscode_text() {
        // 本测试断言旧 TS 英文文案，必须显式固定线程 locale，
        // 否则依赖全局单例被其他测试先行修改，串行执行时会失败。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let status = IdeExtensionInstallationStatus::installed("vscode", Some("1.2.3".to_string()));

        let model = build_ide_onboarding_model(Some(&status), None, false);

        assert_eq!(model.title, "✻ Welcome to Poem Code for VS Code");
        assert_eq!(
            model.subtitle.as_deref(),
            Some("installed extension v1.2.3")
        );
        assert!(
            model
                .bullets
                .contains(&"Poem has context of ⧉ open files and ⧉ selected lines".to_string())
        );
        assert!(model.bullets.contains(
            &"Review Poem Code's changes +11 -22 in the comfort of your IDE".to_string()
        ));
        assert!(
            model
                .bullets
                .contains(&"Ctrl+Alt+K to reference files or lines in your input".to_string())
        );
        assert_eq!(model.footer, "Press Enter to continue");
    }

    #[test]
    fn ide_onboarding_model_uses_jetbrains_plugin_and_macos_shortcut() {
        // 本测试断言旧 TS 英文文案，必须显式固定线程 locale，
        // 否则依赖全局单例被其他测试先行修改，串行执行时会失败。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let status =
            IdeExtensionInstallationStatus::installed("intellij", Some("0.9.0".to_string()));

        let model = build_ide_onboarding_model(Some(&status), None, true);

        assert_eq!(model.title, "✻ Welcome to Poem Code for IntelliJ IDEA");
        assert_eq!(model.subtitle.as_deref(), Some("installed plugin v0.9.0"));
        assert!(
            model
                .bullets
                .contains(&"Cmd+Option+K to reference files or lines in your input".to_string())
        );
    }

    #[test]
    fn ide_status_properties_report_install_error() {
        let status = IdeExtensionInstallationStatus::failed("cursor", "cli failed");

        let properties = build_ide_status_properties(None, Some(&status));

        assert_eq!(properties.len(), 1);
        assert_eq!(properties[0].label, "IDE");
        assert!(
            properties[0]
                .value
                .contains("✖ Error installing Cursor extension: cli failed")
        );
        assert!(
            properties[0]
                .value
                .contains("Please restart your IDE and try again.")
        );
    }

    #[test]
    fn ide_status_properties_report_connected_version_mismatch() {
        let status =
            IdeExtensionInstallationStatus::installed("windsurf", Some("1.2.3".to_string()));
        let client = ConnectedIdeStatus {
            connected: true,
            ide_name: Some("Windsurf"),
            server_version: Some("1.2.2"),
        };

        let properties = build_ide_status_properties(Some(client), Some(&status));

        assert_eq!(
            properties[0].value,
            "Connected to Windsurf extension version 1.2.3 (server version: 1.2.2)"
        );
    }

    #[test]
    fn ide_status_notification_model_matches_legacy_install_error_priority() {
        let status = IdeExtensionInstallationStatus::failed("vscode", "cli failed");

        let model = build_ide_status_notification_model(
            Some(&status),
            Some(IdeConnectionIndicatorStatus::Disconnected),
            Some("VS Code"),
            None,
            false,
            false,
            false,
            0,
        );

        assert!(model.show_install_error);
        assert!(!model.show_jetbrains_info);
        assert!(!model.show_disconnected);
        assert!(!model.show_hint);
    }

    #[test]
    fn ide_status_notification_model_matches_legacy_jetbrains_info() {
        let status = IdeExtensionInstallationStatus::installed("pycharm", None);

        let model = build_ide_status_notification_model(
            Some(&status),
            None,
            None,
            None,
            false,
            false,
            false,
            0,
        );

        assert!(!model.show_install_error);
        assert!(model.show_jetbrains_info);
        assert!(!model.show_disconnected);
        assert!(!model.show_hint);
    }

    #[test]
    fn ide_status_notification_model_limits_external_terminal_hint() {
        let model =
            build_ide_status_notification_model(None, None, None, None, false, false, false, 4);
        assert!(model.show_hint);

        let capped =
            build_ide_status_notification_model(None, None, None, None, false, false, false, 5);
        assert!(!capped.show_hint);
    }

    #[test]
    fn ide_uninstall_explicit_code_family_uninstalls_extension() {
        let manager = test_extension_manager(Vec::new());
        let result = render_uninstall(Some("vscode"), &manager).unwrap();

        assert!(result.contains("ide: uninstalled"));
        assert!(result.contains("action=uninstall"));
        assert!(result.contains("ide=VS Code"));
        assert!(result.contains("extension=poemai.poem-code"));
    }

    #[test]
    fn ide_uninstall_failure_is_error_not_success_text() {
        let manager = TestIdeExtensionManager {
            running: Vec::new(),
            install_result: IdeExtensionActionResult {
                success: true,
                version: None,
                message: None,
            },
            uninstall_result: IdeExtensionActionResult {
                success: false,
                version: None,
                message: Some("uninstall cli failed".to_string()),
            },
        };
        let error = render_uninstall(Some("vscode"), &manager).unwrap_err();
        let message = error.to_string();

        assert!(message.contains("ide: failed"));
        assert!(message.contains("action=uninstall"));
        assert!(message.contains("message=uninstall cli failed"));
    }

    #[test]
    fn ide_uninstall_jetbrains_fails_closed_instead_of_manual_success() {
        let manager = test_extension_manager(Vec::new());
        let error = render_uninstall(Some("pycharm"), &manager).unwrap_err();
        let result = error.to_string();

        assert!(result.contains("ide: fail-closed"));
        assert!(result.contains("action=uninstall"));
        assert!(result.contains("ide=PyCharm"));
        assert!(result.contains("did not remove"));
    }

    #[test]
    fn ide_extension_action_rejects_unknown_ide_type() {
        let manager = test_extension_manager(Vec::new());
        let (persister, _) = test_diff_tool_persister();
        let mut context = CliContext::snapshot();
        let error =
            render_install(&mut context, Some("unknown-ide"), &manager, &persister).unwrap_err();

        assert!(matches!(error, CliError::Config { .. }));
    }

    #[test]
    fn ide_type_parser_accepts_display_name_aliases() {
        assert_eq!(parse_ide_type("VS Code").unwrap().ide_type, "vscode");
        assert_eq!(
            parse_ide_type("Visual Studio Code").unwrap().ide_type,
            "vscode"
        );
        assert_eq!(
            parse_ide_type("Android Studio").unwrap().ide_type,
            "androidstudio"
        );
    }

    #[test]
    fn ide_extension_version_parser_reads_matching_extension() {
        let version = parse_installed_extension_version(
            "other.extension@0.1.0\npoemai.poem-code@1.2.3\n",
            "poemai.poem-code",
        );

        assert_eq!(version.as_deref(), Some("1.2.3"));
    }

    #[test]
    fn ide_extension_version_parser_ignores_missing_extension() {
        let version =
            parse_installed_extension_version("other.extension@0.1.0\n", "poemai.poem-code");

        assert_eq!(version, None);
    }

    #[test]
    fn ide_extension_version_compare_detects_older_version() {
        assert!(version_is_older("1.2.2", "1.2.3"));
        assert!(!version_is_older("1.2.3", "1.2.3"));
        assert!(!version_is_older("1.3.0", "1.2.3"));
    }

    #[test]
    fn ide_code_extension_install_delay_matches_legacy_sleep() {
        assert_eq!(CODE_EXTENSION_INSTALL_DELAY, Duration::from_millis(500));
    }

    #[test]
    fn jetbrains_plugin_directory_detection_matches_legacy_windows_paths() {
        let root = test_temp_root("poem-cli-jetbrains-plugin-windows");
        let app_data = root.join("AppData").join("Roaming");
        let plugin_dir = app_data
            .join("JetBrains")
            .join("IntelliJIdea2024.3")
            .join("plugins");
        fs::create_dir_all(plugin_dir.join(JETBRAINS_PLUGIN_PREFIX)).unwrap();

        let dirs = detect_jetbrains_plugin_directories(
            "intellij",
            &root,
            Some(app_data.clone()),
            Some(root.join("AppData").join("Local")),
            "windows",
        );

        assert_eq!(dirs, vec![plugin_dir]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn jetbrains_plugin_directory_detection_matches_legacy_linux_paths() {
        let root = test_temp_root("poem-cli-jetbrains-plugin-linux");
        let ide_dir = root.join(".config").join("JetBrains").join("PyCharm2024.3");
        fs::create_dir_all(ide_dir.join(JETBRAINS_PLUGIN_PREFIX)).unwrap();

        let dirs = detect_jetbrains_plugin_directories("pycharm", &root, None, None, "linux");

        assert_eq!(dirs, vec![ide_dir]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ide_diff_tool_persist_creates_global_config_with_auto() {
        let path = std::env::temp_dir().join(format!(
            "poem-cli-ide-difftool-create-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);

        persist_diff_tool_auto_if_unset_at_path(&path).unwrap();

        let source = std::fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["diffTool"].as_str(), Some("auto"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ide_diff_tool_persist_preserves_unknown_fields() {
        let path = std::env::temp_dir().join(format!(
            "poem-cli-ide-difftool-preserve-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, r#"{"custom":"value","nested":{"a":1}}"#).unwrap();

        persist_diff_tool_auto_if_unset_at_path(&path).unwrap();

        let source = std::fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["diffTool"].as_str(), Some("auto"));
        assert_eq!(value["custom"].as_str(), Some("value"));
        assert_eq!(value["nested"]["a"].as_i64(), Some(1));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ide_diff_tool_persist_does_not_override_existing_value() {
        let path = std::env::temp_dir().join(format!(
            "poem-cli-ide-difftool-existing-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, r#"{"diffTool":"terminal","custom":"value"}"#).unwrap();

        persist_diff_tool_auto_if_unset_at_path(&path).unwrap();

        let source = std::fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["diffTool"].as_str(), Some("terminal"));
        assert_eq!(value["custom"].as_str(), Some("value"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ide_diff_tool_persist_rejects_invalid_json() {
        let path = std::env::temp_dir().join(format!(
            "poem-cli-ide-difftool-invalid-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, "{").unwrap();

        let error = persist_diff_tool_auto_if_unset_at_path(&path).unwrap_err();

        assert!(matches!(error, CliError::Config { .. }));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ide_artifactory_token_parser_reads_npmrc_token() {
        let token = parse_artifactory_auth_token(
            "registry=https://registry.npmjs.org/\n//artifactory.infra.ant.dev/artifactory/api/npm/npm-all/:_authToken= token-123 \n",
        );

        assert_eq!(token.as_deref(), Some("token-123"));
    }

    #[test]
    fn ide_artifactory_token_parser_rejects_missing_token() {
        assert_eq!(parse_artifactory_auth_token("registry=x"), None);
        assert_eq!(
            parse_artifactory_auth_token(
                "//artifactory.infra.ant.dev/artifactory/api/npm/npm-all/:_authToken=   "
            ),
            None
        );
    }

    #[test]
    fn ide_artifactory_vsix_url_matches_legacy_shape() {
        assert_eq!(
            artifactory_vsix_url("1.2.3"),
            "https://artifactory.infra.ant.dev/artifactory/armorcode-poem-code-internal/poem-vscode-releases/1.2.3/poem-code.vsix"
        );
    }

    #[test]
    fn ide_artifactory_install_rejects_empty_token_before_network() {
        let client = TestArtifactoryClient {
            version_body: "1.2.3".to_string(),
            vsix_bytes: vec![1, 2, 3],
        };
        let error = install_from_artifactory_with_token("code", &client, "").unwrap_err();

        assert!(matches!(error, CliError::Config { .. }));
    }

    #[test]
    fn ide_artifactory_install_rejects_empty_version() {
        let client = TestArtifactoryClient {
            version_body: "   ".to_string(),
            vsix_bytes: vec![1, 2, 3],
        };
        let error = install_from_artifactory_with_token("code", &client, "token-123").unwrap_err();

        assert!(matches!(error, CliError::Config { .. }));
    }

    #[test]
    fn ide_artifactory_install_downloads_installs_and_cleans_temp_vsix() {
        let installed_path = Arc::new(Mutex::new(None));
        let client = TestArtifactoryClient {
            version_body: "1.2.3\n".to_string(),
            vsix_bytes: vec![1, 2, 3],
        };
        let installer = TestIdeVsixInstaller {
            expected_bytes: vec![1, 2, 3],
            installed_path: installed_path.clone(),
        };

        let result = install_from_artifactory_with_token_and_installer(
            "code",
            &client,
            "token-123",
            &installer,
        )
        .unwrap();

        assert!(result.success);
        assert_eq!(result.version.as_deref(), Some("1.2.3"));
        let path = installed_path.lock().unwrap().clone().unwrap();
        assert!(
            !path.exists(),
            "temporary VSIX should be removed after installation"
        );
    }

    #[test]
    fn ide_rejects_unknown() {
        let mut context = CliContext::snapshot();
        assert!(render_ide(&mut context, Some("unknown")).is_err());
    }
}
