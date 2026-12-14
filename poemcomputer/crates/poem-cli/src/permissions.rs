//! 权限管理模块。
//!
//! 覆盖权限模式展示、切换和规则编辑。

use crate::{CliContext, CliError};
use poem_config::commands::persist_permission_default_mode;
use poem_config::{
    PermissionRuleSet, PermissionSettingsSource, PermissionsConfig, ProjectConfig, ResolvedConfig,
    ResolvedSettingSourceKind, permission_persistence_for_source,
};
use poem_i18n::{t, t_with_params};
use poem_permission::{
    PermissionBehavior, PermissionRuleRecord, PermissionRuleSource,
    permission_rule_value_from_string,
};
use std::path::PathBuf;

/// 返回无需交互确认的内置本地工具。
///
/// 该白名单只包含不会修改工作区、启动子 Agent、访问任意 MCP 或改变外部状态的工具。
/// 显式 permissions.deny / permissions.ask 始终由运行时优先处理。
pub const DEFAULT_PERMISSION_ALLOWLISTED_TOOLS: &[&str] = &[
    "LSP",
    "Skill",
    "ToolSearch",
    "TodoWrite",
    "TaskGet",
    "TaskList",
    "TaskOutput",
    "TeamList",
    // 只读，且只返回调用者自己后代的状态/预算元数据，不含提示词、输出或消息（见 `ListAgents`）。
    "ListAgents",
];

pub const DEFAULT_PERMISSION_ALLOWLISTED_COMMAND_RULES: &[(&str, &str)] = &[
    ("PowerShell", "Get-ChildItem:*"),
    ("PowerShell", "Get-Content:*"),
    ("PowerShell", "Get-Location:*"),
    ("PowerShell", "Get-Item:*"),
    ("PowerShell", "Get-Process:*"),
    ("PowerShell", "Get-Command:*"),
    ("PowerShell", "Select-String:*"),
    ("PowerShell", "Test-Path:*"),
    ("PowerShell", "Measure-Object:*"),
    ("Bash", "ls:*"),
    ("Bash", "pwd"),
    ("Bash", "cat:*"),
    ("Bash", "head:*"),
    ("Bash", "tail:*"),
    ("Bash", "grep:*"),
    ("Bash", "rg:*"),
    ("Bash", "wc:*"),
    ("Bash", "rustc --version"),
    ("Bash", "cargo --version"),
    ("Bash", "node --version"),
    ("Bash", "npm --version"),
    ("Bash", "python --version"),
    ("Bash", "python3 --version"),
    ("Bash", "go version"),
    ("cmd", "dir:*"),
    ("cmd", "type:*"),
    ("cmd", "where:*"),
    ("cmd", "ver"),
    ("cmd", "whoami"),
];

pub fn is_default_permission_allowlisted_tool(tool_name: &str) -> bool {
    DEFAULT_PERMISSION_ALLOWLISTED_TOOLS
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(tool_name))
}

/// 判断 Shell 类调用是否是严格只读、无控制流拼接的默认白名单命令。
pub fn is_default_permission_allowlisted_shell_command(tool_name: &str, command: &str) -> bool {
    let command = command.trim();
    if command.is_empty()
        || command.contains(['\r', '\n', ';', '`'])
        || command.contains("&&")
        || command.contains("||")
        || command.contains("$(")
        || command.contains('>')
        || command.contains('<')
        || command.contains('|')
        || command.contains('&')
    {
        return false;
    }
    let normalized = command.split_whitespace().collect::<Vec<_>>().join(" ");
    if shell_command_has_unsafe_read_flags(tool_name, &normalized) {
        return false;
    }
    DEFAULT_PERMISSION_ALLOWLISTED_COMMAND_RULES
        .iter()
        .filter(|(allowed_tool, _)| {
            allowed_tool.eq_ignore_ascii_case(tool_name)
                || (tool_name.eq_ignore_ascii_case("shell")
                    && allowed_tool.eq_ignore_ascii_case("bash"))
        })
        .any(|(_, pattern)| default_command_rule_matches(&normalized, pattern))
}

fn shell_command_has_unsafe_read_flags(tool_name: &str, command: &str) -> bool {
    if !matches!(tool_name.to_ascii_lowercase().as_str(), "bash" | "shell") {
        return false;
    }
    let mut arguments = command.split_whitespace();
    let executable = arguments.next().unwrap_or_default();
    executable.eq_ignore_ascii_case("rg")
        && arguments.any(|argument| {
            argument.eq_ignore_ascii_case("--pre")
                || argument.to_ascii_lowercase().starts_with("--pre=")
        })
}

fn default_command_rule_matches(command: &str, pattern: &str) -> bool {
    let command = command.to_ascii_lowercase();
    let pattern = pattern.to_ascii_lowercase();
    if let Some(prefix) = pattern.strip_suffix(":*") {
        command == prefix
            || command
                .strip_prefix(prefix)
                .is_some_and(|suffix| suffix.starts_with(' '))
    } else {
        command == pattern
    }
}
/// 权限规则条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRuleDisplay {
    /// 规则来源。
    pub source: PermissionRuleSource,
    /// 权限行为。
    pub behavior: PermissionBehavior,
    /// 旧 settings 规则字符串。
    pub rule: String,
}

/// 渲染权限命令输出。
///
/// 对齐 TS `PermissionRuleList`：展示权限规则列表。
/// 支持通过 `--add` 和 `--remove` 参数直接添加/删除规则。
pub fn render_permissions(context: &CliContext) -> Result<String, CliError> {
    let mut lines = vec!["PoemAI permissions".to_string(), String::new()];
    lines.push(render_permissions_audit_snapshot(context));
    lines.push(String::new());
    lines.push("hint=Use `poem permissions --add <rule> --behavior <allow|deny|ask> --source <user|project|local>` to add rules.".to_string());
    lines.push("hint=Use `poem permissions --remove <rule> --behavior <allow|deny|ask> --source <user|project|local>` to remove rules.".to_string());
    Ok(lines.join("\n"))
}

/// 添加权限规则。
///
/// 对齐 TS `AddPermissionRules` + `persistPermissionUpdate`：
/// - 支持 allow / deny / ask 三种行为
/// - 支持 user / project / local 三种 source
pub fn render_permissions_add_rule(
    context: &mut CliContext,
    rule: &str,
    behavior: &str,
    source: Option<&str>,
) -> Result<String, CliError> {
    let rule = rule.trim();
    if rule.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.permissionRuleCannotBeEmpty").to_string(),
        });
    }

    // 验证 behavior
    if !matches!(behavior, "allow" | "deny" | "ask") {
        return Err(CliError::Config {
            reason: t_with_params(
                "cli.unsupportedPermissionBehavior",
                &[("behavior", behavior)],
            ),
        });
    }

    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }

    let source_kind = source
        .and_then(PermissionSettingsSource::parse)
        .unwrap_or(PermissionSettingsSource::UserSettings);
    let persistence = permission_persistence_for_source(&context.runtime_config, source_kind)
        .ok_or_else(|| CliError::Config {
            reason: t_with_params(
                "cli.writablePermissionSourceNotFound",
                &[("source", source_kind.as_str())],
            ),
        })?;
    persistence
        .persist_rule(rule, behavior)
        .map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?;
    let config_path = persistence.path().to_path_buf();

    Ok([
        "permissions: add".to_string(),
        format!("rule={rule}"),
        format!("behavior={behavior}"),
        format!("source={}", source.unwrap_or("user")),
        format!("config_path={}", config_path.display()),
        "config_persisted=true".to_string(),
    ]
    .join("\n"))
}

/// 删除权限规则。
///
/// 对齐 TS `RuleDetails` 删除确认 + `deletePermissionRule`：
/// - 支持 allow / deny / ask 三种行为
/// - 支持 user / project / local 三种 source
pub fn render_permissions_remove_rule(
    context: &mut CliContext,
    rule: &str,
    behavior: &str,
    source: Option<&str>,
) -> Result<String, CliError> {
    let rule = rule.trim();
    if rule.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.permissionRuleCannotBeEmpty").to_string(),
        });
    }

    // 验证 behavior
    if !matches!(behavior, "allow" | "deny" | "ask") {
        return Err(CliError::Config {
            reason: t_with_params(
                "cli.unsupportedPermissionBehavior",
                &[("behavior", behavior)],
            ),
        });
    }

    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }

    let source_kind = source
        .and_then(PermissionSettingsSource::parse)
        .unwrap_or(PermissionSettingsSource::UserSettings);
    let persistence = permission_persistence_for_source(&context.runtime_config, source_kind)
        .ok_or_else(|| CliError::Config {
            reason: t_with_params(
                "cli.writablePermissionSourceNotFound",
                &[("source", source_kind.as_str())],
            ),
        })?;
    persistence
        .remove_rule(rule, behavior)
        .map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?;
    let config_path = persistence.path().to_path_buf();

    Ok([
        "permissions: remove".to_string(),
        format!("rule={rule}"),
        format!("behavior={behavior}"),
        format!("source={}", source.unwrap_or("user")),
        format!("config_path={}", config_path.display()),
        "config_persisted=true".to_string(),
    ]
    .join("\n"))
}

/// Atomically replace the complete allow/deny/ask rule set using the same
/// destination resolution and validation as the TUI permission editor.
pub fn replace_permission_rule_set(
    context: &CliContext,
    source: Option<&str>,
    allow: &[String],
    deny: &[String],
    ask: &[String],
) -> Result<PathBuf, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    let source_kind = source
        .and_then(PermissionSettingsSource::parse)
        .unwrap_or(PermissionSettingsSource::UserSettings);
    let persistence = permission_persistence_for_source(&context.runtime_config, source_kind)
        .ok_or_else(|| CliError::Config {
            reason: t_with_params(
                "cli.writablePermissionSourceNotFound",
                &[("source", source_kind.as_str())],
            ),
        })?;
    persistence
        .replace_rule_set(PermissionRuleSet::new(
            allow.to_vec(),
            deny.to_vec(),
            ask.to_vec(),
        ))
        .map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?;
    let config_path = persistence.path().to_path_buf();
    poem_config::clear_global_cache();
    Ok(config_path)
}

fn writable_user_settings_path(context: &CliContext) -> Option<PathBuf> {
    permission_persistence_for_source(
        &context.runtime_config,
        PermissionSettingsSource::UserSettings,
    )
    .map(|persistence| persistence.path().to_path_buf())
}

fn render_permissions_audit_snapshot(context: &CliContext) -> String {
    let mode = &context.runtime_config.permission_mode;
    let behavior = match mode.trim() {
        "allow" | "allowall" | "allow-all" | "bypass" | "bypassPermissions" | "yolo" => {
            "non_readonly_tools=allow"
        }
        "deny" | "denyall" | "deny-all" | "dontAsk" => "non_readonly_tools=deny",
        _ => "non_readonly_tools=ask",
    };

    let mut lines = Vec::new();
    lines.push("PoemAI permissions".to_string());
    lines.push(format!("mode={}", mode));
    lines.push(behavior.to_string());
    lines.push(format!(
        "workspace={}",
        context.workspace_root.to_string_lossy()
    ));

    let rules = resolved_permission_rule_displays(&context.runtime_config);
    if !rules.is_empty() {
        lines.push(String::new());
        lines.push(t_with_params(
            "cli.permissionRulesCount",
            &[("count", &rules.len().to_string())],
        ));
        for rule in &rules {
            lines.push(format!(
                "  {} [{}] {}",
                rule.source.as_str(),
                rule.behavior.as_str(),
                rule.rule
            ));
        }
    }

    lines.join("\n")
}

fn resolved_permission_rule_displays(config: &ResolvedConfig) -> Vec<PermissionRuleDisplay> {
    if config.settings_sources.is_empty() {
        return project_permission_rule_displays(
            &config.project,
            PermissionRuleSource::ProjectSettings,
        );
    }
    if config.settings_sources.iter().any(|source| {
        source.source == ResolvedSettingSourceKind::PolicySettings
            && source.config.allow_managed_permission_rules_only == Some(true)
    }) {
        return config
            .settings_sources
            .iter()
            .filter(|source| source.source == ResolvedSettingSourceKind::PolicySettings)
            .flat_map(|source| {
                permission_rule_displays_from_config(
                    &source.config.permissions,
                    permission_rule_source_from_resolved_kind(source.source),
                )
            })
            .collect();
    }
    config
        .settings_sources
        .iter()
        .flat_map(|source| {
            permission_rule_displays_from_config(
                &source.config.permissions,
                permission_rule_source_from_resolved_kind(source.source),
            )
        })
        .collect()
}

fn permission_rule_source_from_resolved_kind(
    source: ResolvedSettingSourceKind,
) -> PermissionRuleSource {
    match source {
        ResolvedSettingSourceKind::UserSettings => PermissionRuleSource::UserSettings,
        ResolvedSettingSourceKind::ProjectSettings => PermissionRuleSource::ProjectSettings,
        ResolvedSettingSourceKind::LocalSettings => PermissionRuleSource::LocalSettings,
        ResolvedSettingSourceKind::FlagSettings => PermissionRuleSource::FlagSettings,
        ResolvedSettingSourceKind::PolicySettings => PermissionRuleSource::PolicySettings,
    }
}

/// 切换权限模式。
///
/// `context` 是 CLI 上下文；`new_mode` 是新模式名称。
pub fn switch_permission_mode(
    context: &mut CliContext,
    new_mode: &str,
) -> Result<String, CliError> {
    let valid_modes = [
        "ask",
        "default",
        "plan",
        "acceptEdits",
        "bypassPermissions",
        "dontAsk",
        "auto",
        "yolo",
        "allow",
        "deny",
    ];
    if !valid_modes.contains(&new_mode) {
        return Err(CliError::Config {
            reason: t_with_params(
                "cli.invalidPermissionMode",
                &[("mode", new_mode), ("valid", &format!("{:?}", valid_modes))],
            ),
        });
    }
    let old_mode = context.runtime_config.permission_mode.clone();
    let settings_path = writable_user_settings_path(context).ok_or_else(|| CliError::Config {
        reason: t_with_params(
            "cli.permissions.noWritableSettingsPath",
            &[("old", old_mode.as_str()), ("new", new_mode)],
        ),
    })?;

    persist_permission_default_mode(&settings_path, new_mode).map_err(|error| {
        CliError::Config {
            reason: error.to_string(),
        }
    })?;

    context.runtime_config.permission_mode = new_mode.to_string();
    context.runtime_config.project.permission_mode = new_mode.to_string();
    context
        .config
        .insert("permissionMode".to_string(), new_mode.to_string());

    Ok(format!(
        "Permission mode changed from {old_mode} to {new_mode}.\nconfig_persisted=true\nconfig_path={}",
        settings_path.display()
    ))
}

/// 将项目配置中的权限规则转换为带来源的权限记录。
///
/// `source` 必须由调用方按实际配置来源传入。若配置已经过多层合并，则只能安全地
/// 使用调用方明确知道的来源，不能从 `ProjectConfig` 本身反推原始 settings source。
pub fn project_permission_rules(
    project: &ProjectConfig,
    source: PermissionRuleSource,
) -> Vec<PermissionRuleRecord> {
    permission_rules_from_config(&project.permissions, source)
}

/// 将权限配置转换为带来源的权限记录。
pub fn permission_rules_from_config(
    permissions: &PermissionsConfig,
    source: PermissionRuleSource,
) -> Vec<PermissionRuleRecord> {
    let mut rules = Vec::new();
    append_permission_records(
        &mut rules,
        source,
        PermissionBehavior::Allow,
        &permissions.allow,
    );
    append_permission_records(
        &mut rules,
        source,
        PermissionBehavior::Deny,
        &permissions.deny,
    );
    append_permission_records(
        &mut rules,
        source,
        PermissionBehavior::Ask,
        &permissions.ask,
    );
    rules
}

fn append_permission_records(
    rules: &mut Vec<PermissionRuleRecord>,
    source: PermissionRuleSource,
    behavior: PermissionBehavior,
    rule_strings: &[String],
) {
    for rule in rule_strings {
        rules.push(PermissionRuleRecord {
            source,
            behavior,
            rule_value: permission_rule_value_from_string(rule),
        });
    }
}

fn project_permission_rule_displays(
    project: &ProjectConfig,
    source: PermissionRuleSource,
) -> Vec<PermissionRuleDisplay> {
    permission_rule_displays_from_config(&project.permissions, source)
}

fn permission_rule_displays_from_config(
    permissions: &PermissionsConfig,
    source: PermissionRuleSource,
) -> Vec<PermissionRuleDisplay> {
    let mut rules = Vec::new();
    append_permission_display_rules(
        &mut rules,
        source,
        PermissionBehavior::Allow,
        &permissions.allow,
    );
    append_permission_display_rules(
        &mut rules,
        source,
        PermissionBehavior::Deny,
        &permissions.deny,
    );
    append_permission_display_rules(
        &mut rules,
        source,
        PermissionBehavior::Ask,
        &permissions.ask,
    );
    rules
}

fn append_permission_display_rules(
    rules: &mut Vec<PermissionRuleDisplay>,
    source: PermissionRuleSource,
    behavior: PermissionBehavior,
    rule_strings: &[String],
) {
    for rule in rule_strings {
        rules.push(PermissionRuleDisplay {
            source,
            behavior,
            rule: rule.clone(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_config::{ResolvedSettingSourceKind, ResolvedSettingsSource};

    #[test]
    fn default_safe_tool_allowlist_excludes_network_agent_and_file_mutation() {
        for tool in [
            "LSP",
            "Skill",
            "ToolSearch",
            "TodoWrite",
            "TaskGet",
            "TaskList",
        ] {
            assert!(is_default_permission_allowlisted_tool(tool), "{tool}");
        }
        for tool in [
            "Read", "Write", "Edit", "WebFetch", "McpCall", "Agent", "Bash",
        ] {
            assert!(!is_default_permission_allowlisted_tool(tool), "{tool}");
        }
    }

    #[test]
    fn default_shell_allowlist_accepts_simple_reads_and_rejects_control_flow() {
        assert!(is_default_permission_allowlisted_shell_command(
            "PowerShell",
            "Get-ChildItem -Force"
        ));
        assert!(is_default_permission_allowlisted_shell_command(
            "Bash",
            "rg TODO src"
        ));
        assert!(!is_default_permission_allowlisted_shell_command(
            "PowerShell",
            "Get-ChildItem; Remove-Item target"
        ));
        assert!(!is_default_permission_allowlisted_shell_command(
            "Bash",
            "find . -delete"
        ));
        assert!(!is_default_permission_allowlisted_shell_command(
            "Bash",
            "git diff --output=changes.patch"
        ));
        assert!(!is_default_permission_allowlisted_shell_command(
            "Bash",
            "rg --pre malicious-helper TODO src"
        ));
        assert!(!is_default_permission_allowlisted_shell_command(
            "Bash",
            "cargo test"
        ));
    }

    #[test]
    fn permissions_command_renders_permissions_snapshot_with_hints() {
        let context = CliContext::snapshot();
        let output = render_permissions(&context).unwrap();
        assert!(output.contains("PoemAI permissions"));
        assert!(output.contains("mode="));
        assert!(output.contains("hint=Use `poem permissions --add"));
        assert!(!output.contains("permissions: fail-closed"));
    }

    #[test]
    fn allowed_tools_alias_renders_same_permissions_snapshot() {
        let parsed = crate::parse_cli_args(["poem", "allowed-tools"]).unwrap();
        assert_eq!(parsed.command, crate::CliCommand::Permissions);
        let mut context = CliContext::snapshot();
        let output = crate::run_cli(parsed.command, &mut context).unwrap().stdout;
        assert!(output.contains("PoemAI permissions"));
        assert!(output.contains("mode="));
        assert!(!output.contains("permissions: fail-closed"));
    }

    #[test]
    fn permissions_audit_snapshot_renders_rules() {
        let mut context = CliContext::snapshot();
        context
            .runtime_config
            .project
            .permissions
            .allow
            .push("Read(src/**)".to_string());
        context
            .runtime_config
            .project
            .permissions
            .deny
            .push("Bash(rm:*)".to_string());
        context
            .runtime_config
            .project
            .permissions
            .ask
            .push("Edit(secret/**)".to_string());
        let output = render_permissions_audit_snapshot(&context);
        assert!(output.contains("projectSettings [allow] Read(src/**)"));
        assert!(output.contains("projectSettings [deny] Bash(rm:*)"));
        assert!(output.contains("projectSettings [ask] Edit(secret/**)"));
    }

    #[test]
    fn permissions_render_rules_with_resolved_setting_sources_like_ts_disk_loader() {
        let mut context = CliContext::snapshot();
        context.runtime_config.project.permissions.allow = vec!["Read(src/**)".to_string()];
        context.runtime_config.project.permissions.deny = vec!["Bash(rm:*)".to_string()];
        context.runtime_config.settings_sources = vec![
            ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::ProjectSettings,
                ProjectConfig::parse_legacy_json_sample(
                    r#"{"permissions":{"allow":["Read(project/**)"]}}"#,
                )
                .unwrap(),
                None,
            ),
            ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::LocalSettings,
                ProjectConfig::parse_legacy_json_sample(
                    r#"{"permissions":{"deny":["Bash(rm:*)"]}}"#,
                )
                .unwrap(),
                None,
            ),
            ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::FlagSettings,
                ProjectConfig::parse_legacy_json_sample(
                    r#"{"permissions":{"ask":["Edit(secret/**)"]}}"#,
                )
                .unwrap(),
                None,
            ),
        ];

        let output = render_permissions_audit_snapshot(&context);

        assert!(output.contains("projectSettings [allow] Read(project/**)"));
        assert!(output.contains("localSettings [deny] Bash(rm:*)"));
        assert!(output.contains("flagSettings [ask] Edit(secret/**)"));
        assert!(!output.contains("projectSettings [allow] Read(src/**)"));
        assert!(!output.contains("projectSettings [deny] Bash(rm:*)"));
    }

    #[test]
    fn permissions_render_only_policy_rules_when_managed_only_is_enabled() {
        let mut context = CliContext::snapshot();
        context.runtime_config.settings_sources = vec![
            ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::ProjectSettings,
                ProjectConfig::parse_legacy_json_sample(
                    r#"{"permissions":{"allow":["Read(project/**)"]}}"#,
                )
                .unwrap(),
                None,
            ),
            ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::PolicySettings,
                ProjectConfig::parse_legacy_json_sample(
                    r#"{"allowManagedPermissionRulesOnly":true,"permissions":{"deny":["Bash(rm:*)"]}}"#,
                )
                .unwrap(),
                None,
            ),
        ];

        let output = render_permissions_audit_snapshot(&context);

        assert!(output.contains("policySettings [deny] Bash(rm:*)"));
        assert!(!output.contains("projectSettings [allow] Read(project/**)"));
    }

    #[test]
    fn permissions_do_not_render_fake_default_rules() {
        let context = CliContext::snapshot();
        let output = render_permissions_audit_snapshot(&context);
        assert!(!output.contains("file_read"));
        assert!(!output.contains("shell_exec"));
        assert!(!output.contains("rules ("));
    }

    #[test]
    fn project_permission_rules_convert_config_to_source_tagged_records() {
        let mut context = CliContext::snapshot();
        context.runtime_config.project.permissions.allow =
            vec!["Read(src/**)".to_string(), "Task".to_string()];
        context.runtime_config.project.permissions.deny = vec!["Bash(rm:*)".to_string()];
        context.runtime_config.project.permissions.ask = vec!["Edit(secret/**)".to_string()];

        let rules = project_permission_rules(
            &context.runtime_config.project,
            PermissionRuleSource::LocalSettings,
        );

        assert_eq!(rules.len(), 4);
        assert!(
            rules
                .iter()
                .all(|rule| rule.source == PermissionRuleSource::LocalSettings)
        );
        assert_eq!(rules[0].behavior, PermissionBehavior::Allow);
        assert_eq!(rules[0].rule_value.tool_name, "Read");
        assert_eq!(rules[0].rule_value.rule_content.as_deref(), Some("src/**"));
        assert_eq!(rules[1].rule_value.tool_name, "Agent");
        assert_eq!(rules[2].behavior, PermissionBehavior::Deny);
        assert_eq!(rules[3].behavior, PermissionBehavior::Ask);
    }

    #[test]
    fn permission_mode_switch() {
        let mut context = CliContext::snapshot();
        let dir = temp_dir("poem-cli-permission-mode-switch");
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"unknown":{"keep":true},"permissions":{"allow":["Read"]}}"#,
        )
        .unwrap();
        inject_user_settings_path(&mut context, &settings_path);

        let output = switch_permission_mode(&mut context, "acceptEdits").unwrap();

        assert!(output.contains("Permission mode changed from"));
        assert!(output.contains("config_persisted=true"));
        assert_eq!(context.runtime_config.permission_mode, "acceptEdits");
        assert_eq!(
            context.runtime_config.project.permission_mode,
            "acceptEdits"
        );
        assert_eq!(
            context.config.get("permissionMode").map(String::as_str),
            Some("acceptEdits")
        );
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["permissions"]["defaultMode"], "acceptEdits");
        assert_eq!(
            persisted["permissions"]["allow"],
            serde_json::json!(["Read"])
        );
        assert_eq!(persisted["unknown"]["keep"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn permission_mode_switch_accepts_ts_modes_and_persists_like_ts() {
        for mode in [
            "default",
            "plan",
            "acceptEdits",
            "bypassPermissions",
            "dontAsk",
            "auto",
            "yolo",
        ] {
            let dir = temp_dir(&format!("poem-cli-permission-mode-{mode}"));
            let settings_path = dir.join("settings.json");
            let mut context = CliContext::snapshot();
            inject_user_settings_path(&mut context, &settings_path);

            let output = switch_permission_mode(&mut context, mode).unwrap();

            assert!(output.contains("config_persisted=true"));
            assert_eq!(context.runtime_config.permission_mode, mode);
            let persisted: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
            assert_eq!(persisted["permissions"]["defaultMode"], mode);
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn permissions_render_ts_modes_with_coarse_core_behavior() {
        let mut context = CliContext::snapshot();
        for (mode, behavior) in [
            ("plan", "non_readonly_tools=ask"),
            ("acceptEdits", "non_readonly_tools=ask"),
            ("bypassPermissions", "non_readonly_tools=allow"),
            ("dontAsk", "non_readonly_tools=deny"),
            ("yolo", "non_readonly_tools=allow"),
        ] {
            context.runtime_config.permission_mode = mode.to_string();
            let output = render_permissions_audit_snapshot(&context);
            assert!(output.contains(&format!("mode={mode}")));
            assert!(output.contains(behavior));
        }
    }

    #[test]
    fn permission_mode_rejects_invalid() {
        let mut context = CliContext::snapshot();
        assert!(switch_permission_mode(&mut context, "invalid").is_err());
    }

    #[test]
    fn permission_rules_from_empty_config_are_empty() {
        let rules = permission_rules_from_config(
            &PermissionsConfig::default(),
            PermissionRuleSource::ProjectSettings,
        );
        assert!(rules.is_empty());
    }

    fn inject_user_settings_path(context: &mut CliContext, settings_path: &std::path::Path) {
        context.runtime_config.settings_sources = vec![ResolvedSettingsSource::new(
            ResolvedSettingSourceKind::UserSettings,
            ProjectConfig::default(),
            Some(settings_path.to_path_buf()),
        )];
    }

    fn temp_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
