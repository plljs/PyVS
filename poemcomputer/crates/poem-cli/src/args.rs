use crate::{CliCommand, CliError};
use poem_i18n::{t, t_with_params};

/// CLI 参数。
///
/// 该结构保存解析后的顶层命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliArgs {
    /// 待执行命令。
    pub command: CliCommand,
    /// 是否通过旧版顶层 `--ide` flag 请求启动时自动连接 IDE。
    pub auto_connect_ide_flag: bool,
    /// 是否通过旧版顶层 `--agent-teams` flag 启用 Agent teams。
    pub agent_teams_flag: bool,
    /// 是否启用 debug 模式（传入了 --debug）。
    pub debug_mode: bool,
    /// Approved channel servers/plugins enabled for this session.
    pub channels: Vec<poem_mcp::ChannelEntry>,
    /// Development channels that still require interactive confirmation.
    pub development_channels: Vec<poem_mcp::ChannelEntry>,
}

/// CLI 命令解析时可注入的旧 TS feature 快照。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CliFeatureSnapshot {
    /// 是否启用 TS `FORK_SUBAGENT` 命令分流。
    pub fork_subagent: bool,
    /// 是否为旧 TS `USER_TYPE=ant` 内部命令环境。
    pub user_type_ant: bool,
}

/// 解析 CLI 参数。
///
/// `args` 是完整参数序列；返回值是结构化命令。
pub fn parse_cli_args<I, S>(args: I) -> Result<CliArgs, CliError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    parse_cli_args_with_features(args, CliFeatureSnapshot::default())
}

/// 使用 feature 快照解析 CLI 参数。
pub fn parse_cli_args_with_features<I, S>(
    args: I,
    features: CliFeatureSnapshot,
) -> Result<CliArgs, CliError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let raw_values: Vec<String> = args
        .into_iter()
        .map(|item| item.as_ref().to_string())
        .collect();
    let auto_connect_ide_flag = raw_values.iter().any(|value| value == "--ide");
    let agent_teams_flag = raw_values.iter().any(|value| value == "--agent-teams");
    let debug_mode = raw_values.iter().any(|value| value == "--debug");
    let channel_values = read_multi_flag_values(&raw_values, "--channels")?;
    let development_channel_values =
        read_multi_flag_values(&raw_values, "--dangerously-load-development-channels")?;
    let channels = poem_mcp::parse_channel_entries(&channel_values, false)
        .map_err(|reason| CliError::InvalidArgs { reason })?;
    let development_channels = poem_mcp::parse_channel_entries(&development_channel_values, true)
        .map_err(|reason| CliError::InvalidArgs { reason })?;
    let values: Vec<String> = strip_multi_value_flags(
        raw_values,
        &["--channels", "--dangerously-load-development-channels"],
    )
    .into_iter()
    .filter(|value| {
        value != "--ide" && value != "--agent-teams" && value != "--debug" && value != "--tui"
    })
    .collect();
    let command = values.get(1).map(String::as_str).unwrap_or("interactive");
    validate_command_arguments(command, &values[2.min(values.len())..])?;
    let parsed = match command {
        "help" | "--help" | "-h" => CliCommand::Help,
        "--version" | "-V" => CliCommand::Version,
        "version" if features.user_type_ant => CliCommand::Version,
        "version" => {
            return Err(CliError::InvalidArgs {
                reason: t("cli.legacyVersionCommandAntOnly").to_string(),
            });
        }
        "--poem-in-chrome-mcp" => CliCommand::PoemInChromeMcp,
        "--chrome-native-host" => CliCommand::ChromeNativeHost,
        "--mcp-server" => CliCommand::McpServer,
        "--gui" => CliCommand::Gui,
        "--tui" => CliCommand::Tui,
        "interactive" | "repl" => CliCommand::Interactive,
        "query" => CliCommand::Query {
            prompt: collect_query_prompt(&values),
            resume: read_flag_value(&values, "--resume"),
        },
        "doctor"
            if values
                .iter()
                .any(|value| value == "--assist" || value == "--prompt-audit") =>
        {
            let prompt_audit = values.iter().any(|value| value == "--prompt-audit");
            if prompt_audit && values.iter().any(|value| value == "--assist") {
                return Err(CliError::InvalidArgs {
                    reason: t("cli.args.doctorAssistPromptAudit"),
                });
            }
            CliCommand::DoctorAssist {
                issue: values
                    .iter()
                    .skip(2)
                    .filter(|value| !matches!(value.as_str(), "--assist" | "--prompt-audit"))
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" "),
                prompt_audit,
            }
        }
        "doctor" => CliCommand::Doctor,
        "debug" => CliCommand::DebugAssist {
            issue: values.iter().skip(2).cloned().collect::<Vec<_>>().join(" "),
        },
        "stuck" => {
            if values
                .iter()
                .filter(|value| value.as_str() == "--session")
                .count()
                > 1
            {
                return Err(CliError::InvalidArgs {
                    reason: t("cli.args.stuckOneSession"),
                });
            }
            let session = read_flag_value(&values, "--session");
            if let Some(session) = &session {
                crate::tasks::validate_diagnostic_session_id(session)?;
            }
            let mut issue = Vec::new();
            let mut index = 2;
            while index < values.len() {
                if values[index] == "--session" {
                    index += 2;
                    continue;
                }
                issue.push(values[index].clone());
                index += 1;
            }
            CliCommand::StuckAssist {
                issue: issue.join(" "),
                session,
            }
        }
        "login" => CliCommand::Login {
            api_key: read_flag_value(&values, "--api-key").unwrap_or_default(),
            base_url: read_flag_value(&values, "--base-url"),
            provider: read_flag_value(&values, "--provider"),
            inference_only: values.iter().any(|value| value == "--inference-only"),
            manual: values.iter().any(|value| value == "--manual"),
            login_hint: read_flag_value(&values, "--login-hint"),
        },
        "logout" => CliCommand::Logout,
        "auth" if values.get(2).is_none_or(|value| value == "status") => CliCommand::AuthStatus,
        "auth" if values.get(2).map(String::as_str) == Some("login") => CliCommand::Login {
            api_key: read_flag_value(&values, "--api-key").unwrap_or_default(),
            base_url: read_flag_value(&values, "--base-url"),
            provider: read_flag_value(&values, "--provider"),
            inference_only: values.iter().any(|value| value == "--inference-only"),
            manual: values.iter().any(|value| value == "--manual"),
            login_hint: read_flag_value(&values, "--login-hint"),
        },
        "auth" if values.get(2).map(String::as_str) == Some("logout") => CliCommand::Logout,
        "status" => CliCommand::Status,
        "permissions" | "allowed-tools" => CliCommand::Permissions,
        "usage" => match values.get(2).map(String::as_str) {
            None => CliCommand::Usage,
            Some("explain") => CliCommand::UsageExplain,
            _ => {
                return Err(CliError::InvalidArgs {
                    reason: "usage [explain]".into(),
                });
            }
        },
        "insights" => CliCommand::Insights {
            args: {
                let joined = values.iter().skip(2).cloned().collect::<Vec<_>>().join(" ");
                if joined.is_empty() {
                    None
                } else {
                    Some(joined)
                }
            },
        },
        "memory" if values.get(2).is_none_or(|value| value == "list") => CliCommand::MemoryList,
        "memory" if values.get(2).map(String::as_str) == Some("extract") => {
            CliCommand::MemoryExtract {
                text: values.iter().skip(3).cloned().collect::<Vec<_>>().join(" "),
            }
        }
        "memory" if values.get(2).map(String::as_str) == Some("events") => {
            let invalid = || CliError::InvalidArgs {
                reason: "usage: memory events [after>=0] [limit=1..1000]".into(),
            };
            if values.len() > 5 {
                return Err(invalid());
            }
            let after = values
                .get(3)
                .map(|value| value.parse::<i64>())
                .transpose()
                .map_err(|_| invalid())?
                .unwrap_or(0);
            let limit = values
                .get(4)
                .map(|value| value.parse::<u32>())
                .transpose()
                .map_err(|_| invalid())?
                .unwrap_or(100);
            if after < 0 || !(1..=1000).contains(&limit) {
                return Err(invalid());
            }
            CliCommand::MemoryEvents { after, limit }
        }
        "memory" if values.get(2).map(String::as_str) == Some("sync-vectors") => {
            CliCommand::MemoryVectorSync
        }
        "memory" if values.get(2).map(String::as_str) == Some("recall") => {
            if values.len() != 4 {
                return Err(CliError::InvalidArgs {
                    reason: t("cli.args.memoryRecallOneJson"),
                });
            }
            CliCommand::MemoryRecall {
                request: values
                    .get(3)
                    .cloned()
                    .ok_or_else(|| CliError::InvalidArgs {
                        reason: t("cli.args.memoryRecallOneJsonLoose"),
                    })?,
            }
        }
        "memory" if values.get(2).map(String::as_str) == Some("search") => {
            if values.len() != 4 {
                return Err(CliError::InvalidArgs {
                    reason: t("cli.args.memorySearchOneJson"),
                });
            }
            CliCommand::MemorySearch {
                request: values[3].clone(),
            }
        }
        "memory" if values.get(2).map(String::as_str) == Some("cube") => {
            if values.len() != 4 {
                return Err(CliError::InvalidArgs {
                    reason: t("cli.args.memoryCubeOneJson"),
                });
            }
            CliCommand::MemoryCube {
                request: values[3].clone(),
            }
        }
        "memory" if values.get(2).map(String::as_str) == Some("tree") => {
            if values.len() != 4 {
                return Err(CliError::InvalidArgs {
                    reason: t("cli.args.memoryTreeOneJson"),
                });
            }
            CliCommand::MemoryTree {
                request: values[3].clone(),
            }
        }
        "memory" if values.get(2).map(String::as_str) == Some("reindex") => {
            CliCommand::MemoryReindex
        }
        "memory" if matches!(values.get(2).map(String::as_str), Some("link" | "path")) => {
            CliCommand::MemoryGraph {
                source: values
                    .get(3)
                    .cloned()
                    .ok_or_else(|| CliError::InvalidArgs {
                        reason: t("cli.args.memoryGraphSource"),
                    })?,
                target: values
                    .get(4)
                    .cloned()
                    .ok_or_else(|| CliError::InvalidArgs {
                        reason: t("cli.args.memoryGraphTarget"),
                    })?,
                relation: if values.get(2).map(String::as_str) == Some("link") {
                    Some(values.get(5).cloned().unwrap_or_else(|| "RELATED".into()))
                } else {
                    None
                },
            }
        }
        "memory" if values.get(2).map(String::as_str) == Some("validate") => {
            CliCommand::MemoryValidate {
                path: values
                    .get(3)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| CliError::InvalidArgs {
                        reason: t("cli.args.memoryValidatePath"),
                    })?
                    .into(),
            }
        }
        "memory" if values.get(2).map(String::as_str) == Some("put") => CliCommand::MemoryPut {
            key: values.get(3).cloned().unwrap_or_default(),
            value: values
                .iter()
                .skip(4)
                .take_while(|value| !value.starts_with("--"))
                .cloned()
                .collect::<Vec<_>>()
                .join(" "),
            ttl_seconds: read_flag_value(&values, "--ttl")
                .map(|value| {
                    value.parse::<u64>().map_err(|_| CliError::InvalidArgs {
                        reason: "--ttl requires an unsigned integer in seconds".into(),
                    })
                })
                .transpose()?,
        },
        "memory" if values.get(2).map(String::as_str) == Some("delete") => {
            CliCommand::MemoryDelete {
                key: values.get(3).cloned().unwrap_or_default(),
                reason: read_flag_value(&values, "--reason").unwrap_or_else(|| {
                    let reason = values
                        .iter()
                        .skip(4)
                        .take_while(|value| !value.starts_with("--"))
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(" ");
                    if reason.is_empty() {
                        "deleted by user command".into()
                    } else {
                        reason
                    }
                }),
            }
        }
        "skills" if values.get(2).is_none_or(|value| value == "list") => CliCommand::SkillsList,
        "skills" if values.get(2).map(String::as_str) == Some("validate") => {
            let path = values
                .get(3)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| CliError::InvalidArgs {
                    reason: t("cli.args.skillsValidatePath"),
                })?;
            CliCommand::SkillsValidate { path: path.into() }
        }
        "tasks" | "bashes" if values.get(2).is_none_or(|value| value == "list") => {
            CliCommand::TasksList
        }
        "tasks" | "bashes" if values.get(2).map(String::as_str) == Some("create") => {
            CliCommand::TasksCreate {
                id: values.get(3).cloned().unwrap_or_default(),
                title: values.iter().skip(4).cloned().collect::<Vec<_>>().join(" "),
            }
        }
        "tasks" | "bashes" if values.get(2).map(String::as_str) == Some("stop") => {
            CliCommand::TasksStop {
                id: values.get(3).cloned().unwrap_or_default(),
            }
        }
        "brief" => CliCommand::Brief,
        "advisor" => CliCommand::Advisor {
            arg: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "mcp" if values.get(2).is_none_or(|value| value == "list") => CliCommand::McpList,
        "mcp" if values.get(2).map(String::as_str) == Some("tools") => CliCommand::McpTools,
        "mcp" if values.get(2).map(String::as_str) == Some("resources") => CliCommand::McpResources,
        "mcp" if values.get(2).map(String::as_str) == Some("prompts") => CliCommand::McpPrompts,
        "mcp" if values.get(2).map(String::as_str) == Some("enable") => CliCommand::McpEnable {
            name: values.get(3).cloned().unwrap_or_default(),
            source: read_flag_value(&values, "--source"),
        },
        "mcp" if values.get(2).map(String::as_str) == Some("approve") => CliCommand::McpApprove {
            name: values.get(3).cloned().unwrap_or_default(),
        },
        "mcp" if values.get(2).map(String::as_str) == Some("disable") => CliCommand::McpDisable {
            name: values.get(3).cloned().unwrap_or_default(),
            source: read_flag_value(&values, "--source"),
        },
        "mcp" if values.get(2).map(String::as_str) == Some("call") => CliCommand::McpCall {
            name: values.get(3).cloned().unwrap_or_default(),
            input_json: values.get(4).cloned().unwrap_or_else(|| "{}".to_string()),
        },
        "mcp" if values.get(2).map(String::as_str) == Some("read") => CliCommand::McpRead {
            uri: values.get(3).cloned().unwrap_or_default(),
            server: values.get(4).cloned().filter(|value| !value.is_empty()),
        },
        "mcp" if values.get(2).map(String::as_str) == Some("prompt") => CliCommand::McpPrompt {
            name: values.get(3).cloned().unwrap_or_default(),
            arguments_json: values.get(4).cloned().unwrap_or_else(|| "{}".to_string()),
        },
        "plugin" | "plugins" | "marketplace"
            if values.get(2).is_none_or(|value| value == "list") =>
        {
            CliCommand::PluginList
        }
        "plugin" | "plugins"
            if matches!(
                values.get(2).map(String::as_str),
                Some("provenance" | "plan" | "plan-source" | "verify-plan" | "apply-plan")
            ) =>
        {
            if values.len() != 4 || values[3].trim().is_empty() {
                return Err(CliError::InvalidArgs { reason: "usage: plugin provenance <id> | plugin plan <catalog.json> | plugin plan-source <directory-or-pvix> | plugin verify-plan <input.json> | plugin apply-plan <input.json>; exactly one nonempty argument is required".into() });
            }
            if values[2] == "provenance" {
                CliCommand::PluginProvenance {
                    id: values[3].clone(),
                }
            } else if values[2] == "plan-source" {
                CliCommand::PluginPlanSource {
                    source: values[3].clone(),
                }
            } else if values[2] == "verify-plan" {
                CliCommand::PluginVerifyPlan {
                    input: values[3].clone(),
                }
            } else if values[2] == "apply-plan" {
                CliCommand::PluginApplyPlan {
                    input: values[3].clone(),
                }
            } else {
                CliCommand::PluginPlan {
                    catalog: values[3].clone(),
                }
            }
        }
        "plugin" | "plugins"
            if values.get(2).map(String::as_str) == Some("recover")
                && values.len() == 4
                && values[3] == "--preserve-current-setting" =>
        {
            CliCommand::PluginRecoverPreserveSetting
        }
        "plugin" | "plugins" if values.get(2).map(String::as_str) == Some("repair-apply") => {
            if values.len() != 5
                || values[4] != "--confirm-keep-current"
                || values[3].len() != 64
                || !values[3]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            {
                return Err(CliError::InvalidArgs {
                    reason: "plugin repair-apply <review-token> --confirm-keep-current".into(),
                });
            }
            CliCommand::PluginRepairApply {
                review_token: values[3].clone(),
                confirm_keep_current: true,
            }
        }
        "plugin" | "plugins"
            if matches!(
                values.get(2).map(String::as_str),
                Some("build-info" | "recover" | "recovery-status" | "repair-preview")
            ) =>
        {
            if values.len() != 3 {
                return Err(CliError::InvalidArgs {
                    reason: t("cli.args.pluginNoArgs"),
                });
            }
            match values[2].as_str() {
                "recover" => CliCommand::PluginRecover,
                "recovery-status" => CliCommand::PluginRecoveryStatus,
                "repair-preview" => CliCommand::PluginRepairPreview,
                _ => CliCommand::PluginBuildInfo,
            }
        }
        "plugin" | "plugins" if values.get(2).map(String::as_str) == Some("package") => {
            if !(4..=5).contains(&values.len()) {
                return Err(CliError::InvalidArgs {
                    reason: "plugin package <source> [output.pvix]".into(),
                });
            }
            CliCommand::PluginPackage {
                source: values[3].clone(),
                output: values.get(4).cloned(),
            }
        }
        "plugin" | "plugins" if values.get(2).map(String::as_str) == Some("package-mcp") => {
            if !(6..=7).contains(&values.len()) {
                return Err(CliError::InvalidArgs {
                    reason: "plugin package-mcp <id> <version> <config.json> [output.pvix]".into(),
                });
            }
            CliCommand::PluginPackageMcp {
                id: values[3].clone(),
                version: values[4].clone(),
                source: values[5].clone(),
                output: values.get(6).cloned(),
            }
        }
        "plugin" | "plugins" if values.get(2).map(String::as_str) == Some("enable") => {
            CliCommand::PluginEnable {
                id: values.get(3).cloned().unwrap_or_default(),
            }
        }
        "plugin" | "plugins"
            if matches!(
                values.get(2).map(String::as_str),
                Some("inspect" | "validate")
            ) =>
        {
            CliCommand::PluginInspect {
                source: values
                    .get(3)
                    .cloned()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| CliError::InvalidArgs {
                        reason: t("cli.args.pluginInspectSource"),
                    })?,
            }
        }
        "plugin" | "plugins" if values.get(2).map(String::as_str) == Some("doctor") => {
            CliCommand::PluginDoctor {
                id: values
                    .get(3)
                    .cloned()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| CliError::InvalidArgs {
                        reason: t("cli.args.pluginDoctorId"),
                    })?,
            }
        }
        "plugin" | "plugins" if values.get(2).map(String::as_str) == Some("disable") => {
            CliCommand::PluginDisable {
                id: values.get(3).cloned().unwrap_or_default(),
            }
        }
        "plugin" | "plugins" if values.get(2).map(String::as_str) == Some("migrate") => {
            CliCommand::PluginMigrate
        }
        "plugin" | "plugins" if values.get(2).map(String::as_str) == Some("import") => {
            CliCommand::PluginImport {
                id: values
                    .get(3)
                    .cloned()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| CliError::InvalidArgs {
                        reason: t("cli.args.pluginImportId"),
                    })?,
            }
        }
        "plugin" | "plugins" if values.get(2).map(String::as_str) == Some("install") => {
            CliCommand::PluginInstall {
                source: values.get(3).cloned().unwrap_or_default(),
            }
        }
        "plugin" | "plugins" if values.get(2).map(String::as_str) == Some("update") => {
            CliCommand::PluginUpdate {
                id: values.get(3).cloned().unwrap_or_default(),
                source: values.get(4).cloned().unwrap_or_default(),
            }
        }
        "plugin" | "plugins"
            if matches!(
                values.get(2).map(String::as_str),
                Some("remove" | "uninstall")
            ) =>
        {
            CliCommand::PluginRemove {
                id: values.get(3).cloned().unwrap_or_default(),
            }
        }
        "goal" | "compose" => CliCommand::Goal {
            args: values.iter().skip(2).cloned().collect(),
            compose: values[1] == "compose",
        },
        "resume" | "continue" => CliCommand::SessionResume {
            id: values.get(2).cloned().unwrap_or_default(),
        },
        "import" => CliCommand::SessionImport {
            path: values
                .get(2)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| CliError::InvalidArgs {
                    reason: t("cli.args.importBundlePath"),
                })?
                .clone(),
        },
        "session" if values.get(2).map(String::as_str) == Some("import") => {
            CliCommand::SessionImport {
                path: values.get(3).cloned().unwrap_or_default(),
            }
        }
        "session" if values.get(2).is_none() => CliCommand::RemoteSessionInfo,
        "remote" if values.get(2).map(String::as_str) == Some("list") => CliCommand::SessionList,
        "remote" if values.get(2).map(String::as_str) == Some("resume") => {
            CliCommand::SessionResume {
                id: values.get(3).cloned().unwrap_or_default(),
            }
        }
        "compact" => CliCommand::Compact {
            instructions: {
                let joined = values.iter().skip(2).cloned().collect::<Vec<_>>().join(" ");
                (!joined.is_empty()).then_some(joined)
            },
        },
        "clear" | "reset" | "new" => CliCommand::Clear,
        "export" => CliCommand::Export {
            path: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "extra-usage" => CliCommand::ExtraUsage,
        "model" => CliCommand::Model {
            name: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "theme" => CliCommand::Theme {
            name: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "vim" => CliCommand::Vim {
            toggle: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "keybindings" => CliCommand::Keybindings,
        "output-style" => CliCommand::OutputStyle {
            style: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "effort" => CliCommand::Effort {
            level: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "fast" => CliCommand::Fast {
            toggle: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "color" => CliCommand::Color {
            name: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "statusline" => CliCommand::Statusline {
            prompt: {
                let joined = values.iter().skip(2).cloned().collect::<Vec<_>>().join(" ");
                (!joined.is_empty()).then_some(joined)
            },
        },
        "hooks" => CliCommand::Hooks,
        "files" if features.user_type_ant => CliCommand::Files,
        "files" => {
            return Err(CliError::InvalidArgs {
                reason: t("cli.legacyFilesCommandAntOnly").to_string(),
            });
        }
        "cost" => CliCommand::Cost,
        "stats" => CliCommand::Stats,
        "diff" => CliCommand::Diff,
        "branch" => CliCommand::Branch {
            name: {
                let joined = values.iter().skip(2).cloned().collect::<Vec<_>>().join(" ");
                (!joined.is_empty()).then_some(joined)
            },
        },
        // 顶层非交互式 `fork` 始终从当前记录分支。交互式 TUI 拥有受功能开关控制的 `/fork` 子代理路径，
        // 因为它具有该操作所需的实时父对话和 Agent 运行时。
        "fork" => CliCommand::Branch {
            name: {
                let joined = values.iter().skip(2).cloned().collect::<Vec<_>>().join(" ");
                (!joined.is_empty()).then_some(joined)
            },
        },
        "commit" => CliCommand::Commit {
            message: {
                let msg = values.iter().skip(2).cloned().collect::<Vec<_>>().join(" ");
                if msg.is_empty() { None } else { Some(msg) }
            },
        },
        "commit-push-pr" => CliCommand::CommitPushPr {
            instructions: {
                let msg = values.iter().skip(2).cloned().collect::<Vec<_>>().join(" ");
                if msg.is_empty() { None } else { Some(msg) }
            },
        },
        "simplify" => CliCommand::Simplify {
            scope: {
                let scope = values.iter().skip(2).cloned().collect::<Vec<_>>().join(" ");
                (!scope.is_empty()).then_some(scope)
            },
        },
        "review" => CliCommand::Review {
            pr: {
                let arguments = values.iter().skip(2).cloned().collect::<Vec<_>>().join(" ");
                (!arguments.is_empty()).then_some(arguments)
            },
        },
        "security-review" => CliCommand::SecurityReview {
            base_ref: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "ultrareview" => CliCommand::Ultrareview {
            args: {
                let joined = values.iter().skip(2).cloned().collect::<Vec<_>>().join(" ");
                if joined.is_empty() {
                    None
                } else {
                    Some(joined)
                }
            },
        },
        "add-dir" => CliCommand::AddDir {
            path: values.get(2).cloned().unwrap_or_default(),
        },
        "agents" if values.get(2).is_none_or(|value| value == "list") => CliCommand::AgentsList,
        "agents" if values.get(2).map(String::as_str) == Some("team") => CliCommand::AgentsTeam,
        "agents" if values.get(2).map(String::as_str) == Some("info") => CliCommand::AgentInfo {
            agent_id: values.get(3).cloned().unwrap_or_default(),
        },
        "buddy" => CliCommand::Buddy {
            action: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "bridge" | "remote-control" | "rc" => CliCommand::Bridge {
            action: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "bridge-kick" => CliCommand::BridgeKick {
            args: values.iter().skip(2).cloned().collect(),
        },
        "chrome" => CliCommand::Chrome {
            action: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "context" => CliCommand::Context,
        "copy" => CliCommand::Copy {
            content: values.iter().skip(2).cloned().collect::<Vec<_>>().join(" "),
        },
        "desktop" | "app" => CliCommand::Desktop {
            action: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "exit" | "quit" => CliCommand::Exit,
        "init" => CliCommand::Init {
            name: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "init-verifiers" => CliCommand::InitVerifiers {
            instructions: {
                let msg = values.iter().skip(2).cloned().collect::<Vec<_>>().join(" ");
                if msg.is_empty() { None } else { Some(msg) }
            },
        },
        "install" => CliCommand::Install {
            args: values.iter().skip(2).cloned().collect(),
        },
        "install-slack-app" => CliCommand::InstallSlackApp,
        "install-github-app" => CliCommand::InstallGithubApp {
            args: values.iter().skip(2).cloned().collect(),
        },
        "btw" => CliCommand::Btw {
            question: values.iter().skip(2).cloned().collect::<Vec<_>>().join(" "),
        },
        "passes" => CliCommand::Passes,
        "rate-limit-options" => CliCommand::RateLimitOptions,
        "feedback" | "bug" => CliCommand::Feedback {
            action: {
                let args = values.iter().skip(2).cloned().collect::<Vec<_>>().join(" ");
                (!args.is_empty()).then_some(args)
            },
        },
        "heapdump" => CliCommand::Heapdump,
        "ide" => CliCommand::Ide {
            action: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "issue" if is_ts_hidden_disabled_slash_stub_command(command) => {
            return Err(CliError::InvalidArgs {
                reason: t_with_params("cli.legacySlashStubDisabled", &[("cmd", command)]),
            });
        }
        "mobile" | "ios" | "android" => CliCommand::Mobile {
            action: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "onboarding" if is_ts_hidden_disabled_slash_stub_command(command) => {
            return Err(CliError::InvalidArgs {
                reason: t_with_params("cli.legacySlashStubDisabled", &[("cmd", command)]),
            });
        }
        "plan" => CliCommand::Plan {
            toggle: Some(values.iter().skip(2).cloned().collect::<Vec<_>>().join(" "))
                .filter(|s| !s.trim().is_empty()),
        },
        "plan-execute" => CliCommand::PlanExecute {
            path: values
                .get(2)
                .cloned()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| CliError::InvalidArgs {
                    reason: t("cli.planExecuteNeedsJsonPath").to_string(),
                })?,
            session_id: read_flag_value(&values, "--session"),
        },
        "plan-resume" => CliCommand::PlanResume {
            session_id: values
                .get(2)
                .cloned()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| CliError::InvalidArgs {
                    reason: t("cli.planResumeNeedsSessionId").to_string(),
                })?,
        },
        "privacy-settings" => CliCommand::PrivacySettings {
            action: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "release-notes" => CliCommand::ReleaseNotes,
        "reload-plugins" => CliCommand::ReloadPlugins,
        "rename" => CliCommand::Rename {
            name: values.iter().skip(2).cloned().collect::<Vec<_>>().join(" "),
        },
        "remote-setup" | "web-setup" => CliCommand::RemoteSetup {
            action: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "remote-env" => CliCommand::RemoteEnv {
            selected_id: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "rewind" | "reward" | "checkpoint" => CliCommand::Rewind {
            steps: values.get(2).and_then(|value| value.parse::<u32>().ok()),
        },
        "sandbox" | "sandbox-toggle" => CliCommand::SandboxToggle {
            toggle: {
                let joined = values.iter().skip(2).cloned().collect::<Vec<_>>().join(" ");
                (!joined.is_empty()).then_some(joined)
            },
        },
        "share" if is_ts_hidden_disabled_slash_stub_command(command) => {
            return Err(CliError::InvalidArgs {
                reason: t_with_params("cli.legacySlashStubDisabled", &[("cmd", command)]),
            });
        }
        "stickers" => CliCommand::Stickers {
            action: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "summary" if is_ts_hidden_disabled_slash_stub_command(command) => {
            return Err(CliError::InvalidArgs {
                reason: t_with_params("cli.legacySlashStubDisabled", &[("cmd", command)]),
            });
        }
        "tag" if !features.user_type_ant => {
            return Err(CliError::InvalidArgs {
                reason: t("cli.legacyTagCommandAntOnly").to_string(),
            });
        }
        "tag" if values.get(2).is_none_or(|value| value == "list") => CliCommand::TagList,
        "tag" if values.get(2).map(String::as_str) == Some("create") => CliCommand::TagCreate {
            name: values.iter().skip(3).cloned().collect::<Vec<_>>().join(" "),
        },
        "tag" => CliCommand::TagCreate {
            name: values.iter().skip(2).cloned().collect::<Vec<_>>().join(" "),
        },
        "teleport" => CliCommand::Teleport {
            action: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "terminal-setup" | "terminalSetup" => CliCommand::TerminalSetup {
            alias: (command == "terminalSetup").then(|| command.to_string()),
        },
        "upgrade" => CliCommand::Upgrade,
        "voice" => CliCommand::Voice {
            toggle: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "pr_comments" | "pr-comments" => CliCommand::PrComments {
            pr: values.get(2).cloned().filter(|s| !s.is_empty()),
        },
        "config" | "settings" if values.get(2).is_none_or(|value| value == "list") => {
            CliCommand::ConfigList
        }
        "config" | "settings" if values.get(2).map(String::as_str) == Some("schema") => {
            CliCommand::ConfigSchema {
                key: values.get(3).cloned(),
            }
        }
        "config" | "settings" if values.get(2).map(String::as_str) == Some("validate") => {
            CliCommand::ConfigValidate
        }
        "config" | "settings"
            if matches!(
                values.get(2).map(String::as_str),
                Some("explain" | "assist")
            ) =>
        {
            CliCommand::ConfigAssist {
                request: values.iter().skip(3).cloned().collect::<Vec<_>>().join(" "),
                read_only: values[2] == "explain",
            }
        }
        "config" | "settings" if values.get(2).map(String::as_str) == Some("get") => {
            CliCommand::ConfigGet {
                key: values.get(3).cloned().unwrap_or_default(),
            }
        }
        "config" | "settings" if values.get(2).map(String::as_str) == Some("set") => {
            CliCommand::ConfigSet {
                key: values.get(3).cloned().unwrap_or_default(),
                value: values.get(4).cloned().unwrap_or_default(),
                source: read_flag_value(&values, "--source"),
            }
        }
        "config" | "settings" if values.get(2).map(String::as_str) == Some("reset") => {
            CliCommand::ConfigReset {
                key: values.get(3).cloned().unwrap_or_default(),
                source: read_flag_value(&values, "--source"),
            }
        }
        other if is_disabled_legacy_stub_command(other) => {
            return Err(CliError::InvalidArgs {
                reason: t_with_params("cli.legacyCommandDisabled", &[("cmd", other)]),
            });
        }
        other => {
            return Err(CliError::InvalidArgs {
                reason: t_with_params("cli.unsupportedCommand", &[("cmd", other)]),
            });
        }
    };
    Ok(CliArgs {
        command: parsed,
        auto_connect_ide_flag,
        agent_teams_flag,
        debug_mode,
        channels,
        development_channels,
    })
}

fn read_multi_flag_values(values: &[String], flag: &str) -> Result<Vec<String>, CliError> {
    let mut output = Vec::new();
    let prefix = format!("{flag}=");
    let mut index = 1usize;
    while index < values.len() {
        if let Some(value) = values[index].strip_prefix(&prefix) {
            if value.trim().is_empty() {
                return Err(CliError::InvalidArgs {
                    reason: format!("{flag} requires at least one tagged entry"),
                });
            }
            output.push(value.to_string());
            index += 1;
            continue;
        }
        if values[index] != flag {
            index += 1;
            continue;
        }
        let start = output.len();
        index += 1;
        while index < values.len() && !values[index].starts_with("--") {
            output.push(values[index].clone());
            index += 1;
        }
        if output.len() == start {
            return Err(CliError::InvalidArgs {
                reason: format!("{flag} requires at least one tagged entry"),
            });
        }
    }
    Ok(output)
}

fn strip_multi_value_flags(values: Vec<String>, flags: &[&str]) -> Vec<String> {
    let mut output = Vec::with_capacity(values.len());
    let mut index = 0usize;
    while index < values.len() {
        if flags
            .iter()
            .any(|flag| values[index].starts_with(&format!("{flag}=")))
        {
            index += 1;
            continue;
        }
        if flags.iter().any(|flag| values[index] == *flag) {
            index += 1;
            while index < values.len() && !values[index].starts_with("--") {
                index += 1;
            }
            continue;
        }
        output.push(values[index].clone());
        index += 1;
    }
    output
}

/// 判断命令是否为 TS slash tree 中明确隐藏且禁用的占位入口。
///
/// 这些入口已有 Rust 模块级 fail-closed renderer 用于边界测试，但顶层解析应按 TS
/// registry 行为直接拒绝，避免把 hidden stub 暴露成可执行命令。
pub fn is_ts_hidden_disabled_slash_stub_command(command: &str) -> bool {
    matches!(command, "issue" | "onboarding" | "share" | "summary")
}

/// 判断命令是否为旧版禁用或自动生成占位入口。
///
/// `command` 是顶层命令名；返回值只覆盖旧 TS 侧已经证明不可执行的 stub/shim。
/// 这些命令不进入 pending catalog，也不能作为 Rust 兼容功能执行。
pub fn is_disabled_legacy_stub_command(command: &str) -> bool {
    matches!(
        command,
        "agents-platform"
            | "ant-trace"
            | "autofix-pr"
            | "backfill-sessions"
            | "break-cache"
            | "bughunter"
            | "ctx_viz"
            | "debug-tool-call"
            | "env"
            | "good-poem"
            | "mock-limits"
            | "oauth-refresh"
            | "perf-issue"
            | "reset-limits"
    )
}

/// 收集 query 子命令输入。
///
/// `values` 是完整 CLI 参数；返回值是 query 后、配置 flag 前的用户输入。
/// 该函数不会解析配置 flag 的值，避免把 `--model` 等覆盖项混入 prompt。
fn collect_query_prompt(values: &[String]) -> String {
    let mut prompt = Vec::new();
    let mut index = 2;
    while index < values.len() {
        let value = &values[index];
        if value.starts_with("--") {
            index += flag_arg_count(values, index);
        } else {
            prompt.push(value.clone());
            index += 1;
        }
    }
    prompt.join(" ")
}

/// 读取 flag 的参数值。
///
/// `values` 是完整 CLI 参数；`flag` 是需要读取的参数名。
/// 返回值是 flag 后面的非空值。
fn validate_command_arguments(command: &str, args: &[String]) -> Result<(), CliError> {
    let (position_limit, flags): (Option<usize>, &[&str]) = match command {
        "login" => (
            Some(0),
            &[
                "--api-key",
                "--base-url",
                "--provider",
                "--login-hint",
                "--manual",
                "--inference-only",
            ],
        ),
        "auth" if args.first().is_some_and(|v| v == "login") => (
            Some(1),
            &[
                "--api-key",
                "--base-url",
                "--provider",
                "--login-hint",
                "--manual",
                "--inference-only",
            ],
        ),
        "config" | "settings"
            if matches!(args.first().map(String::as_str), Some("explain" | "assist")) =>
        {
            (None, &[])
        }
        "config" | "settings" => (
            Some(match args.first().map(String::as_str) {
                Some("set") => 3,
                Some("get" | "reset" | "schema") => 2,
                Some("list" | "validate") => 1,
                None => 0,
                _ => {
                    return Err(CliError::InvalidArgs {
                        reason: t("cli.args.configSupports"),
                    });
                }
            }),
            &["--source"],
        ),
        "mcp" => (
            Some(match args.first().map(String::as_str) {
                Some("call" | "read" | "prompt") => 3,
                Some("enable" | "disable" | "approve") => 2,
                Some("list" | "tools" | "resources" | "prompts") => 1,
                None => 0,
                _ => {
                    return Err(CliError::InvalidArgs {
                        reason: t("cli.args.unknownMcpOp"),
                    });
                }
            }),
            &["--source"],
        ),
        "skills" => (
            Some(match args.first().map(String::as_str) {
                Some("validate") => 2,
                _ => 1,
            }),
            &[],
        ),
        "review" => (Some(1), &["--minimal", "--fix"]),
        "simplify" => (None, &[]),
        "import" | "plan-resume" | "export" | "security-review" | "pr_comments" | "color"
        | "vim" | "remote-env" | "buddy" | "mobile" | "ios" | "android" | "resume" | "continue"
        | "model" | "theme" | "effort" | "fast" | "voice" | "advisor" | "output-style"
        | "pr-comments" => (Some(1), &[]),
        "doctor"
            if args
                .iter()
                .any(|value| value == "--assist" || value == "--prompt-audit") =>
        {
            (None, &["--assist", "--prompt-audit"])
        }
        "debug" => (None, &[]),
        "stuck" => (None, &["--session"]),
        "usage" => (Some(1), &[]),
        "doctor" | "logout" | "cost" | "stats" | "status" | "context" | "permissions" | "hooks"
        | "brief" | "release-notes" | "reload-plugins" => (Some(0), &[]),
        "memory" => (None, &["--ttl", "--reason"]),
        _ => return Ok(()),
    };
    let mut positional = 0;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg.starts_with("--") {
            if !flags.contains(&arg.as_str()) {
                return Err(CliError::InvalidArgs {
                    reason: format!("{command}: unknown option {arg}"),
                });
            }
            if !matches!(
                arg.as_str(),
                "--manual"
                    | "--inference-only"
                    | "--minimal"
                    | "--fix"
                    | "--assist"
                    | "--prompt-audit"
            ) {
                index += 1;
                if args
                    .get(index)
                    .is_none_or(|value| value.is_empty() || value.starts_with("--"))
                {
                    return Err(CliError::InvalidArgs {
                        reason: format!("{arg} requires a value"),
                    });
                }
            }
        } else {
            positional += 1;
        }
        index += 1;
    }
    if position_limit.is_some_and(|limit| positional > limit) {
        return Err(CliError::InvalidArgs {
            reason: format!("{command}: unexpected extra arguments"),
        });
    }
    Ok(())
}

fn read_flag_value(values: &[String], flag: &str) -> Option<String> {
    values
        .windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].clone())
        .filter(|value| !value.trim().is_empty() && !value.starts_with("--"))
}

/// 返回 flag 自身和后续参数共消费的数量。
///
/// `values` 是完整 CLI 参数；`index` 指向当前 flag。返回值用于 query prompt 收集时跳过配置值。
fn flag_arg_count(values: &[String], index: usize) -> usize {
    let flag = values[index].as_str();
    if flag.starts_with("--mcp-config=") {
        return 1;
    }
    if flag == "--mcp-config" {
        let mut consumed = 1;
        let mut next = index + 1;
        while next < values.len() && !values[next].starts_with("--") {
            consumed += 1;
            next += 1;
        }
        return consumed;
    }
    if matches!(
        flag,
        "--allowedTools"
            | "--allowed-tools"
            | "--disallowedTools"
            | "--disallowed-tools"
            | "--add-dir"
    ) {
        let mut consumed = 1;
        let mut next = index + 1;
        while next < values.len() && !values[next].starts_with("--") {
            consumed += 1;
            next += 1;
        }
        return consumed;
    }
    if matches!(
        flag,
        "--resume"
            | "--model"
            | "--base-url"
            | "--system-prompt"
            | "--system-prompt-file"
            | "--append-system-prompt"
            | "--append-system-prompt-file"
            | "--permission-mode"
            | "--ui-mode"
            | "--settings"
            | "--setting-sources"
    ) {
        2
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn plugin_developer_commands_reach_the_typed_cli_dispatch() {
        assert!(matches!(
            super::parse_cli_args(["poem", "plugin", "build-info"])
                .unwrap()
                .command,
            crate::CliCommand::PluginBuildInfo
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "plugin", "recover"])
                .unwrap()
                .command,
            crate::CliCommand::PluginRecover
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "plugin", "recovery-status"])
                .unwrap()
                .command,
            crate::CliCommand::PluginRecoveryStatus
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "plugin", "repair-preview"])
                .unwrap()
                .command,
            crate::CliCommand::PluginRepairPreview
        ));
        assert!(super::parse_cli_args(["poem", "plugin", "repair-preview", "--apply"]).is_err());
        let token = "a".repeat(64);
        assert!(matches!(
            super::parse_cli_args([
                "poem",
                "plugin",
                "repair-apply",
                token.as_str(),
                "--confirm-keep-current"
            ])
            .unwrap()
            .command,
            crate::CliCommand::PluginRepairApply {
                confirm_keep_current: true,
                ..
            }
        ));
        assert!(super::parse_cli_args(["poem", "plugin", "repair-apply", token.as_str()]).is_err());
        assert!(
            super::parse_cli_args(["poem", "plugin", "recovery-status", "unexpected"]).is_err()
        );
        assert!(matches!(
            super::parse_cli_args(["poem", "plugin", "recover", "--preserve-current-setting"])
                .unwrap()
                .command,
            crate::CliCommand::PluginRecoverPreserveSetting
        ));
        assert!(
            matches!(super::parse_cli_args(["poem","plugin","package","source dir","output.pvix"]).unwrap().command,crate::CliCommand::PluginPackage{source,output:Some(output)} if source=="source dir"&&output=="output.pvix")
        );
        assert!(matches!(
            super::parse_cli_args(["poem", "plugin", "package-mcp", "demo", "1.0.0", "mcp.json"])
                .unwrap()
                .command,
            crate::CliCommand::PluginPackageMcp { output: None, .. }
        ));
        assert!(super::parse_cli_args(["poem", "plugin", "recover", "unexpected"]).is_err());
        assert!(super::parse_cli_args(["poem", "plugin", "package"]).is_err());
    }
    #[test]
    fn plugin_provenance_and_plan_require_exactly_one_argument() {
        for alias in ["plugin", "plugins"] {
            assert!(
                matches!(super::parse_cli_args(["poem", alias, "provenance", "poemppt"]).unwrap().command,
                crate::CliCommand::PluginProvenance { id } if id == "poemppt")
            );
            assert!(
                matches!(super::parse_cli_args(["poem", alias, "plan", "D:/catalog files/plugins.json"]).unwrap().command,
                crate::CliCommand::PluginPlan { catalog } if catalog == "D:/catalog files/plugins.json")
            );
            assert!(
                matches!(super::parse_cli_args(["poem", alias, "verify-plan", "D:/catalog files/verify.json"]).unwrap().command,
                crate::CliCommand::PluginVerifyPlan { input } if input == "D:/catalog files/verify.json")
            );
            assert!(
                matches!(super::parse_cli_args(["poem", alias, "plan-source", "D:/plugin files/skill.pvix"]).unwrap().command,
                crate::CliCommand::PluginPlanSource { source } if source == "D:/plugin files/skill.pvix")
            );
            for action in ["provenance", "plan", "plan-source", "verify-plan"] {
                assert!(super::parse_cli_args(["poem", alias, action]).is_err());
                assert!(super::parse_cli_args(["poem", alias, action, "  "]).is_err());
                assert!(super::parse_cli_args(["poem", alias, action, "one", "two"]).is_err());
            }
        }
    }

    #[test]
    fn memory_event_pagination_args_are_validated() {
        assert_eq!(
            super::parse_cli_args(["poem", "memory", "events"])
                .unwrap()
                .command,
            crate::CliCommand::MemoryEvents {
                after: 0,
                limit: 100
            }
        );
        assert_eq!(
            super::parse_cli_args(["poem", "memory", "events", "12", "2"])
                .unwrap()
                .command,
            crate::CliCommand::MemoryEvents {
                after: 12,
                limit: 2
            }
        );
        for args in [
            vec!["poem", "memory", "events", "-1"],
            vec!["poem", "memory", "events", "0", "0"],
            vec!["poem", "memory", "events", "0", "1001"],
            vec!["poem", "memory", "events", "bad"],
            vec!["poem", "memory", "events", "0", "2", "extra"],
        ] {
            assert!(super::parse_cli_args(args).is_err());
        }
    }
    use super::*;
    use crate::CliCommand;

    #[test]
    fn query_prompt_skips_root_system_prompt_flag_values() {
        let parsed = parse_cli_args([
            "poem",
            "query",
            "summarize",
            "--system-prompt",
            "You are terse",
            "--append-system-prompt-file",
            "D:/prompts/extra.md",
            "this",
        ])
        .unwrap();

        assert_eq!(
            parsed.command,
            CliCommand::Query {
                prompt: "summarize this".to_string(),
                resume: None,
            }
        );
    }

    #[test]
    fn agent_teams_flag_is_global_and_not_query_prompt_text() {
        let parsed =
            parse_cli_args(["poem", "--agent-teams", "query", "inspect", "--agent-teams"]).unwrap();

        assert!(parsed.agent_teams_flag);
        assert_eq!(
            parsed.command,
            CliCommand::Query {
                prompt: "inspect".to_string(),
                resume: None,
            }
        );
    }

    #[test]
    fn session_command_matches_ts_remote_session_info_not_local_resume_list() {
        let parsed = parse_cli_args(["poem", "session"]).unwrap();
        assert_eq!(parsed.command, CliCommand::RemoteSessionInfo);

        let remote_list = parse_cli_args(["poem", "remote", "list"]).unwrap();
        assert_eq!(remote_list.command, CliCommand::SessionList);
    }

    #[test]
    fn session_import_parses_portable_bundle_path() {
        let parsed = parse_cli_args(["poem", "session", "import", "exports/chat.json"]).unwrap();
        assert_eq!(
            parsed.command,
            CliCommand::SessionImport {
                path: "exports/chat.json".to_string()
            }
        );
    }

    #[test]
    fn rewind_compatibility_commands_share_the_same_cli_command() {
        for command in ["rewind", "reward", "checkpoint"] {
            let parsed = parse_cli_args(["poem", command]).unwrap();
            assert_eq!(
                parsed.command,
                CliCommand::Rewind { steps: None },
                "command did not map to the shared rewind implementation: {command}"
            );
        }
    }

    #[test]
    fn plugin_file_management_commands_preserve_ids_and_paths() {
        assert_eq!(
            parse_cli_args(["poem", "plugin", "inspect", "D:/plugins/demo"])
                .unwrap()
                .command,
            CliCommand::PluginInspect {
                source: "D:/plugins/demo".into()
            }
        );
        assert_eq!(
            parse_cli_args(["poem", "plugin", "doctor", "demo"])
                .unwrap()
                .command,
            CliCommand::PluginDoctor { id: "demo".into() }
        );
        assert_eq!(
            parse_cli_args(["poem", "plugin", "install", "D:/plugins/demo"])
                .unwrap()
                .command,
            CliCommand::PluginInstall {
                source: "D:/plugins/demo".to_string()
            }
        );
        assert_eq!(
            parse_cli_args([
                "poem",
                "plugins",
                "update",
                "demo@official",
                "D:/plugins/demo-v2",
            ])
            .unwrap()
            .command,
            CliCommand::PluginUpdate {
                id: "demo@official".to_string(),
                source: "D:/plugins/demo-v2".to_string()
            }
        );
        assert_eq!(
            parse_cli_args(["poem", "plugin", "uninstall", "demo@official"])
                .unwrap()
                .command,
            CliCommand::PluginRemove {
                id: "demo@official".to_string()
            }
        );
    }

    #[test]
    fn files_command_is_internal_only_like_ts() {
        let error = parse_cli_args(["poem", "files"]).unwrap_err();
        assert!(error.to_string().contains("USER_TYPE=ant"));

        let parsed = parse_cli_args_with_features(
            ["poem", "files"],
            CliFeatureSnapshot {
                fork_subagent: false,
                user_type_ant: true,
            },
        )
        .unwrap();
        assert_eq!(parsed.command, CliCommand::Files);
    }

    #[test]
    fn tag_command_uses_ts_tag_name_form_not_fake_create_only_form() {
        let ant_features = CliFeatureSnapshot {
            fork_subagent: false,
            user_type_ant: true,
        };
        let parsed = parse_cli_args_with_features(["poem", "tag", "bugfix"], ant_features).unwrap();
        assert_eq!(
            parsed.command,
            CliCommand::TagCreate {
                name: "bugfix".to_string()
            }
        );

        let multi_word =
            parse_cli_args_with_features(["poem", "tag", "release", "candidate"], ant_features)
                .unwrap();
        assert_eq!(
            multi_word.command,
            CliCommand::TagCreate {
                name: "release candidate".to_string()
            }
        );

        let help = parse_cli_args_with_features(["poem", "tag"], ant_features).unwrap();
        assert_eq!(help.command, CliCommand::TagList);

        let error = parse_cli_args(["poem", "tag", "bugfix"]).unwrap_err();
        assert!(error.to_string().contains("USER_TYPE=ant"));
    }

    #[test]
    fn statusline_command_preserves_full_prompt_command_text() {
        let parsed = parse_cli_args(["poem", "statusline", "copy", "my", "zsh", "prompt"]).unwrap();

        assert_eq!(
            parsed.command,
            CliCommand::Statusline {
                prompt: Some("copy my zsh prompt".to_string())
            }
        );
    }

    #[test]
    fn compact_command_preserves_full_instruction_text() {
        let parsed = parse_cli_args(["poem", "compact", "summarize", "this", "thread"]).unwrap();

        assert_eq!(
            parsed.command,
            CliCommand::Compact {
                instructions: Some("summarize this thread".to_string())
            }
        );
    }

    #[test]
    fn branch_and_fork_preserve_full_title_text() {
        let branch = parse_cli_args(["poem", "branch", "My", "Fork"]).unwrap();
        assert!(matches!(
            branch.command,
            CliCommand::Branch { ref name } if name.as_deref() == Some("My Fork")
        ));

        let fork = parse_cli_args(["poem", "fork", "Feature", "Audit"]).unwrap();
        assert!(matches!(
            fork.command,
            CliCommand::Branch { ref name } if name.as_deref() == Some("Feature Audit")
        ));
    }

    #[test]
    fn top_level_fork_always_uses_transcript_branch_runtime() {
        let defaulted = parse_cli_args(["poem", "fork", "feature-a"]).unwrap();
        assert!(matches!(
            defaulted.command,
            CliCommand::Branch { ref name } if name.as_deref() == Some("feature-a")
        ));

        let gated = parse_cli_args_with_features(
            ["poem", "fork", "audit-this"],
            CliFeatureSnapshot {
                fork_subagent: true,
                user_type_ant: false,
            },
        )
        .unwrap();
        assert!(matches!(
            gated.command,
            CliCommand::Branch { ref name } if name.as_deref() == Some("audit-this")
        ));
    }

    #[test]
    fn debug_flag_is_global_and_does_not_affect_command() {
        // --debug 作为全局 flag，不影响命令解析
        let parsed = parse_cli_args(["poem", "--debug"]).unwrap();
        assert!(parsed.debug_mode);
        assert!(matches!(parsed.command, CliCommand::Interactive));

        // --debug 放在命令后面也能识别
        let parsed = parse_cli_args(["poem", "query", "hello", "--debug"]).unwrap();
        assert!(parsed.debug_mode);
        assert!(matches!(
            parsed.command,
            CliCommand::Query { ref prompt, .. } if prompt == "hello"
        ));

        // 不传 --debug 时 debug_mode 为 false
        let parsed = parse_cli_args(["poem"]).unwrap();
        assert!(!parsed.debug_mode);

        // --debug 与其他全局 flag 组合使用
        let parsed = parse_cli_args(["poem", "--debug", "--ide"]).unwrap();
        assert!(parsed.debug_mode);
        assert!(parsed.auto_connect_ide_flag);
    }

    #[test]
    fn channel_flags_are_global_tagged_and_removed_from_query_prompt() {
        let parsed = parse_cli_args([
            "poem",
            "query",
            "review",
            "--channels",
            "plugin:slack@poemai",
            "server:relay",
            "--dangerously-load-development-channels=server:local",
        ])
        .unwrap();
        assert!(matches!(
            parsed.command,
            CliCommand::Query { ref prompt, .. } if prompt == "review"
        ));
        assert_eq!(parsed.channels.len(), 2);
        assert!(parsed.channels.iter().all(|entry| !entry.dev));
        assert_eq!(parsed.development_channels.len(), 1);
        assert!(parsed.development_channels[0].dev);

        let error = parse_cli_args(["poem", "--channels", "slack"]).unwrap_err();
        assert!(error.to_string().contains("must be tagged"));
    }
}

#[cfg(test)]
mod command_argument_regressions {
    use super::*;
    #[test]
    fn prompt_diagnostic_commands_preserve_issue_and_validate_modes() {
        assert!(
            matches!(parse_cli_args(["poem","stuck","worker","slow","--session","selected-1"]).unwrap().command,
            CliCommand::StuckAssist {issue,session:Some(session)} if issue=="worker slow" && session=="selected-1")
        );
        assert!(parse_cli_args(["poem", "stuck", "--session", "../other"]).is_err());
        assert!(parse_cli_args(["poem", "stuck", "--session"]).is_err());
        assert!(parse_cli_args(["poem", "stuck", "--session", "one", "--session", "two"]).is_err());
        assert!(matches!(
            parse_cli_args(["poem", "doctor"]).unwrap().command,
            CliCommand::Doctor
        ));
        assert!(
            matches!(parse_cli_args(["poem", "doctor", "--assist", "MCP", "fails"]).unwrap().command,
            CliCommand::DoctorAssist { issue, prompt_audit:false } if issue == "MCP fails")
        );
        assert!(
            matches!(parse_cli_args(["poem", "doctor", "--prompt-audit"]).unwrap().command,
            CliCommand::DoctorAssist { issue, prompt_audit:true } if issue.is_empty())
        );
        assert!(
            matches!(parse_cli_args(["poem", "debug", "hook", "failed"]).unwrap().command,
            CliCommand::DebugAssist { issue } if issue == "hook failed")
        );
        assert!(parse_cli_args(["poem", "doctor", "--assist", "--prompt-audit"]).is_err());
        assert!(parse_cli_args(["poem", "doctor", "unexpected"]).is_err());
        assert!(parse_cli_args(["poem", "debug", "--write"]).is_err());
    }
    #[test]
    fn memory_recall_preserves_json_and_rejects_extra_arguments() {
        let request = r#"{"memory_scope":"WorkingMemory","top_k":1}"#;
        assert!(
            matches!(parse_cli_args(["poem","memory","recall",request]).unwrap().command,CliCommand::MemoryRecall{request:value} if value==request)
        );
        assert!(parse_cli_args(["poem", "memory", "recall"]).is_err());
        assert!(parse_cli_args(["poem", "memory", "recall", request, "ignored"]).is_err());
    }
    #[test]
    fn login_boolean_options_work_without_following_values() {
        let parsed = parse_cli_args(["poem", "login", "--manual", "--inference-only"]).unwrap();
        assert!(matches!(
            parsed.command,
            CliCommand::Login {
                manual: true,
                inference_only: true,
                ..
            }
        ));
    }
    #[test]
    fn rejects_discarded_arguments_and_missing_option_values() {
        for argv in [
            vec!["poem", "model", "first", "ignored"],
            vec!["poem", "mcp", "tools", "ignored"],
            vec!["poem", "config", "set", "x", "y", "--source"],
            vec!["poem", "login", "--api-key"],
            vec!["poem", "memory", "put", "x", "y", "--ttl", "invalid"],
        ] {
            assert!(
                parse_cli_args(argv.clone()).is_err(),
                "accepted invalid arguments: {argv:?}"
            );
        }
    }
}
