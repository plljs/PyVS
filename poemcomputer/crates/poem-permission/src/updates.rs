//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：updates.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 权限更新。
//!
//! 对齐 TS `utils/permissions/PermissionUpdate.ts` 与
//! `PermissionUpdateSchema.ts` 的纯数据更新逻辑。本模块不直接读写
//! settings 文件；持久化由调用方根据 `supports_persistence` 结果接入。

use crate::dangerous_patterns::is_dangerous_permission_for_user_type;
use crate::mode::PermissionMode;
use crate::rule_parser::{
    PermissionRuleValue, permission_rule_value_from_string, permission_rule_value_to_string,
};
use std::collections::HashMap;

/// 权限行为。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PermissionBehavior {
    /// 允许。
    Allow,
    /// 拒绝。
    Deny,
    /// 询问。
    Ask,
}

impl PermissionBehavior {
    /// 从旧配置字符串解析权限行为。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "allow" => Some(Self::Allow),
            "deny" => Some(Self::Deny),
            "ask" => Some(Self::Ask),
            _ => None,
        }
    }

    /// 返回旧配置字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::Ask => "ask",
        }
    }
}

/// 权限规则来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PermissionRuleSource {
    /// 用户全局设置。
    UserSettings,
    /// 项目共享设置。
    ProjectSettings,
    /// 项目本地设置。
    LocalSettings,
    /// `--settings` 运行时设置。
    FlagSettings,
    /// 企业托管策略。
    PolicySettings,
    /// CLI 参数。
    CliArg,
    /// slash command frontmatter。
    Command,
    /// 当前会话内存。
    Session,
}

impl PermissionRuleSource {
    /// 从旧配置字符串解析规则来源。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "userSettings" => Some(Self::UserSettings),
            "projectSettings" => Some(Self::ProjectSettings),
            "localSettings" => Some(Self::LocalSettings),
            "flagSettings" => Some(Self::FlagSettings),
            "policySettings" => Some(Self::PolicySettings),
            "cliArg" => Some(Self::CliArg),
            "command" => Some(Self::Command),
            "session" => Some(Self::Session),
            _ => None,
        }
    }

    /// 返回旧配置字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserSettings => "userSettings",
            Self::ProjectSettings => "projectSettings",
            Self::LocalSettings => "localSettings",
            Self::FlagSettings => "flagSettings",
            Self::PolicySettings => "policySettings",
            Self::CliArg => "cliArg",
            Self::Command => "command",
            Self::Session => "session",
        }
    }

    /// 返回旧版 warning 中使用的来源展示文本。
    pub fn display_string(self) -> &'static str {
        match self {
            Self::UserSettings => "user settings",
            Self::ProjectSettings => "project settings",
            Self::LocalSettings => "local settings",
            Self::FlagSettings => "flag settings",
            Self::PolicySettings => "policy settings",
            Self::CliArg => "CLI arguments",
            Self::Command => "command",
            Self::Session => "session",
        }
    }
}

/// 权限更新可写入的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PermissionUpdateDestination {
    /// 用户全局设置。
    UserSettings,
    /// 项目共享设置。
    ProjectSettings,
    /// 项目本地设置。
    LocalSettings,
    /// 当前会话内存。
    Session,
    /// CLI 参数。
    CliArg,
}

impl PermissionUpdateDestination {
    /// 从旧配置字符串解析更新目标。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "userSettings" => Some(Self::UserSettings),
            "projectSettings" => Some(Self::ProjectSettings),
            "localSettings" => Some(Self::LocalSettings),
            "session" => Some(Self::Session),
            "cliArg" => Some(Self::CliArg),
            _ => None,
        }
    }

    /// 返回旧配置字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserSettings => "userSettings",
            Self::ProjectSettings => "projectSettings",
            Self::LocalSettings => "localSettings",
            Self::Session => "session",
            Self::CliArg => "cliArg",
        }
    }

    /// 转换为规则来源。
    pub fn as_rule_source(self) -> PermissionRuleSource {
        match self {
            Self::UserSettings => PermissionRuleSource::UserSettings,
            Self::ProjectSettings => PermissionRuleSource::ProjectSettings,
            Self::LocalSettings => PermissionRuleSource::LocalSettings,
            Self::Session => PermissionRuleSource::Session,
            Self::CliArg => PermissionRuleSource::CliArg,
        }
    }
}

/// 判断更新目标是否支持持久化。
///
/// 对齐 TS `supportsPersistence`：只有 local/user/project settings 可写。
pub fn supports_persistence(destination: PermissionUpdateDestination) -> bool {
    matches!(
        destination,
        PermissionUpdateDestination::LocalSettings
            | PermissionUpdateDestination::UserSettings
            | PermissionUpdateDestination::ProjectSettings
    )
}

/// 附加工作目录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdditionalWorkingDirectory {
    /// 目录路径。
    pub path: String,
    /// 来源。
    pub source: PermissionRuleSource,
}

/// 按来源保存的权限规则字符串。
pub type ToolPermissionRulesBySource = HashMap<PermissionRuleSource, Vec<String>>;

/// 工具权限上下文。
///
/// 该结构是 TS `ToolPermissionContext` 在权限 crate 内的纯数据镜像。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPermissionContext {
    /// 当前权限模式。
    pub mode: PermissionMode,
    /// 附加工作目录。
    pub additional_working_directories: HashMap<String, AdditionalWorkingDirectory>,
    /// 始终允许规则。
    pub always_allow_rules: ToolPermissionRulesBySource,
    /// 始终拒绝规则。
    pub always_deny_rules: ToolPermissionRulesBySource,
    /// 始终询问规则。
    pub always_ask_rules: ToolPermissionRulesBySource,
    /// bypass 模式是否可用。
    pub is_bypass_permissions_mode_available: bool,
    /// 被自动模式剥离的危险规则。
    pub stripped_dangerous_rules: Option<ToolPermissionRulesBySource>,
    /// 是否应避免权限弹窗。
    pub should_avoid_permission_prompts: bool,
    /// 是否在展示弹窗前等待自动检查。
    pub await_automated_checks_before_dialog: bool,
    /// 进入 plan 前的模式。
    pub pre_plan_mode: Option<PermissionMode>,
    /// auto 模式是否可用。
    pub is_auto_mode_available: bool,
}

impl Default for ToolPermissionContext {
    fn default() -> Self {
        Self {
            mode: PermissionMode::Default,
            additional_working_directories: HashMap::new(),
            always_allow_rules: HashMap::new(),
            always_deny_rules: HashMap::new(),
            always_ask_rules: HashMap::new(),
            is_bypass_permissions_mode_available: false,
            stripped_dangerous_rules: None,
            should_avoid_permission_prompts: false,
            await_automated_checks_before_dialog: false,
            pre_plan_mode: None,
            is_auto_mode_available: false,
        }
    }
}

/// 带来源和行为的权限规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRuleRecord {
    /// 来源。
    pub source: PermissionRuleSource,
    /// 行为。
    pub behavior: PermissionBehavior,
    /// 规则值。
    pub rule_value: PermissionRuleValue,
}

/// 权限更新。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionUpdate {
    /// 添加规则。
    AddRules {
        /// 规则值。
        rules: Vec<PermissionRuleValue>,
        /// 行为。
        behavior: PermissionBehavior,
        /// 目标。
        destination: PermissionUpdateDestination,
    },
    /// 替换规则。
    ReplaceRules {
        /// 规则值。
        rules: Vec<PermissionRuleValue>,
        /// 行为。
        behavior: PermissionBehavior,
        /// 目标。
        destination: PermissionUpdateDestination,
    },
    /// 删除规则。
    RemoveRules {
        /// 规则值。
        rules: Vec<PermissionRuleValue>,
        /// 行为。
        behavior: PermissionBehavior,
        /// 目标。
        destination: PermissionUpdateDestination,
    },
    /// 设置模式。
    SetMode {
        /// 目标模式。
        mode: PermissionMode,
        /// 目标。
        destination: PermissionUpdateDestination,
    },
    /// 添加附加目录。
    AddDirectories {
        /// 目录列表。
        directories: Vec<String>,
        /// 目标。
        destination: PermissionUpdateDestination,
    },
    /// 删除附加目录。
    RemoveDirectories {
        /// 目录列表。
        directories: Vec<String>,
        /// 目标。
        destination: PermissionUpdateDestination,
    },
}

/// 提取更新中的规则值。
pub fn extract_rules(updates: Option<&[PermissionUpdate]>) -> Vec<PermissionRuleValue> {
    updates
        .unwrap_or_default()
        .iter()
        .flat_map(|update| match update {
            PermissionUpdate::AddRules { rules, .. } => rules.clone(),
            _ => Vec::new(),
        })
        .collect()
}

/// 判断更新集合中是否包含规则。
pub fn has_rules(updates: Option<&[PermissionUpdate]>) -> bool {
    !extract_rules(updates).is_empty()
}

/// 应用单个权限更新。
pub fn apply_permission_update(
    context: &ToolPermissionContext,
    update: &PermissionUpdate,
) -> ToolPermissionContext {
    let mut updated = context.clone();
    match update {
        PermissionUpdate::SetMode { mode, .. } => {
            updated.mode = *mode;
        }
        PermissionUpdate::AddRules {
            rules,
            behavior,
            destination,
        } => {
            let bucket = rules_bucket_mut(&mut updated, *behavior);
            bucket
                .entry(destination.as_rule_source())
                .or_default()
                .extend(rules.iter().map(permission_rule_value_to_string));
        }
        PermissionUpdate::ReplaceRules {
            rules,
            behavior,
            destination,
        } => {
            let bucket = rules_bucket_mut(&mut updated, *behavior);
            bucket.insert(
                destination.as_rule_source(),
                rules.iter().map(permission_rule_value_to_string).collect(),
            );
        }
        PermissionUpdate::RemoveRules {
            rules,
            behavior,
            destination,
        } => {
            let rules_to_remove: std::collections::HashSet<String> =
                rules.iter().map(permission_rule_value_to_string).collect();
            let bucket = rules_bucket_mut(&mut updated, *behavior);
            let existing = bucket.entry(destination.as_rule_source()).or_default();
            existing.retain(|rule| !rules_to_remove.contains(rule));
        }
        PermissionUpdate::AddDirectories {
            directories,
            destination,
        } => {
            for directory in directories {
                updated.additional_working_directories.insert(
                    directory.clone(),
                    AdditionalWorkingDirectory {
                        path: directory.clone(),
                        source: destination.as_rule_source(),
                    },
                );
            }
        }
        PermissionUpdate::RemoveDirectories { directories, .. } => {
            for directory in directories {
                updated.additional_working_directories.remove(directory);
            }
        }
    }
    updated
}

/// 应用多个权限更新。
pub fn apply_permission_updates(
    context: &ToolPermissionContext,
    updates: &[PermissionUpdate],
) -> ToolPermissionContext {
    updates.iter().fold(context.clone(), |current, update| {
        apply_permission_update(&current, update)
    })
}

/// 将权限规则叠加到上下文。
///
/// 对齐 TS `applyPermissionRulesToPermissionContext`：用于初始启动加载，按
/// `source + behavior` 分组后追加规则，不清空已有规则。
pub fn apply_permission_rules_to_context(
    context: &ToolPermissionContext,
    rules: &[PermissionRuleRecord],
) -> ToolPermissionContext {
    let mut updated = context.clone();
    for rule in rules {
        rules_bucket_mut(&mut updated, rule.behavior)
            .entry(rule.source)
            .or_default()
            .push(permission_rule_value_to_string(&rule.rule_value));
    }
    updated
}

/// 从磁盘规则同步上下文。
///
/// 对齐 TS `syncPermissionRulesFromDisk`：先清空磁盘来源的 allow/deny/ask，避免
/// settings 删除规则后旧规则残留；当托管策略启用“只允许托管规则”时，也清空
/// user/project/local/cli/session 来源。
pub fn sync_permission_rules_from_disk(
    context: &ToolPermissionContext,
    rules: &[PermissionRuleRecord],
    allow_managed_permission_rules_only: bool,
) -> ToolPermissionContext {
    let mut updated = context.clone();

    if allow_managed_permission_rules_only {
        for source in [
            PermissionRuleSource::UserSettings,
            PermissionRuleSource::ProjectSettings,
            PermissionRuleSource::LocalSettings,
            PermissionRuleSource::CliArg,
            PermissionRuleSource::Session,
        ] {
            clear_rules_for_source(&mut updated, source);
        }
    }

    for source in [
        PermissionRuleSource::UserSettings,
        PermissionRuleSource::ProjectSettings,
        PermissionRuleSource::LocalSettings,
    ] {
        clear_rules_for_source(&mut updated, source);
    }

    for rule in rules {
        rules_bucket_mut(&mut updated, rule.behavior)
            .entry(rule.source)
            .or_default()
            .push(permission_rule_value_to_string(&rule.rule_value));
    }

    updated
}

/// 判断规则来源是否可作为权限更新目标。
///
/// 对齐 TS `isPermissionUpdateDestination`：`flagSettings`、`policySettings`
/// 与 `command` 只能参与判定，不能通过权限更新被剥离或恢复。
pub fn is_permission_update_destination(source: PermissionRuleSource) -> bool {
    matches!(
        source,
        PermissionRuleSource::UserSettings
            | PermissionRuleSource::ProjectSettings
            | PermissionRuleSource::LocalSettings
            | PermissionRuleSource::Session
            | PermissionRuleSource::CliArg
    )
}

fn destination_from_source(source: PermissionRuleSource) -> Option<PermissionUpdateDestination> {
    match source {
        PermissionRuleSource::UserSettings => Some(PermissionUpdateDestination::UserSettings),
        PermissionRuleSource::ProjectSettings => Some(PermissionUpdateDestination::ProjectSettings),
        PermissionRuleSource::LocalSettings => Some(PermissionUpdateDestination::LocalSettings),
        PermissionRuleSource::Session => Some(PermissionUpdateDestination::Session),
        PermissionRuleSource::CliArg => Some(PermissionUpdateDestination::CliArg),
        PermissionRuleSource::FlagSettings
        | PermissionRuleSource::PolicySettings
        | PermissionRuleSource::Command => None,
    }
}

fn is_dangerous_classifier_rule_for_user_type(
    rule_value: &PermissionRuleValue,
    user_type: Option<&str>,
) -> bool {
    if user_type == Some("ant") && rule_value.tool_name == "Tmux" {
        return true;
    }
    match rule_value.tool_name.as_str() {
        "Bash" | "PowerShell" => rule_value.rule_content.as_deref().is_none_or(|content| {
            content.is_empty()
                || is_dangerous_permission_for_user_type(&rule_value.tool_name, content, user_type)
        }),
        "Agent" => true,
        _ => false,
    }
}

/// 删除上下文中的危险 allow 规则。
///
/// 这只处理可写来源，镜像 TS `removeDangerousPermissions` 的来源过滤。
pub fn remove_dangerous_permissions(
    context: &ToolPermissionContext,
    dangerous_rules: &[PermissionRuleRecord],
) -> ToolPermissionContext {
    let mut updated = context.clone();
    let mut rules_by_destination: HashMap<PermissionUpdateDestination, Vec<PermissionRuleValue>> =
        HashMap::new();

    for rule in dangerous_rules {
        if rule.behavior != PermissionBehavior::Allow {
            continue;
        }
        if let Some(destination) = destination_from_source(rule.source) {
            rules_by_destination
                .entry(destination)
                .or_default()
                .push(rule.rule_value.clone());
        }
    }

    for (destination, rules) in rules_by_destination {
        updated = apply_permission_update(
            &updated,
            &PermissionUpdate::RemoveRules {
                rules,
                behavior: PermissionBehavior::Allow,
                destination,
            },
        );
    }

    updated
}

/// 为 auto 模式剥离会绕过分类器的危险 allow 规则。
///
/// 对齐 TS `stripDangerousPermissionsForAutoMode`：剥离结果保存到
/// `stripped_dangerous_rules`，离开 auto 时可恢复；没有危险规则时也设置空
/// stash，表示已经执行过 auto 入口清理。
pub fn strip_dangerous_permissions_for_auto_mode(
    context: &ToolPermissionContext,
) -> ToolPermissionContext {
    strip_dangerous_permissions_for_auto_mode_with_user_type(
        context,
        std::env::var("USER_TYPE").ok().as_deref(),
    )
}

/// 为 auto 模式剥离危险 allow 规则，可显式传入 TS `USER_TYPE`。
pub fn strip_dangerous_permissions_for_auto_mode_with_user_type(
    context: &ToolPermissionContext,
    user_type: Option<&str>,
) -> ToolPermissionContext {
    let dangerous_rules: Vec<PermissionRuleRecord> = get_allow_rules(context)
        .into_iter()
        .filter(|rule| is_dangerous_classifier_rule_for_user_type(&rule.rule_value, user_type))
        .collect();

    if dangerous_rules.is_empty() {
        let mut updated = context.clone();
        if updated.stripped_dangerous_rules.is_none() {
            updated.stripped_dangerous_rules = Some(HashMap::new());
        }
        return updated;
    }

    let mut stripped: ToolPermissionRulesBySource = HashMap::new();
    for rule in &dangerous_rules {
        if is_permission_update_destination(rule.source) {
            stripped
                .entry(rule.source)
                .or_default()
                .push(permission_rule_value_to_string(&rule.rule_value));
        }
    }

    let mut updated = remove_dangerous_permissions(context, &dangerous_rules);
    updated.stripped_dangerous_rules = Some(stripped);
    updated
}

/// 恢复 auto 模式入口处剥离的危险 allow 规则。
///
/// 对齐 TS `restoreDangerousPermissions`：没有 stash 时 no-op；恢复后清空 stash，
/// 防止重复恢复。
pub fn restore_dangerous_permissions(context: &ToolPermissionContext) -> ToolPermissionContext {
    let Some(stash) = &context.stripped_dangerous_rules else {
        return context.clone();
    };

    let mut updated = context.clone();
    for (source, rule_strings) in stash {
        let Some(destination) = destination_from_source(*source) else {
            continue;
        };
        if rule_strings.is_empty() {
            continue;
        }
        updated = apply_permission_update(
            &updated,
            &PermissionUpdate::AddRules {
                rules: rule_strings
                    .iter()
                    .map(|rule| permission_rule_value_from_string(rule))
                    .collect(),
                behavior: PermissionBehavior::Allow,
                destination,
            },
        );
    }
    updated.stripped_dangerous_rules = None;
    updated
}

/// 处理权限模式迁移中的权限上下文副作用。
///
/// 该纯函数覆盖 TS `transitionPermissionMode` 中 auto 相关的上下文行为：
/// 进入 auto 剥离危险规则，离开 auto 恢复危险规则；模式本身由调用方设置。
pub fn transition_permission_mode(
    from_mode: PermissionMode,
    to_mode: PermissionMode,
    context: &ToolPermissionContext,
) -> ToolPermissionContext {
    if from_mode == to_mode {
        return context.clone();
    }

    let from_uses_classifier = matches!(from_mode, PermissionMode::Auto);
    let to_uses_classifier = matches!(to_mode, PermissionMode::Auto);

    if to_uses_classifier && !from_uses_classifier {
        strip_dangerous_permissions_for_auto_mode(context)
    } else if from_uses_classifier && !to_uses_classifier {
        restore_dangerous_permissions(context)
    } else {
        context.clone()
    }
}

/// 从上下文提取 allow 规则。
pub fn get_allow_rules(context: &ToolPermissionContext) -> Vec<PermissionRuleRecord> {
    collect_rules(&context.always_allow_rules, PermissionBehavior::Allow)
}

/// 从上下文提取 deny 规则。
pub fn get_deny_rules(context: &ToolPermissionContext) -> Vec<PermissionRuleRecord> {
    collect_rules(&context.always_deny_rules, PermissionBehavior::Deny)
}

/// 从上下文提取 ask 规则。
pub fn get_ask_rules(context: &ToolPermissionContext) -> Vec<PermissionRuleRecord> {
    collect_rules(&context.always_ask_rules, PermissionBehavior::Ask)
}

/// 获取指定工具和行为的内容级规则。
pub fn get_rule_by_contents_for_tool_name(
    context: &ToolPermissionContext,
    tool_name: &str,
    behavior: PermissionBehavior,
) -> HashMap<String, PermissionRuleRecord> {
    let rules = match behavior {
        PermissionBehavior::Allow => get_allow_rules(context),
        PermissionBehavior::Deny => get_deny_rules(context),
        PermissionBehavior::Ask => get_ask_rules(context),
    };
    rules
        .into_iter()
        .filter_map(|rule| {
            if rule.behavior != behavior || rule.rule_value.tool_name != tool_name {
                return None;
            }
            let content = rule.rule_value.rule_content.clone()?;
            Some((content, rule))
        })
        .collect()
}

/// 创建读取目录规则建议。
///
/// 根目录过宽，返回 `None`。绝对路径会生成旧版 `//path/**` 形态，
/// 相对路径生成 `path/**`。
pub fn create_read_rule_suggestion(
    dir_path: &str,
    destination: PermissionUpdateDestination,
) -> Option<PermissionUpdate> {
    let path_for_pattern = to_posix_path(dir_path);
    if path_for_pattern == "/" {
        return None;
    }
    let rule_content = if is_posix_absolute(&path_for_pattern) {
        format!("/{path_for_pattern}/**")
    } else {
        format!("{path_for_pattern}/**")
    };
    Some(PermissionUpdate::AddRules {
        rules: vec![PermissionRuleValue::tool_content("Read", rule_content)],
        behavior: PermissionBehavior::Allow,
        destination,
    })
}

/// 将路径转换为 POSIX 形式。
pub fn to_posix_path(path: &str) -> String {
    path.replace('\\', "/")
}

fn rules_bucket_mut(
    context: &mut ToolPermissionContext,
    behavior: PermissionBehavior,
) -> &mut ToolPermissionRulesBySource {
    match behavior {
        PermissionBehavior::Allow => &mut context.always_allow_rules,
        PermissionBehavior::Deny => &mut context.always_deny_rules,
        PermissionBehavior::Ask => &mut context.always_ask_rules,
    }
}

fn clear_rules_for_source(context: &mut ToolPermissionContext, source: PermissionRuleSource) {
    context.always_allow_rules.insert(source, Vec::new());
    context.always_deny_rules.insert(source, Vec::new());
    context.always_ask_rules.insert(source, Vec::new());
}

fn collect_rules(
    rules_by_source: &ToolPermissionRulesBySource,
    behavior: PermissionBehavior,
) -> Vec<PermissionRuleRecord> {
    permission_rule_source_order()
        .into_iter()
        .flat_map(|source| {
            rules_by_source
                .get(&source)
                .into_iter()
                .flat_map(move |rules| {
                    rules.iter().map(move |rule_string| PermissionRuleRecord {
                        source,
                        behavior,
                        rule_value: permission_rule_value_from_string(rule_string),
                    })
                })
        })
        .collect()
}

fn permission_rule_source_order() -> [PermissionRuleSource; 8] {
    [
        PermissionRuleSource::UserSettings,
        PermissionRuleSource::ProjectSettings,
        PermissionRuleSource::LocalSettings,
        PermissionRuleSource::FlagSettings,
        PermissionRuleSource::PolicySettings,
        PermissionRuleSource::CliArg,
        PermissionRuleSource::Command,
        PermissionRuleSource::Session,
    ]
}

fn is_posix_absolute(path: &str) -> bool {
    path.starts_with('/')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(tool: &str, content: Option<&str>) -> PermissionRuleValue {
        match content {
            Some(content) => PermissionRuleValue::tool_content(tool, content),
            None => PermissionRuleValue::tool(tool),
        }
    }

    #[test]
    fn extracts_only_added_rules() {
        let updates = vec![
            PermissionUpdate::SetMode {
                mode: PermissionMode::Plan,
                destination: PermissionUpdateDestination::Session,
            },
            PermissionUpdate::AddRules {
                rules: vec![rule("Bash", Some("npm:*"))],
                behavior: PermissionBehavior::Allow,
                destination: PermissionUpdateDestination::Session,
            },
        ];
        assert_eq!(
            extract_rules(Some(&updates)),
            vec![rule("Bash", Some("npm:*"))]
        );
        assert!(has_rules(Some(&updates)));
    }

    #[test]
    fn applies_rule_updates_to_selected_behavior_bucket() {
        let context = ToolPermissionContext::default();
        let context = apply_permission_update(
            &context,
            &PermissionUpdate::AddRules {
                rules: vec![rule("Bash", Some("npm:*"))],
                behavior: PermissionBehavior::Allow,
                destination: PermissionUpdateDestination::Session,
            },
        );
        assert_eq!(
            context
                .always_allow_rules
                .get(&PermissionRuleSource::Session)
                .unwrap(),
            &vec!["Bash(npm:*)".to_string()]
        );

        let context = apply_permission_update(
            &context,
            &PermissionUpdate::RemoveRules {
                rules: vec![rule("Bash", Some("npm:*"))],
                behavior: PermissionBehavior::Allow,
                destination: PermissionUpdateDestination::Session,
            },
        );
        assert!(
            context
                .always_allow_rules
                .get(&PermissionRuleSource::Session)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn replaces_rules_and_updates_mode() {
        let context = apply_permission_updates(
            &ToolPermissionContext::default(),
            &[
                PermissionUpdate::AddRules {
                    rules: vec![rule("Read", None)],
                    behavior: PermissionBehavior::Ask,
                    destination: PermissionUpdateDestination::UserSettings,
                },
                PermissionUpdate::ReplaceRules {
                    rules: vec![rule("Bash", None)],
                    behavior: PermissionBehavior::Ask,
                    destination: PermissionUpdateDestination::UserSettings,
                },
                PermissionUpdate::SetMode {
                    mode: PermissionMode::AcceptEdits,
                    destination: PermissionUpdateDestination::Session,
                },
            ],
        );
        assert_eq!(context.mode, PermissionMode::AcceptEdits);
        assert_eq!(
            get_ask_rules(&context)[0].rule_value,
            PermissionRuleValue::tool("Bash")
        );
    }

    #[test]
    fn applies_directory_updates() {
        let context = apply_permission_update(
            &ToolPermissionContext::default(),
            &PermissionUpdate::AddDirectories {
                directories: vec!["/tmp/work".to_string()],
                destination: PermissionUpdateDestination::Session,
            },
        );
        assert!(
            context
                .additional_working_directories
                .contains_key("/tmp/work")
        );

        let context = apply_permission_update(
            &context,
            &PermissionUpdate::RemoveDirectories {
                directories: vec!["/tmp/work".to_string()],
                destination: PermissionUpdateDestination::Session,
            },
        );
        assert!(context.additional_working_directories.is_empty());
    }

    #[test]
    fn supports_only_editable_setting_destinations() {
        assert!(supports_persistence(
            PermissionUpdateDestination::LocalSettings
        ));
        assert!(supports_persistence(
            PermissionUpdateDestination::UserSettings
        ));
        assert!(supports_persistence(
            PermissionUpdateDestination::ProjectSettings
        ));
        assert!(!supports_persistence(PermissionUpdateDestination::Session));
        assert!(!supports_persistence(PermissionUpdateDestination::CliArg));
    }

    #[test]
    fn creates_read_rule_suggestions_like_ts() {
        let suggestion =
            create_read_rule_suggestion("/workspace/src", PermissionUpdateDestination::Session)
                .unwrap();
        assert_eq!(
            suggestion,
            PermissionUpdate::AddRules {
                rules: vec![PermissionRuleValue::tool_content(
                    "Read",
                    "//workspace/src/**"
                )],
                behavior: PermissionBehavior::Allow,
                destination: PermissionUpdateDestination::Session,
            }
        );
        assert!(create_read_rule_suggestion("/", PermissionUpdateDestination::Session).is_none());
    }

    #[test]
    fn creates_windows_drive_read_rule_suggestions_like_ts_posix_path() {
        let suggestion =
            create_read_rule_suggestion("C:\\workspace\\src", PermissionUpdateDestination::Session)
                .unwrap();
        assert_eq!(
            suggestion,
            PermissionUpdate::AddRules {
                rules: vec![PermissionRuleValue::tool_content(
                    "Read",
                    "C:/workspace/src/**"
                )],
                behavior: PermissionBehavior::Allow,
                destination: PermissionUpdateDestination::Session,
            }
        );
    }

    #[test]
    fn maps_content_rules_by_tool_name() {
        let mut context = ToolPermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::Session,
            vec!["Bash(npm:*)".to_string(), "Read".to_string()],
        );
        let rules = get_rule_by_contents_for_tool_name(&context, "Bash", PermissionBehavior::Allow);
        assert!(rules.contains_key("npm:*"));
        assert!(!rules.contains_key("Read"));
    }

    #[test]
    fn applies_permission_rules_to_context_additively_like_ts_initial_setup() {
        let mut context = ToolPermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::CliArg,
            vec!["Read(existing/**)".to_string()],
        );

        let updated = apply_permission_rules_to_context(
            &context,
            &[
                PermissionRuleRecord {
                    source: PermissionRuleSource::ProjectSettings,
                    behavior: PermissionBehavior::Allow,
                    rule_value: rule("Bash", Some("git status")),
                },
                PermissionRuleRecord {
                    source: PermissionRuleSource::PolicySettings,
                    behavior: PermissionBehavior::Deny,
                    rule_value: rule("Bash", Some("rm:*")),
                },
                PermissionRuleRecord {
                    source: PermissionRuleSource::CliArg,
                    behavior: PermissionBehavior::Allow,
                    rule_value: rule("Glob", None),
                },
            ],
        );

        assert_eq!(
            updated
                .always_allow_rules
                .get(&PermissionRuleSource::CliArg)
                .unwrap(),
            &vec!["Read(existing/**)".to_string(), "Glob".to_string()]
        );
        assert_eq!(
            updated
                .always_allow_rules
                .get(&PermissionRuleSource::ProjectSettings)
                .unwrap(),
            &vec!["Bash(git status)".to_string()]
        );
        assert_eq!(
            updated
                .always_deny_rules
                .get(&PermissionRuleSource::PolicySettings)
                .unwrap(),
            &vec!["Bash(rm:*)".to_string()]
        );
    }

    #[test]
    fn sync_permission_rules_from_disk_replaces_disk_sources_to_drop_stale_rules() {
        let mut context = ToolPermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Bash(old-user:*)".to_string()],
        );
        context.always_deny_rules.insert(
            PermissionRuleSource::ProjectSettings,
            vec!["Bash(old-project:*)".to_string()],
        );
        context.always_ask_rules.insert(
            PermissionRuleSource::LocalSettings,
            vec!["Edit(old-local/**)".to_string()],
        );
        context.always_allow_rules.insert(
            PermissionRuleSource::CliArg,
            vec!["Read(cli/**)".to_string()],
        );

        let updated = sync_permission_rules_from_disk(
            &context,
            &[PermissionRuleRecord {
                source: PermissionRuleSource::ProjectSettings,
                behavior: PermissionBehavior::Allow,
                rule_value: rule("Bash", Some("git status")),
            }],
            false,
        );

        assert!(
            updated
                .always_allow_rules
                .get(&PermissionRuleSource::UserSettings)
                .unwrap()
                .is_empty()
        );
        assert!(
            updated
                .always_deny_rules
                .get(&PermissionRuleSource::ProjectSettings)
                .unwrap()
                .is_empty()
        );
        assert!(
            updated
                .always_ask_rules
                .get(&PermissionRuleSource::LocalSettings)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            updated
                .always_allow_rules
                .get(&PermissionRuleSource::ProjectSettings)
                .unwrap(),
            &vec!["Bash(git status)".to_string()]
        );
        assert_eq!(
            updated
                .always_allow_rules
                .get(&PermissionRuleSource::CliArg)
                .unwrap(),
            &vec!["Read(cli/**)".to_string()]
        );
    }

    #[test]
    fn sync_permission_rules_managed_only_clears_non_policy_sources_like_ts() {
        let mut context = ToolPermissionContext::default();
        for source in [
            PermissionRuleSource::UserSettings,
            PermissionRuleSource::ProjectSettings,
            PermissionRuleSource::LocalSettings,
            PermissionRuleSource::CliArg,
            PermissionRuleSource::Session,
        ] {
            context
                .always_allow_rules
                .insert(source, vec!["Bash(old:*)".to_string()]);
        }
        context.always_allow_rules.insert(
            PermissionRuleSource::Command,
            vec!["Read(command/**)".to_string()],
        );
        context.always_allow_rules.insert(
            PermissionRuleSource::FlagSettings,
            vec!["Read(flag/**)".to_string()],
        );

        let updated = sync_permission_rules_from_disk(
            &context,
            &[PermissionRuleRecord {
                source: PermissionRuleSource::PolicySettings,
                behavior: PermissionBehavior::Deny,
                rule_value: rule("Bash", Some("rm:*")),
            }],
            true,
        );

        for source in [
            PermissionRuleSource::UserSettings,
            PermissionRuleSource::ProjectSettings,
            PermissionRuleSource::LocalSettings,
            PermissionRuleSource::CliArg,
            PermissionRuleSource::Session,
        ] {
            assert!(
                updated.always_allow_rules.get(&source).unwrap().is_empty(),
                "{source:?}"
            );
        }
        assert_eq!(
            updated
                .always_allow_rules
                .get(&PermissionRuleSource::Command)
                .unwrap(),
            &vec!["Read(command/**)".to_string()]
        );
        assert_eq!(
            updated
                .always_allow_rules
                .get(&PermissionRuleSource::FlagSettings)
                .unwrap(),
            &vec!["Read(flag/**)".to_string()]
        );
        assert_eq!(
            updated
                .always_deny_rules
                .get(&PermissionRuleSource::PolicySettings)
                .unwrap(),
            &vec!["Bash(rm:*)".to_string()]
        );
    }

    #[test]
    fn strips_and_restores_dangerous_allow_rules_for_auto_mode_like_ts() {
        let mut context = ToolPermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec![
                "Bash".to_string(),
                "Bash(git status)".to_string(),
                "Agent(reviewer)".to_string(),
            ],
        );
        context.always_allow_rules.insert(
            PermissionRuleSource::Session,
            vec!["PowerShell(iex:*)".to_string(), "Read".to_string()],
        );

        let stripped = strip_dangerous_permissions_for_auto_mode(&context);

        assert_eq!(
            stripped
                .always_allow_rules
                .get(&PermissionRuleSource::UserSettings)
                .unwrap(),
            &vec!["Bash(git status)".to_string()]
        );
        assert_eq!(
            stripped
                .always_allow_rules
                .get(&PermissionRuleSource::Session)
                .unwrap(),
            &vec!["Read".to_string()]
        );
        assert_eq!(
            stripped
                .stripped_dangerous_rules
                .as_ref()
                .unwrap()
                .get(&PermissionRuleSource::UserSettings)
                .unwrap(),
            &vec!["Bash".to_string(), "Agent(reviewer)".to_string()]
        );
        assert_eq!(
            stripped
                .stripped_dangerous_rules
                .as_ref()
                .unwrap()
                .get(&PermissionRuleSource::Session)
                .unwrap(),
            &vec!["PowerShell(iex:*)".to_string()]
        );

        let restored = restore_dangerous_permissions(&stripped);
        assert!(restored.stripped_dangerous_rules.is_none());
        assert_eq!(
            restored
                .always_allow_rules
                .get(&PermissionRuleSource::UserSettings)
                .unwrap(),
            &vec![
                "Bash(git status)".to_string(),
                "Bash".to_string(),
                "Agent(reviewer)".to_string()
            ]
        );
        assert_eq!(
            restored
                .always_allow_rules
                .get(&PermissionRuleSource::Session)
                .unwrap(),
            &vec!["Read".to_string(), "PowerShell(iex:*)".to_string()]
        );
    }

    #[test]
    fn strips_only_editable_sources_and_stashes_empty_when_no_dangerous_rules() {
        let mut context = ToolPermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::PolicySettings,
            vec!["Bash".to_string()],
        );
        context
            .always_allow_rules
            .insert(PermissionRuleSource::Command, vec!["Agent".to_string()]);
        context.always_allow_rules.insert(
            PermissionRuleSource::LocalSettings,
            vec!["Bash(git status)".to_string()],
        );

        let stripped = strip_dangerous_permissions_for_auto_mode(&context);
        assert_eq!(
            stripped
                .always_allow_rules
                .get(&PermissionRuleSource::PolicySettings)
                .unwrap(),
            &vec!["Bash".to_string()]
        );
        assert_eq!(
            stripped
                .always_allow_rules
                .get(&PermissionRuleSource::Command)
                .unwrap(),
            &vec!["Agent".to_string()]
        );
        assert_eq!(stripped.stripped_dangerous_rules.as_ref().unwrap().len(), 0);

        let safe_context = ToolPermissionContext {
            always_allow_rules: HashMap::from([(
                PermissionRuleSource::Session,
                vec!["Bash(git status)".to_string()],
            )]),
            ..ToolPermissionContext::default()
        };
        let safe_stripped = strip_dangerous_permissions_for_auto_mode(&safe_context);
        assert_eq!(
            safe_stripped
                .stripped_dangerous_rules
                .as_ref()
                .unwrap()
                .len(),
            0
        );
    }

    #[test]
    fn strips_ant_only_dangerous_classifier_rules_like_ts_user_type_branch() {
        let mut context = ToolPermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Tmux".to_string(), "Bash(gh api:*)".to_string()],
        );
        context.always_allow_rules.insert(
            PermissionRuleSource::Session,
            vec![
                "Bash(kubectl:*)".to_string(),
                "Bash(git status)".to_string(),
            ],
        );

        let regular = strip_dangerous_permissions_for_auto_mode_with_user_type(&context, None);
        assert_eq!(
            regular
                .always_allow_rules
                .get(&PermissionRuleSource::UserSettings)
                .unwrap(),
            &vec!["Tmux".to_string(), "Bash(gh api:*)".to_string()]
        );

        let stripped =
            strip_dangerous_permissions_for_auto_mode_with_user_type(&context, Some("ant"));
        assert_eq!(
            stripped
                .always_allow_rules
                .get(&PermissionRuleSource::UserSettings)
                .unwrap(),
            &Vec::<String>::new()
        );
        assert_eq!(
            stripped
                .always_allow_rules
                .get(&PermissionRuleSource::Session)
                .unwrap(),
            &vec!["Bash(git status)".to_string()]
        );
        assert_eq!(
            stripped
                .stripped_dangerous_rules
                .as_ref()
                .unwrap()
                .get(&PermissionRuleSource::UserSettings)
                .unwrap(),
            &vec!["Tmux".to_string(), "Bash(gh api:*)".to_string()]
        );
        assert_eq!(
            stripped
                .stripped_dangerous_rules
                .as_ref()
                .unwrap()
                .get(&PermissionRuleSource::Session)
                .unwrap(),
            &vec!["Bash(kubectl:*)".to_string()]
        );

        let restored = restore_dangerous_permissions(&stripped);
        assert_eq!(
            restored
                .always_allow_rules
                .get(&PermissionRuleSource::UserSettings)
                .unwrap(),
            &vec!["Tmux".to_string(), "Bash(gh api:*)".to_string()]
        );
    }

    #[test]
    fn transition_permission_mode_applies_auto_side_effects() {
        let mut context = ToolPermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::CliArg,
            vec!["Bash(python:*)".to_string()],
        );

        let entered =
            transition_permission_mode(PermissionMode::Default, PermissionMode::Auto, &context);
        assert!(
            entered
                .always_allow_rules
                .get(&PermissionRuleSource::CliArg)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            entered
                .stripped_dangerous_rules
                .as_ref()
                .unwrap()
                .get(&PermissionRuleSource::CliArg)
                .unwrap(),
            &vec!["Bash(python:*)".to_string()]
        );

        let exited =
            transition_permission_mode(PermissionMode::Auto, PermissionMode::Default, &entered);
        assert_eq!(
            exited
                .always_allow_rules
                .get(&PermissionRuleSource::CliArg)
                .unwrap(),
            &vec!["Bash(python:*)".to_string()]
        );
        assert!(exited.stripped_dangerous_rules.is_none());
    }
}
