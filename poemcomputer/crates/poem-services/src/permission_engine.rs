//! 权限引擎服务。
//!
//! 本模块对齐 TS `utils/permissions/`，提供完整的权限检查流程。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

// ─── Permission Mode ─────────────────────────────────────────────────────────

/// 权限模式（对齐 TS PermissionMode）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionMode {
    /// 默认模式：询问用户。
    Default,
    /// 接受编辑：自动允许编辑操作。
    AcceptEdits,
    /// 绕过权限：允许所有操作。
    BypassPermissions,
    /// 不询问：自动拒绝需要询问的操作。
    DontAsk,
    /// 计划模式：只允许只读操作。
    Plan,
    /// 自动模式：使用分类器自动决策。
    Auto,
    /// 冒泡模式：向上级冒泡决策。
    Bubble,
}

impl PermissionMode {
    /// 是否是外部可用模式。
    pub fn is_external(&self) -> bool {
        matches!(
            self,
            Self::Default
                | Self::AcceptEdits
                | Self::BypassPermissions
                | Self::DontAsk
                | Self::Plan
        )
    }

    /// 显示名称。
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::AcceptEdits => "acceptEdits",
            Self::BypassPermissions => "bypassPermissions",
            Self::DontAsk => "dontAsk",
            Self::Plan => "plan",
            Self::Auto => "auto",
            Self::Bubble => "bubble",
        }
    }
}

/// TS `PERMISSION_RULE_SOURCES` 的固定展开顺序。
///
/// TS `getAllowRules` / `getDenyRules` / `getAskRules` 先按
/// `SETTING_SOURCES`，再追加 `cliArg`、`command`、`session`。Rust 的
/// `HashMap` 不能承担业务优先级，否则相同规则跨来源命中时决策原因会漂移。
const PERMISSION_RULE_SOURCE_ORDER: [PermissionRuleSource; 8] = [
    PermissionRuleSource::UserSettings,
    PermissionRuleSource::ProjectSettings,
    PermissionRuleSource::LocalSettings,
    PermissionRuleSource::FlagSettings,
    PermissionRuleSource::PolicySettings,
    PermissionRuleSource::CliArg,
    PermissionRuleSource::Command,
    PermissionRuleSource::Session,
];

// ─── Permission Behavior ─────────────────────────────────────────────────────

/// 权限行为。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionBehavior {
    /// 允许。
    Allow,
    /// 拒绝。
    Deny,
    /// 询问用户。
    Ask,
}

// ─── Permission Rules ────────────────────────────────────────────────────────

/// 权限规则来源。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PermissionRuleSource {
    UserSettings,
    ProjectSettings,
    LocalSettings,
    FlagSettings,
    PolicySettings,
    CliArg,
    Command,
    Session,
}

/// 权限规则值。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionRuleValue {
    /// 工具名称。
    pub tool_name: String,
    /// 规则内容（可选，如命令模式）。
    pub rule_content: Option<String>,
}

impl PermissionRuleValue {
    /// 创建规则值。
    pub fn new(tool_name: impl Into<String>) -> Self {
        Self {
            tool_name: tool_name.into(),
            rule_content: None,
        }
    }

    /// 带内容创建。
    pub fn with_content(tool_name: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            tool_name: tool_name.into(),
            rule_content: Some(content.into()),
        }
    }

    /// 转为字符串表示。
    pub fn to_string_repr(&self) -> String {
        match &self.rule_content {
            Some(content) if !content.is_empty() => {
                format!("{}({})", self.tool_name, escape_rule_content(content))
            }
            None => self.tool_name.clone(),
            _ => self.tool_name.clone(),
        }
    }

    /// 从字符串解析。
    pub fn from_string(s: &str) -> Self {
        let Some(open_paren) = find_first_unescaped_char(s, '(') else {
            return Self::new(normalize_legacy_tool_name(s));
        };

        let Some(close_paren) = find_last_unescaped_char(s, ')') else {
            return Self::new(normalize_legacy_tool_name(s));
        };

        if close_paren <= open_paren || close_paren != s.len() - 1 {
            return Self::new(normalize_legacy_tool_name(s));
        }

        let tool_name = &s[..open_paren];
        if tool_name.is_empty() {
            return Self::new(normalize_legacy_tool_name(s));
        }

        let raw_content = &s[open_paren + 1..close_paren];
        if raw_content.is_empty() || raw_content == "*" {
            return Self::new(normalize_legacy_tool_name(tool_name));
        }

        Self::with_content(
            normalize_legacy_tool_name(tool_name),
            unescape_rule_content(raw_content),
        )
    }
}

fn normalize_legacy_tool_name(name: &str) -> &str {
    match name {
        "Task" => "Agent",
        "KillShell" => "TaskStop",
        "AgentOutputTool" | "BashOutputTool" => "TaskOutput",
        _ => name,
    }
}

fn escape_rule_content(content: &str) -> String {
    content
        .replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

fn unescape_rule_content(content: &str) -> String {
    let mut result = String::with_capacity(content.len());
    let mut chars = content.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some('(') | Some(')') | Some('\\') => {
                    if let Some(escaped) = chars.next() {
                        result.push(escaped);
                    }
                }
                _ => result.push(ch),
            }
        } else {
            result.push(ch);
        }
    }
    result
}

fn find_first_unescaped_char(s: &str, target: char) -> Option<usize> {
    s.char_indices()
        .find_map(|(idx, ch)| (ch == target && !is_escaped_at(s, idx)).then_some(idx))
}

fn find_last_unescaped_char(s: &str, target: char) -> Option<usize> {
    s.char_indices()
        .rev()
        .find_map(|(idx, ch)| (ch == target && !is_escaped_at(s, idx)).then_some(idx))
}

fn is_escaped_at(s: &str, idx: usize) -> bool {
    let preceding_backslashes = s[..idx].chars().rev().take_while(|ch| *ch == '\\').count();
    preceding_backslashes % 2 == 1
}

/// 权限规则。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionRule {
    /// 来源。
    pub source: PermissionRuleSource,
    /// 行为。
    pub behavior: PermissionBehavior,
    /// 规则值。
    pub value: PermissionRuleValue,
}

// ─── Permission Decision ─────────────────────────────────────────────────────

/// 风险等级。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RiskLevel {
    Low,
    Medium,
    High,
}

/// 决策原因。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DecisionReason {
    /// 由规则匹配。
    Rule { rule: PermissionRule },
    /// 由模式决定。
    Mode { mode: PermissionMode },
    /// 由钩子决定。
    Hook {
        hook_name: String,
        reason: Option<String>,
    },
    /// 由分类器决定。
    Classifier { classifier: String, reason: String },
    /// 安全检查。
    SafetyCheck {
        reason: String,
        classifier_approvable: bool,
    },
    /// 工作目录检查。
    WorkingDir { reason: String },
    /// 其他原因。
    Other { reason: String },
}

/// 权限决策。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PermissionDecision {
    /// 允许。
    Allow {
        /// 决策原因。
        reason: Option<DecisionReason>,
        /// 用户是否修改了输入。
        user_modified: bool,
    },
    /// 拒绝。
    Deny {
        /// 拒绝消息。
        message: String,
        /// 决策原因。
        reason: DecisionReason,
    },
    /// 询问用户。
    Ask {
        /// 询问消息。
        message: String,
        /// 决策原因。
        reason: Option<DecisionReason>,
        /// 建议的更新。
        suggestions: Vec<PermissionUpdate>,
    },
}

impl PermissionDecision {
    /// 是否允许。
    pub fn is_allow(&self) -> bool {
        matches!(self, Self::Allow { .. })
    }

    /// 是否拒绝。
    pub fn is_deny(&self) -> bool {
        matches!(self, Self::Deny { .. })
    }

    /// 是否询问。
    pub fn is_ask(&self) -> bool {
        matches!(self, Self::Ask { .. })
    }
}

// ─── Permission Updates ──────────────────────────────────────────────────────

/// 权限更新目标。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionUpdateDestination {
    UserSettings,
    ProjectSettings,
    LocalSettings,
    Session,
    CliArg,
}

/// 权限更新操作。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PermissionUpdate {
    /// 添加规则。
    AddRules {
        destination: PermissionUpdateDestination,
        rules: Vec<PermissionRuleValue>,
        behavior: PermissionBehavior,
    },
    /// 替换规则。
    ReplaceRules {
        destination: PermissionUpdateDestination,
        rules: Vec<PermissionRuleValue>,
        behavior: PermissionBehavior,
    },
    /// 移除规则。
    RemoveRules {
        destination: PermissionUpdateDestination,
        rules: Vec<PermissionRuleValue>,
        behavior: PermissionBehavior,
    },
    /// 设置模式。
    SetMode {
        destination: PermissionUpdateDestination,
        mode: PermissionMode,
    },
}

// ─── Permission Context ──────────────────────────────────────────────────────

/// 权限上下文。
#[derive(Debug, Clone)]
pub struct PermissionContext {
    /// 当前模式。
    pub mode: PermissionMode,
    /// 始终允许规则（按来源分组）。
    pub always_allow_rules: HashMap<PermissionRuleSource, Vec<String>>,
    /// 始终拒绝规则（按来源分组）。
    pub always_deny_rules: HashMap<PermissionRuleSource, Vec<String>>,
    /// 始终询问规则（按来源分组）。
    pub always_ask_rules: HashMap<PermissionRuleSource, Vec<String>>,
    /// 额外工作目录。
    pub additional_working_dirs: Vec<String>,
    /// 是否可用绕过权限模式。
    pub bypass_permissions_available: bool,
    /// 是否避免权限提示。
    pub avoid_permission_prompts: bool,
}

impl Default for PermissionContext {
    fn default() -> Self {
        Self {
            mode: PermissionMode::Default,
            always_allow_rules: HashMap::new(),
            always_deny_rules: HashMap::new(),
            always_ask_rules: HashMap::new(),
            additional_working_dirs: Vec::new(),
            bypass_permissions_available: false,
            avoid_permission_prompts: false,
        }
    }
}

// ─── Permission Engine ───────────────────────────────────────────────────────

/// 权限引擎。
#[derive(Debug)]
pub struct PermissionEngine {
    /// 权限上下文。
    context: PermissionContext,
    /// 决策历史。
    history: Vec<PermissionDecisionEntry>,
    /// 拒绝计数。
    denial_count: u32,
    /// 连续拒绝计数。
    consecutive_denials: u32,
}

/// 决策历史条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionDecisionEntry {
    /// 工具名称。
    pub tool_name: String,
    /// 决策。
    pub decision: PermissionDecision,
    /// 时间戳。
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

/// 拒绝限制。
pub const DENIAL_LIMIT_BEFORE_PROMPT: u32 = 3;

impl PermissionEngine {
    /// 创建权限引擎。
    pub fn new(context: PermissionContext) -> Self {
        Self {
            context,
            history: Vec::new(),
            denial_count: 0,
            consecutive_denials: 0,
        }
    }

    /// 获取上下文。
    pub fn context(&self) -> &PermissionContext {
        &self.context
    }

    /// 更新上下文。
    pub fn set_context(&mut self, context: PermissionContext) {
        self.context = context;
    }

    /// 设置模式。
    pub fn set_mode(&mut self, mode: PermissionMode) {
        self.context.mode = mode;
    }

    /// 应用旧 TS `PermissionUpdate[]` 形状的 JSON 权限更新。
    ///
    /// PermissionRequest hook 的 `updatedPermissions` 只描述权限配置变更；本函数只更新
    /// 内存中的权限上下文，不写 settings 文件，也不执行工具。调用方负责决定是否把
    /// 这些更新持久化到对应 destination。
    pub fn apply_permission_update_values(&mut self, updates: &[Value]) -> Result<usize, String> {
        let parsed = updates
            .iter()
            .map(permission_update_from_json)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self.apply_permission_updates(&parsed))
    }

    /// 应用已解析的权限更新到当前上下文。
    ///
    /// 返回实际处理的更新数量。规则更新按 destination 映射到对应 rule source；
    /// `SetMode` 更新当前内存模式。当前服务层没有 settings writer，因此不会落盘。
    pub fn apply_permission_updates(&mut self, updates: &[PermissionUpdate]) -> usize {
        for update in updates {
            match update {
                PermissionUpdate::AddRules {
                    destination,
                    rules,
                    behavior,
                } => {
                    let source = permission_destination_to_source(destination);
                    let target = self.rules_for_behavior_mut(behavior);
                    let bucket = target.entry(source).or_default();
                    for rule in rules {
                        let rendered = rule.to_string_repr();
                        if !bucket.contains(&rendered) {
                            bucket.push(rendered);
                        }
                    }
                }
                PermissionUpdate::ReplaceRules {
                    destination,
                    rules,
                    behavior,
                } => {
                    let source = permission_destination_to_source(destination);
                    let rendered = rules
                        .iter()
                        .map(PermissionRuleValue::to_string_repr)
                        .collect::<Vec<_>>();
                    self.rules_for_behavior_mut(behavior)
                        .insert(source, rendered);
                }
                PermissionUpdate::RemoveRules {
                    destination,
                    rules,
                    behavior,
                } => {
                    let source = permission_destination_to_source(destination);
                    let remove = rules
                        .iter()
                        .map(PermissionRuleValue::to_string_repr)
                        .collect::<Vec<_>>();
                    if let Some(bucket) = self.rules_for_behavior_mut(behavior).get_mut(&source) {
                        bucket.retain(|rule| !remove.contains(rule));
                    }
                }
                PermissionUpdate::SetMode { mode, .. } => {
                    self.context.mode = mode.clone();
                }
            }
        }

        updates.len()
    }

    /// 检查工具权限。
    pub fn check_permission(
        &mut self,
        tool_name: &str,
        input_description: &str,
    ) -> PermissionDecision {
        // 1. 检查拒绝规则（优先级最高）
        if let Some(decision) =
            self.rule_decision(tool_name, input_description, PermissionBehavior::Deny)
        {
            self.record_decision(tool_name, decision.clone());
            return decision;
        }

        // 3. 检查询问规则。TS 主流程中 ask 规则早于 always-allow。
        if let Some(decision) =
            self.rule_decision(tool_name, input_description, PermissionBehavior::Ask)
        {
            self.record_decision(tool_name, decision.clone());
            return decision;
        }

        // 4. 检查模式级绕过。TS 仅在 deny/ask/safety check 之后应用。
        //
        // TS 主流程还支持 “plan + isBypassPermissionsModeAvailable”：用户从
        // bypassPermissions 进入 plan mode 时，非规则/非安全检查仍按 bypass 处理。
        if self.context.mode == PermissionMode::BypassPermissions
            || (self.context.mode == PermissionMode::Plan
                && self.context.bypass_permissions_available)
        {
            let decision = PermissionDecision::Allow {
                reason: Some(DecisionReason::Mode {
                    mode: self.context.mode.clone(),
                }),
                user_modified: false,
            };
            self.record_decision(tool_name, decision.clone());
            return decision;
        }

        // 5. 检查允许规则
        if let Some(decision) =
            self.rule_decision(tool_name, input_description, PermissionBehavior::Allow)
        {
            self.record_decision(tool_name, decision.clone());
            return decision;
        }

        // 6. 检查计划模式（规则优先；无规则时只允许只读）
        if self.context.mode == PermissionMode::Plan {
            if self.is_read_only_tool(tool_name) {
                let decision = PermissionDecision::Allow {
                    reason: Some(DecisionReason::Mode {
                        mode: PermissionMode::Plan,
                    }),
                    user_modified: false,
                };
                self.record_decision(tool_name, decision.clone());
                return decision;
            } else {
                let decision = PermissionDecision::Deny {
                    message: "Plan mode only allows read-only operations".to_string(),
                    reason: DecisionReason::Mode {
                        mode: PermissionMode::Plan,
                    },
                };
                self.record_decision(tool_name, decision.clone());
                return decision;
            }
        }

        // 7. 检查 DontAsk 模式
        if self.context.mode == PermissionMode::DontAsk {
            let decision = PermissionDecision::Deny {
                message: "Permission denied (dontAsk mode)".to_string(),
                reason: DecisionReason::Mode {
                    mode: PermissionMode::DontAsk,
                },
            };
            self.record_decision(tool_name, decision.clone());
            return decision;
        }

        // 8. AcceptEdits 模式：允许编辑操作
        if self.context.mode == PermissionMode::AcceptEdits && self.is_edit_tool(tool_name) {
            let decision = PermissionDecision::Allow {
                reason: Some(DecisionReason::Mode {
                    mode: PermissionMode::AcceptEdits,
                }),
                user_modified: false,
            };
            self.record_decision(tool_name, decision.clone());
            return decision;
        }

        // 9. 默认：询问用户
        let should_prompt = self.consecutive_denials < DENIAL_LIMIT_BEFORE_PROMPT
            || !self.context.avoid_permission_prompts;

        if should_prompt {
            let decision = PermissionDecision::Ask {
                message: format!("Allow {} to {}?", tool_name, input_description),
                reason: None,
                suggestions: Vec::new(),
            };
            self.record_decision(tool_name, decision.clone());
            decision
        } else {
            // 连续拒绝太多次，自动拒绝
            let decision = PermissionDecision::Deny {
                message: "Too many permission prompts".to_string(),
                reason: DecisionReason::Other {
                    reason: "denial_limit_reached".to_string(),
                },
            };
            self.record_decision(tool_name, decision.clone());
            decision
        }
    }

    /// 只检查 TS `checkRuleBasedPermissions` 覆盖的绕过免疫规则子集。
    ///
    /// PreToolUse hook 返回 allow 时，TS 仍会重新检查 settings 中的 deny/ask
    /// 规则；未命中规则时才接受 hook allow。本函数不应用 allow 规则、模式级
    /// 绕过、dontAsk/plan/acceptEdits 或默认询问分支。
    pub fn check_rule_based_objection(
        &mut self,
        tool_name: &str,
        input_description: &str,
    ) -> Option<PermissionDecision> {
        if let Some(decision) =
            self.rule_decision(tool_name, input_description, PermissionBehavior::Deny)
        {
            self.record_decision(tool_name, decision.clone());
            return Some(decision);
        }

        if let Some(decision) =
            self.rule_decision(tool_name, input_description, PermissionBehavior::Ask)
        {
            self.record_decision(tool_name, decision.clone());
            return Some(decision);
        }

        None
    }

    /// 按 TS 固定来源顺序查找并构造规则决策。
    fn rule_decision(
        &self,
        tool_name: &str,
        input_description: &str,
        behavior: PermissionBehavior,
    ) -> Option<PermissionDecision> {
        let rules_by_source = match behavior {
            PermissionBehavior::Allow => &self.context.always_allow_rules,
            PermissionBehavior::Deny => &self.context.always_deny_rules,
            PermissionBehavior::Ask => &self.context.always_ask_rules,
        };

        for source in PERMISSION_RULE_SOURCE_ORDER {
            let Some(rules) = rules_by_source.get(&source) else {
                continue;
            };
            let Some(value) = self.matched_rule_for_behavior(
                tool_name,
                input_description,
                rules,
                behavior.clone(),
            ) else {
                continue;
            };
            let rule = PermissionRule {
                source,
                behavior: behavior.clone(),
                value,
            };
            return Some(match behavior {
                PermissionBehavior::Allow => PermissionDecision::Allow {
                    reason: Some(DecisionReason::Rule { rule }),
                    user_modified: false,
                },
                PermissionBehavior::Deny => PermissionDecision::Deny {
                    message: format!("Denied by {:?} rule", rule.source),
                    reason: DecisionReason::Rule { rule },
                },
                PermissionBehavior::Ask => PermissionDecision::Ask {
                    message: format!("Please confirm: {} - {}", tool_name, input_description),
                    reason: Some(DecisionReason::Rule { rule }),
                    suggestions: Vec::new(),
                },
            });
        }

        None
    }

    /// 记录决策。
    fn record_decision(&mut self, tool_name: &str, decision: PermissionDecision) {
        match &decision {
            PermissionDecision::Deny { .. } => {
                self.denial_count += 1;
                self.consecutive_denials += 1;
            }
            PermissionDecision::Allow { .. } => {
                self.consecutive_denials = 0;
            }
            _ => {}
        }
        self.history.push(PermissionDecisionEntry {
            tool_name: tool_name.to_string(),
            decision,
            timestamp: chrono::Utc::now(),
        });
    }

    fn matched_rule_for_behavior(
        &self,
        tool_name: &str,
        input: &str,
        rules: &[String],
        behavior: PermissionBehavior,
    ) -> Option<PermissionRuleValue> {
        let canonical_tool_name = normalize_legacy_tool_name(tool_name);
        for rule_str in rules {
            let rule = PermissionRuleValue::from_string(rule_str);
            if self.context.mode == PermissionMode::Auto
                && behavior == PermissionBehavior::Allow
                && is_dangerous_classifier_permission(&rule)
            {
                continue;
            }
            if rule.tool_name == canonical_tool_name
                || rule.tool_name == "*"
                || mcp_server_rule_matches(&rule.tool_name, canonical_tool_name)
            {
                if let Some(ref content) = rule.rule_content {
                    if rule_content_matches(canonical_tool_name, content, input) {
                        return Some(rule);
                    }
                } else {
                    return Some(rule);
                }
            }
        }
        None
    }

    fn rules_for_behavior_mut(
        &mut self,
        behavior: &PermissionBehavior,
    ) -> &mut HashMap<PermissionRuleSource, Vec<String>> {
        match behavior {
            PermissionBehavior::Allow => &mut self.context.always_allow_rules,
            PermissionBehavior::Deny => &mut self.context.always_deny_rules,
            PermissionBehavior::Ask => &mut self.context.always_ask_rules,
        }
    }

    /// 是否是只读工具。
    fn is_read_only_tool(&self, tool_name: &str) -> bool {
        poem_protocol::permission::is_read_only_tool_name(tool_name)
    }

    /// 是否是编辑工具。
    fn is_edit_tool(&self, tool_name: &str) -> bool {
        poem_protocol::permission::is_edit_tool_name(tool_name)
    }

    /// 获取决策历史。
    pub fn history(&self) -> &[PermissionDecisionEntry] {
        &self.history
    }

    /// 获取拒绝计数。
    pub fn denial_count(&self) -> u32 {
        self.denial_count
    }

    /// 重置连续拒绝计数。
    pub fn reset_consecutive_denials(&mut self) {
        self.consecutive_denials = 0;
    }
}

fn permission_update_from_json(value: &Value) -> Result<PermissionUpdate, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "PermissionUpdate must be an object".to_string())?;
    let update_type = object
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "PermissionUpdate.type is required".to_string())?;

    match update_type {
        "addRules" | "replaceRules" | "removeRules" => {
            let rules = permission_rule_values_from_json(
                object
                    .get("rules")
                    .ok_or_else(|| "PermissionUpdate.rules is required".to_string())?,
            )?;
            let behavior = object
                .get("behavior")
                .and_then(Value::as_str)
                .map(permission_behavior_from_str)
                .transpose()?
                .ok_or_else(|| "PermissionUpdate.behavior is required".to_string())?;
            let destination = object
                .get("destination")
                .and_then(Value::as_str)
                .map(permission_update_destination_from_str)
                .transpose()?
                .ok_or_else(|| "PermissionUpdate.destination is required".to_string())?;

            match update_type {
                "addRules" => Ok(PermissionUpdate::AddRules {
                    destination,
                    rules,
                    behavior,
                }),
                "replaceRules" => Ok(PermissionUpdate::ReplaceRules {
                    destination,
                    rules,
                    behavior,
                }),
                _ => Ok(PermissionUpdate::RemoveRules {
                    destination,
                    rules,
                    behavior,
                }),
            }
        }
        "setMode" => {
            let mode = object
                .get("mode")
                .and_then(Value::as_str)
                .map(permission_mode_from_str)
                .transpose()?
                .ok_or_else(|| "PermissionUpdate.mode is required".to_string())?;
            let destination = object
                .get("destination")
                .and_then(Value::as_str)
                .map(permission_update_destination_from_str)
                .transpose()?
                .ok_or_else(|| "PermissionUpdate.destination is required".to_string())?;
            Ok(PermissionUpdate::SetMode { destination, mode })
        }
        _ => Err(format!("unknown PermissionUpdate.type: {update_type}")),
    }
}

fn permission_rule_values_from_json(value: &Value) -> Result<Vec<PermissionRuleValue>, String> {
    let rules = value
        .as_array()
        .ok_or_else(|| "PermissionUpdate.rules must be an array".to_string())?;
    rules.iter().map(permission_rule_value_from_json).collect()
}

fn permission_rule_value_from_json(value: &Value) -> Result<PermissionRuleValue, String> {
    if let Some(rule) = value.as_str() {
        return Ok(PermissionRuleValue::from_string(rule));
    }

    let object = value
        .as_object()
        .ok_or_else(|| "PermissionUpdate rule must be a string or object".to_string())?;
    let tool_name = object
        .get("toolName")
        .or_else(|| object.get("tool_name"))
        .and_then(Value::as_str)
        .ok_or_else(|| "PermissionUpdate rule.toolName is required".to_string())?;
    let rule_content = object
        .get("ruleContent")
        .or_else(|| object.get("rule_content"))
        .and_then(Value::as_str);

    Ok(match rule_content {
        Some(content) => PermissionRuleValue::with_content(tool_name, content),
        None => PermissionRuleValue::new(tool_name),
    })
}

fn permission_behavior_from_str(value: &str) -> Result<PermissionBehavior, String> {
    match value {
        "allow" => Ok(PermissionBehavior::Allow),
        "deny" => Ok(PermissionBehavior::Deny),
        "ask" => Ok(PermissionBehavior::Ask),
        _ => Err(format!("unknown PermissionUpdate.behavior: {value}")),
    }
}

fn permission_update_destination_from_str(
    value: &str,
) -> Result<PermissionUpdateDestination, String> {
    match value {
        "userSettings" | "user" => Ok(PermissionUpdateDestination::UserSettings),
        "projectSettings" | "project" => Ok(PermissionUpdateDestination::ProjectSettings),
        "localSettings" | "local" => Ok(PermissionUpdateDestination::LocalSettings),
        "session" => Ok(PermissionUpdateDestination::Session),
        "cliArg" | "cli" => Ok(PermissionUpdateDestination::CliArg),
        _ => Err(format!("unknown PermissionUpdate.destination: {value}")),
    }
}

fn permission_destination_to_source(
    destination: &PermissionUpdateDestination,
) -> PermissionRuleSource {
    match destination {
        PermissionUpdateDestination::UserSettings => PermissionRuleSource::UserSettings,
        PermissionUpdateDestination::ProjectSettings => PermissionRuleSource::ProjectSettings,
        PermissionUpdateDestination::LocalSettings => PermissionRuleSource::LocalSettings,
        PermissionUpdateDestination::Session => PermissionRuleSource::Session,
        PermissionUpdateDestination::CliArg => PermissionRuleSource::CliArg,
    }
}

fn permission_mode_from_str(value: &str) -> Result<PermissionMode, String> {
    match poem_protocol::canonical_permission_mode(value) {
        Some("default" | "askPermission") => Ok(PermissionMode::Default),
        Some("acceptEdits") => Ok(PermissionMode::AcceptEdits),
        Some("bypassPermissions") => Ok(PermissionMode::BypassPermissions),
        Some("dontAsk") => Ok(PermissionMode::DontAsk),
        Some("plan") => Ok(PermissionMode::Plan),
        Some("auto") => Ok(PermissionMode::Auto),
        Some("bubble") => Ok(PermissionMode::Bubble),
        _ => Err(format!("unknown PermissionUpdate.mode: {value}")),
    }
}

fn is_dangerous_classifier_permission(rule: &PermissionRuleValue) -> bool {
    is_dangerous_bash_permission(rule)
        || is_dangerous_powershell_permission(rule)
        || is_dangerous_task_permission(rule)
}

fn is_dangerous_bash_permission(rule: &PermissionRuleValue) -> bool {
    if rule.tool_name != "Bash" {
        return false;
    }
    let Some(content) = normalized_rule_content(rule) else {
        return true;
    };

    if content == "*" {
        return true;
    }

    DANGEROUS_BASH_PATTERNS
        .iter()
        .any(|pattern| dangerous_shell_pattern_matches(&content, pattern))
}

fn is_dangerous_powershell_permission(rule: &PermissionRuleValue) -> bool {
    if rule.tool_name != "PowerShell" {
        return false;
    }
    let Some(content) = normalized_rule_content(rule) else {
        return true;
    };

    if content == "*" {
        return true;
    }

    DANGEROUS_POWERSHELL_PATTERNS.iter().any(|pattern| {
        dangerous_shell_pattern_matches(&content, pattern)
            || dangerous_shell_pattern_matches(&content, &powershell_exe_pattern_variant(pattern))
    })
}

fn is_dangerous_task_permission(rule: &PermissionRuleValue) -> bool {
    rule.tool_name == "Agent"
}

fn normalized_rule_content(rule: &PermissionRuleValue) -> Option<String> {
    let content = rule.rule_content.as_deref()?.trim().to_ascii_lowercase();
    (!content.is_empty()).then_some(content)
}

fn dangerous_shell_pattern_matches(content: &str, pattern: &str) -> bool {
    content == pattern
        || content == format!("{pattern}:*")
        || content == format!("{pattern}*")
        || content == format!("{pattern} *")
        || (content.starts_with(&format!("{pattern} -")) && content.ends_with('*'))
}

fn powershell_exe_pattern_variant(pattern: &str) -> String {
    if let Some((command, rest)) = pattern.split_once(' ') {
        format!("{command}.exe {rest}")
    } else {
        format!("{pattern}.exe")
    }
}

const DANGEROUS_BASH_PATTERNS: &[&str] = &[
    "python", "python3", "python2", "node", "deno", "tsx", "ruby", "perl", "php", "lua", "npx",
    "bunx", "npm run", "yarn run", "pnpm run", "bun run", "bash", "sh", "ssh", "zsh", "fish",
    "eval", "exec", "env", "xargs", "sudo",
];

const DANGEROUS_POWERSHELL_PATTERNS: &[&str] = &[
    "python",
    "python3",
    "python2",
    "node",
    "deno",
    "tsx",
    "ruby",
    "perl",
    "php",
    "lua",
    "npx",
    "bunx",
    "npm run",
    "yarn run",
    "pnpm run",
    "bun run",
    "bash",
    "sh",
    "ssh",
    "pwsh",
    "powershell",
    "cmd",
    "wsl",
    "iex",
    "invoke-expression",
    "icm",
    "invoke-command",
    "start-process",
    "saps",
    "start",
    "start-job",
    "sajb",
    "start-threadjob",
    "register-objectevent",
    "register-engineevent",
    "register-wmievent",
    "register-scheduledjob",
    "new-pssession",
    "nsn",
    "enter-pssession",
    "etsn",
    "add-type",
    "new-object",
];

fn rule_content_matches(tool_name: &str, rule_content: &str, input: &str) -> bool {
    match tool_name {
        "Bash" => shell_rule_matches(rule_content, input, false),
        "PowerShell" => shell_rule_matches(rule_content, input, true),
        "WebFetch" => web_fetch_rule_matches(rule_content, input),
        "Skill" => skill_rule_matches(rule_content, input),
        "Agent" => agent_rule_matches(rule_content, input),
        "Read" | "Write" | "Edit" | "MultiEdit" | "NotebookEdit" | "Grep" | "Glob"
        | "ListFiles" | "LSP" => file_path_rule_matches(rule_content, input),
        _ => input.contains(rule_content),
    }
}

fn file_path_rule_matches(rule_content: &str, input: &str) -> bool {
    let Some(path) = file_rule_input_path(input) else {
        return false;
    };
    let path = normalize_permission_path(&path);
    let pattern = normalize_permission_path(rule_content);
    if pattern.is_empty() {
        return false;
    }
    if let Some(prefix) = pattern.strip_suffix("/**") {
        let prefix = prefix.trim_end_matches('/');
        return path == prefix || path.starts_with(&format!("{prefix}/"));
    }
    wildcard_path_matches(&pattern, &path)
}

fn file_rule_input_path(input: &str) -> Option<String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(input) else {
        let trimmed = input.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    };
    for key in [
        "file_path",
        "path",
        "root",
        "notebook_path",
        "filePath",
        "cwd",
    ] {
        if let Some(path) = value.get(key).and_then(|value| value.as_str()) {
            let trimmed = path.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn normalize_permission_path(path: &str) -> String {
    let normalized = path.trim().replace('\\', "/");
    let normalized = normalized.trim_end_matches('/');
    normalized.to_ascii_lowercase()
}

fn wildcard_path_matches(pattern: &str, value: &str) -> bool {
    let pattern_chars = pattern.chars().collect::<Vec<_>>();
    let value_chars = value.chars().collect::<Vec<_>>();
    wildcard_chars_match(&pattern_chars, &value_chars)
}

fn wildcard_chars_match(pattern: &[char], value: &[char]) -> bool {
    let mut pattern_index = 0;
    let mut value_index = 0;
    let mut star_index = None;
    let mut star_value_index = 0;

    while value_index < value.len() {
        if pattern_index < pattern.len()
            && (pattern[pattern_index] == '?' || pattern[pattern_index] == value[value_index])
        {
            pattern_index += 1;
            value_index += 1;
        } else if pattern_index < pattern.len() && pattern[pattern_index] == '*' {
            star_index = Some(pattern_index);
            pattern_index += 1;
            star_value_index = value_index;
        } else if let Some(star) = star_index {
            if value.get(star_value_index) == Some(&'/') {
                return false;
            }
            pattern_index = star + 1;
            star_value_index += 1;
            value_index = star_value_index;
        } else {
            return false;
        }
    }

    while pattern_index < pattern.len() && pattern[pattern_index] == '*' {
        pattern_index += 1;
    }
    pattern_index == pattern.len()
}

fn agent_rule_matches(rule_content: &str, input: &str) -> bool {
    let Some(agent_type) = agent_input_type(input) else {
        return false;
    };
    rule_content
        .split(',')
        .map(str::trim)
        .filter(|candidate| !candidate.is_empty())
        .any(|candidate| candidate == agent_type)
}

fn agent_input_type(input: &str) -> Option<String> {
    let parsed = serde_json::from_str::<serde_json::Value>(input).ok();
    let raw_agent_type = parsed
        .as_ref()
        .map(|value| {
            value
                .get("subagent_type")
                .and_then(|value| value.as_str())
                .unwrap_or("general-purpose")
        })
        .unwrap_or(input);
    let agent_type = raw_agent_type.trim();
    (!agent_type.is_empty()).then(|| agent_type.to_string())
}

fn skill_rule_matches(rule_content: &str, input: &str) -> bool {
    let Some(command_name) = skill_input_command_name(input) else {
        return false;
    };
    let normalized_rule = rule_content
        .trim()
        .strip_prefix('/')
        .unwrap_or(rule_content.trim());
    if normalized_rule == command_name {
        return true;
    }
    if let Some(prefix) = normalized_rule.strip_suffix(":*") {
        return command_name.starts_with(prefix);
    }
    false
}

fn skill_input_command_name(input: &str) -> Option<String> {
    let skill = serde_json::from_str::<serde_json::Value>(input)
        .ok()
        .and_then(|value| value.get("skill")?.as_str().map(ToOwned::to_owned))
        .unwrap_or_else(|| input.to_string());
    let trimmed = skill.trim();
    let normalized = trimmed.strip_prefix('/').unwrap_or(trimmed);
    (!normalized.is_empty()).then(|| normalized.to_string())
}

fn web_fetch_rule_matches(rule_content: &str, input: &str) -> bool {
    let Some(rule_host) = rule_content.strip_prefix("domain:") else {
        return input.contains(rule_content);
    };
    let Some(input_host) = web_fetch_input_hostname(input) else {
        return false;
    };
    input_host.eq_ignore_ascii_case(rule_host)
}

fn web_fetch_input_hostname(input: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(input).ok()?;
    let url = value.get("url")?.as_str()?;
    hostname_from_http_url(url)
}

fn hostname_from_http_url(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = if host_port.starts_with('[') {
        host_port
            .split_once(']')
            .map(|(host, _)| host.trim_start_matches('['))
            .unwrap_or(host_port)
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    };
    (!host.is_empty()).then(|| host.to_string())
}

fn shell_rule_matches(rule_content: &str, command: &str, case_insensitive: bool) -> bool {
    if let Some(prefix) = permission_rule_extract_prefix(rule_content) {
        return string_eq(command, prefix, case_insensitive)
            || string_starts_with(command, &format!("{prefix} "), case_insensitive);
    }

    if has_unescaped_wildcards(rule_content) {
        return match_wildcard_pattern(rule_content, command, case_insensitive);
    }

    string_eq(rule_content, command, case_insensitive)
}

fn permission_rule_extract_prefix(permission_rule: &str) -> Option<&str> {
    permission_rule
        .strip_suffix(":*")
        .filter(|prefix| !prefix.is_empty())
}

fn has_unescaped_wildcards(pattern: &str) -> bool {
    if pattern.ends_with(":*") {
        return false;
    }
    pattern
        .char_indices()
        .any(|(idx, ch)| ch == '*' && !is_escaped_at(pattern, idx))
}

fn match_wildcard_pattern(pattern: &str, command: &str, case_insensitive: bool) -> bool {
    let trimmed_pattern = pattern.trim();
    let mut processed = String::with_capacity(trimmed_pattern.len());
    let mut chars = trimmed_pattern.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some('*') => {
                    chars.next();
                    processed.push('\u{0}');
                    continue;
                }
                Some('\\') => {
                    chars.next();
                    processed.push('\u{1}');
                    continue;
                }
                _ => {}
            }
        }
        processed.push(ch);
    }

    let unescaped_star_count = processed.chars().filter(|ch| *ch == '*').count();
    let mut regex_pattern = String::with_capacity(processed.len() * 2);
    for ch in processed.chars() {
        match ch {
            '*' => regex_pattern.push_str(".*"),
            '\u{0}' => regex_pattern.push_str(r"\*"),
            '\u{1}' => regex_pattern.push_str(r"\\"),
            _ => regex_pattern.push_str(&regex::escape(&ch.to_string())),
        }
    }

    if regex_pattern.ends_with(" .*") && unescaped_star_count == 1 {
        regex_pattern.truncate(regex_pattern.len() - 3);
        regex_pattern.push_str("( .*)?");
    }

    let flags = if case_insensitive { "(?si)" } else { "(?s)" };
    let full_pattern = format!("{flags}^{regex_pattern}$");
    regex::Regex::new(&full_pattern)
        .map(|regex| regex.is_match(command))
        .unwrap_or(false)
}

fn string_eq(left: &str, right: &str, case_insensitive: bool) -> bool {
    if case_insensitive {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

fn string_starts_with(value: &str, prefix: &str, case_insensitive: bool) -> bool {
    if case_insensitive {
        value
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    } else {
        value.starts_with(prefix)
    }
}

fn mcp_server_rule_matches(rule_name: &str, tool_name: &str) -> bool {
    let Some(rule_rest) = rule_name.strip_prefix("mcp__") else {
        return false;
    };
    let Some(tool_rest) = tool_name.strip_prefix("mcp__") else {
        return false;
    };

    let mut rule_parts = rule_rest.splitn(2, "__");
    let mut tool_parts = tool_rest.splitn(2, "__");
    let rule_server = rule_parts.next().unwrap_or_default();
    let tool_server = tool_parts.next().unwrap_or_default();
    if rule_server != tool_server {
        return false;
    }

    match rule_parts.next() {
        None | Some("*") => true,
        Some(rule_tool) => tool_parts.next() == Some(rule_tool),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_engine() -> PermissionEngine {
        PermissionEngine::new(PermissionContext::default())
    }

    #[test]
    fn shared_tool_classification_never_grants_shell_or_task_mutations() {
        let mut engine = default_engine();
        engine.set_mode(PermissionMode::AcceptEdits);
        assert!(engine.check_permission("Edit", "src/main.rs").is_allow());
        assert!(
            engine
                .check_permission("Bash", "echo changed > config.json")
                .is_ask()
        );
        engine.set_mode(PermissionMode::Plan);
        for tool in [
            "TaskStop",
            "TodoWrite",
            "ExitPlanModeV2",
            "SendMessage",
            "Skill",
            "mcp__test__write",
        ] {
            assert!(engine.check_permission(tool, "").is_deny(), "{tool}");
        }
        for tool in poem_protocol::permission::READ_ONLY_TOOL_NAMES {
            assert!(engine.check_permission(tool, "").is_allow(), "{tool}");
        }
        assert_eq!(
            permission_mode_from_str(" ASK ").unwrap(),
            PermissionMode::Default
        );
        assert_eq!(
            permission_mode_from_str("allow-all").unwrap(),
            PermissionMode::BypassPermissions
        );
        assert!(permission_mode_from_str("unknown").is_err());
    }

    #[test]
    fn bypass_mode_allows_all() {
        let mut engine = default_engine();
        engine.set_mode(PermissionMode::BypassPermissions);
        let decision = engine.check_permission("Bash", "rm -rf /");
        assert!(decision.is_allow());
    }

    #[test]
    fn bypass_mode_respects_deny_rules() {
        let mut context = PermissionContext {
            mode: PermissionMode::BypassPermissions,
            ..PermissionContext::default()
        };
        context.always_deny_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Bash(rm:*)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        let decision = engine.check_permission("Bash", "rm -rf /");
        assert!(decision.is_deny());
    }

    #[test]
    fn bypass_mode_respects_ask_rules() {
        let mut context = PermissionContext {
            mode: PermissionMode::BypassPermissions,
            ..PermissionContext::default()
        };
        context.always_ask_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Bash(npm publish:*)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        let decision = engine.check_permission("Bash", "npm publish --dry-run");
        assert!(decision.is_ask());
    }

    #[test]
    fn plan_mode_allows_read_only() {
        let mut engine = default_engine();
        engine.set_mode(PermissionMode::Plan);
        let decision = engine.check_permission("Read", "read file");
        assert!(decision.is_allow());
    }

    #[test]
    fn plan_mode_denies_writes() {
        let mut engine = default_engine();
        engine.set_mode(PermissionMode::Plan);
        let decision = engine.check_permission("Write", "write file");
        assert!(decision.is_deny());
    }

    #[test]
    fn plan_mode_respects_deny_rules_before_read_only_fast_path() {
        let mut context = PermissionContext {
            mode: PermissionMode::Plan,
            ..PermissionContext::default()
        };
        context
            .always_deny_rules
            .insert(PermissionRuleSource::UserSettings, vec!["Read".to_string()]);
        let mut engine = PermissionEngine::new(context);

        let decision = engine.check_permission("Read", "read file");
        assert!(decision.is_deny());
    }

    #[test]
    fn plan_mode_respects_ask_rules_before_read_only_fast_path() {
        let mut context = PermissionContext {
            mode: PermissionMode::Plan,
            ..PermissionContext::default()
        };
        context
            .always_ask_rules
            .insert(PermissionRuleSource::UserSettings, vec!["Read".to_string()]);
        let mut engine = PermissionEngine::new(context);

        let decision = engine.check_permission("Read", "read file");
        assert!(decision.is_ask());
    }

    #[test]
    fn plan_mode_allow_rule_can_explicitly_allow_write_tools_after_ask_rules() {
        let mut context = PermissionContext {
            mode: PermissionMode::Plan,
            ..PermissionContext::default()
        };
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Write(scratch.txt)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        let decision = engine.check_permission("Write", "scratch.txt");
        assert!(decision.is_allow());
    }

    #[test]
    fn plan_mode_with_bypass_available_allows_after_rules() {
        let context = PermissionContext {
            mode: PermissionMode::Plan,
            bypass_permissions_available: true,
            ..PermissionContext::default()
        };
        let mut engine = PermissionEngine::new(context);

        let decision = engine.check_permission("Write", "write file");

        assert!(decision.is_allow());
        let PermissionDecision::Allow {
            reason: Some(DecisionReason::Mode { mode }),
            ..
        } = decision
        else {
            panic!("expected allow decision with mode reason");
        };
        assert_eq!(mode, PermissionMode::Plan);
    }

    #[test]
    fn plan_mode_with_bypass_available_still_respects_deny_rules() {
        let mut context = PermissionContext {
            mode: PermissionMode::Plan,
            bypass_permissions_available: true,
            ..PermissionContext::default()
        };
        context.always_deny_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Write(secret.txt)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        let decision = engine.check_permission("Write", "secret.txt");

        assert!(decision.is_deny());
    }

    #[test]
    fn plan_mode_with_bypass_available_still_respects_ask_rules() {
        let mut context = PermissionContext {
            mode: PermissionMode::Plan,
            bypass_permissions_available: true,
            ..PermissionContext::default()
        };
        context.always_ask_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Bash(npm publish:*)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        let decision = engine.check_permission("Bash", "npm publish --dry-run");

        assert!(decision.is_ask());
    }

    #[test]
    fn ask_rule_overrides_allow_rule() {
        let mut context = PermissionContext::default();
        context
            .always_allow_rules
            .insert(PermissionRuleSource::UserSettings, vec!["Bash".to_string()]);
        context.always_ask_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Bash(npm publish:*)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        let decision = engine.check_permission("Bash", "npm publish --dry-run");
        assert!(decision.is_ask());
    }

    #[test]
    fn rule_matching_uses_ts_permission_source_order() {
        let mut context = PermissionContext::default();
        context.always_deny_rules.insert(
            PermissionRuleSource::Session,
            vec!["Bash(rm:*)".to_string()],
        );
        context.always_deny_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Bash(rm:*)".to_string()],
        );
        context.always_deny_rules.insert(
            PermissionRuleSource::PolicySettings,
            vec!["Bash(rm:*)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        let decision = engine.check_permission("Bash", "rm -rf dist");

        let PermissionDecision::Deny {
            reason: DecisionReason::Rule { rule },
            ..
        } = decision
        else {
            panic!("expected deny decision with rule reason");
        };
        assert_eq!(rule.source, PermissionRuleSource::UserSettings);
    }

    #[test]
    fn rule_based_objection_uses_ts_permission_source_order() {
        let mut context = PermissionContext::default();
        context.always_ask_rules.insert(
            PermissionRuleSource::Command,
            vec!["Bash(npm publish:*)".to_string()],
        );
        context.always_ask_rules.insert(
            PermissionRuleSource::ProjectSettings,
            vec!["Bash(npm publish:*)".to_string()],
        );
        context.always_ask_rules.insert(
            PermissionRuleSource::LocalSettings,
            vec!["Bash(npm publish:*)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        let decision = engine
            .check_rule_based_objection("Bash", "npm publish --dry-run")
            .expect("ask rule should override hook allow");

        let PermissionDecision::Ask {
            reason: Some(DecisionReason::Rule { rule }),
            ..
        } = decision
        else {
            panic!("expected ask decision with rule reason");
        };
        assert_eq!(rule.source, PermissionRuleSource::ProjectSettings);
    }

    #[test]
    fn deny_rule_overrides_allow() {
        let mut context = PermissionContext::default();
        context.always_deny_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Bash(rm:*)".to_string()],
        );
        context
            .always_allow_rules
            .insert(PermissionRuleSource::UserSettings, vec!["Bash".to_string()]);
        let mut engine = PermissionEngine::new(context);
        let decision = engine.check_permission("Bash", "rm -rf /");
        assert!(decision.is_deny());
    }

    #[test]
    fn rule_decision_reason_preserves_matched_rule_value() {
        let mut context = PermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::ProjectSettings,
            vec!["Bash(git status:*)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        let decision = engine.check_permission("Bash", "git status --short");
        let PermissionDecision::Allow {
            reason: Some(DecisionReason::Rule { rule }),
            ..
        } = decision
        else {
            panic!("expected allow decision with rule reason");
        };
        assert_eq!(rule.source, PermissionRuleSource::ProjectSettings);
        assert_eq!(rule.behavior, PermissionBehavior::Allow);
        assert_eq!(rule.value.tool_name, "Bash");
        assert_eq!(rule.value.rule_content.as_deref(), Some("git status:*"));
    }

    #[test]
    fn rule_decision_reason_preserves_legacy_normalized_rule_value() {
        let mut context = PermissionContext::default();
        context.always_ask_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Task(worker)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        let decision = engine.check_permission("Agent", "worker");
        let PermissionDecision::Ask {
            reason: Some(DecisionReason::Rule { rule }),
            ..
        } = decision
        else {
            panic!("expected ask decision with rule reason");
        };
        assert_eq!(rule.behavior, PermissionBehavior::Ask);
        assert_eq!(rule.value.tool_name, "Agent");
        assert_eq!(rule.value.rule_content.as_deref(), Some("worker"));
    }

    #[test]
    fn bash_content_rules_match_exact_commands_not_substrings() {
        let mut context = PermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Bash(rm)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        assert!(engine.check_permission("Bash", "rm").is_allow());
        assert!(!engine.check_permission("Bash", "echo rm").is_allow());
    }

    #[test]
    fn bash_content_rules_match_prefix_and_wildcard_patterns() {
        let mut context = PermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec![
                "Bash(git status:*)".to_string(),
                "Bash(npm run *)".to_string(),
            ],
        );
        let mut engine = PermissionEngine::new(context);

        assert!(engine.check_permission("Bash", "git status").is_allow());
        assert!(
            engine
                .check_permission("Bash", "git status --short")
                .is_allow()
        );
        assert!(engine.check_permission("Bash", "npm run").is_allow());
        assert!(engine.check_permission("Bash", "npm run test").is_allow());
        assert!(
            engine
                .check_permission("Bash", "npm run lint\nnext")
                .is_allow()
        );
        assert!(!engine.check_permission("Bash", "echo anything").is_allow());
    }

    #[test]
    fn powershell_shell_rules_are_case_insensitive() {
        let mut context = PermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec![
                "PowerShell(Get-ChildItem:*)".to_string(),
                "PowerShell(Write-Output *)".to_string(),
            ],
        );
        let mut engine = PermissionEngine::new(context);

        assert!(
            engine
                .check_permission("PowerShell", "get-childitem C:\\")
                .is_allow()
        );
        assert!(
            engine
                .check_permission("PowerShell", "write-output hello")
                .is_allow()
        );
        assert!(
            !engine
                .check_permission("PowerShell", "echo Write-Output hello")
                .is_allow()
        );
    }

    #[test]
    fn web_fetch_domain_rules_match_url_hostname() {
        let mut context = PermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["WebFetch(domain:example.com)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        assert!(
            engine
                .check_permission(
                    "WebFetch",
                    r#"{"url":"https://example.com/docs","prompt":"summarize"}"#
                )
                .is_allow()
        );
        assert!(
            engine
                .check_permission(
                    "WebFetch",
                    r#"{"url":"https://other.example/docs","prompt":"summarize"}"#
                )
                .is_ask()
        );
    }

    #[test]
    fn web_fetch_domain_rules_are_exact_and_case_insensitive() {
        let mut context = PermissionContext::default();
        context.always_deny_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["WebFetch(domain:Example.COM)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        assert!(
            engine
                .check_permission(
                    "WebFetch",
                    r#"{"url":"https://example.com/private","prompt":"summarize"}"#
                )
                .is_deny()
        );
        assert!(
            !engine
                .check_permission(
                    "WebFetch",
                    r#"{"url":"https://notexample.com/private","prompt":"summarize"}"#
                )
                .is_deny()
        );
    }

    #[test]
    fn skill_rules_match_normalized_exact_and_prefix_content() {
        let mut context = PermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Skill(/review)".to_string(), "Skill(commit:*)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        assert!(
            engine
                .check_permission("Skill", r#"{"skill":"/review","args":"HEAD"}"#)
                .is_allow()
        );
        assert!(
            engine
                .check_permission("Skill", r#"{"skill":"commit-pr","args":"123"}"#)
                .is_allow()
        );
        assert!(
            !engine
                .check_permission("Skill", r#"{"skill":"preview","args":"review"}"#)
                .is_allow()
        );
    }

    #[test]
    fn file_path_rules_match_structured_paths_not_json_substrings() {
        let mut context = PermissionContext::default();
        context.always_deny_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Read(C:/repo/secret.txt)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        assert!(
            engine
                .check_permission("Read", r#"{"file_path":"C:\\repo\\secret.txt"}"#)
                .is_deny()
        );
        assert!(
            !engine
                .check_permission(
                    "Read",
                    r#"{"file_path":"C:\\repo\\public.txt","note":"C:/repo/secret.txt"}"#
                )
                .is_deny()
        );
    }

    #[test]
    fn file_path_rules_support_recursive_and_wildcard_patterns() {
        let mut context = PermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec![
                "Glob(C:/repo/src/**)".to_string(),
                "Grep(C:/repo/*.md)".to_string(),
            ],
        );
        let mut engine = PermissionEngine::new(context);

        assert!(
            engine
                .check_permission(
                    "Glob",
                    r#"{"root":"C:\\repo\\src\\nested","pattern":"*.rs"}"#
                )
                .is_allow()
        );
        assert!(
            engine
                .check_permission("Grep", r#"{"root":"C:\\repo\\README.md","query":"Poem"}"#)
                .is_allow()
        );
        assert!(
            !engine
                .check_permission(
                    "Grep",
                    r#"{"root":"C:\\repo\\src\\README.md","query":"Poem"}"#
                )
                .is_allow()
        );
    }

    #[test]
    fn allow_rule_works() {
        let mut context = PermissionContext::default();
        context
            .always_allow_rules
            .insert(PermissionRuleSource::UserSettings, vec!["Read".to_string()]);
        let mut engine = PermissionEngine::new(context);
        let decision = engine.check_permission("Read", "read file");
        assert!(decision.is_allow());
    }

    #[test]
    fn auto_mode_skips_dangerous_bash_allow_rules() {
        let mut context = PermissionContext {
            mode: PermissionMode::Auto,
            ..PermissionContext::default()
        };
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec![
                "Bash(*)".to_string(),
                "Bash(python:*)".to_string(),
                "Bash(node *)".to_string(),
                "Bash(npm run -*)".to_string(),
            ],
        );
        let mut engine = PermissionEngine::new(context);

        assert!(engine.check_permission("Bash", "echo ok").is_ask());
        assert!(engine.check_permission("Bash", "python -c pass").is_ask());
        assert!(engine.check_permission("Bash", "node app.js").is_ask());
        assert!(
            engine
                .check_permission("Bash", "npm run -- --danger")
                .is_ask()
        );
    }

    #[test]
    fn auto_mode_keeps_specific_non_dangerous_bash_allow_rules() {
        let mut context = PermissionContext {
            mode: PermissionMode::Auto,
            ..PermissionContext::default()
        };
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Bash(git status:*)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        assert!(
            engine
                .check_permission("Bash", "git status --short")
                .is_allow()
        );
    }

    #[test]
    fn auto_mode_skips_dangerous_powershell_allow_rules() {
        let mut context = PermissionContext {
            mode: PermissionMode::Auto,
            ..PermissionContext::default()
        };
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec![
                "PowerShell(*)".to_string(),
                "PowerShell(iex:*)".to_string(),
                "PowerShell(Start-Process *)".to_string(),
                "PowerShell(python.exe:*)".to_string(),
                "PowerShell(npm.exe run:*)".to_string(),
            ],
        );
        let mut engine = PermissionEngine::new(context);

        assert!(
            engine
                .check_permission("PowerShell", "Write-Output ok")
                .is_ask()
        );
        assert!(
            engine
                .check_permission("PowerShell", "iex Invoke-WebRequest")
                .is_ask()
        );
        assert!(
            engine
                .check_permission("PowerShell", "start-process calc")
                .is_ask()
        );
        assert!(
            engine
                .check_permission("PowerShell", "python.exe script.py")
                .is_ask()
        );
        assert!(
            engine
                .check_permission("PowerShell", "npm.exe run build")
                .is_ask()
        );
    }

    #[test]
    fn auto_mode_skips_agent_allow_rules() {
        let mut context = PermissionContext {
            mode: PermissionMode::Auto,
            ..PermissionContext::default()
        };
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Task(worker)".to_string(), "Agent".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        assert!(engine.check_permission("Agent", "spawn worker").is_ask());
    }

    #[test]
    fn agent_rules_match_subagent_type_exactly_not_prompt_substrings() {
        let mut context = PermissionContext::default();
        context.always_deny_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Agent(worker)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        assert!(
            engine
                .check_permission(
                    "Agent",
                    r#"{"description":"spawn","prompt":"do review","subagent_type":"worker"}"#
                )
                .is_deny()
        );
        assert!(
            !engine
                .check_permission(
                    "Agent",
                    r#"{"description":"spawn","prompt":"ask worker to help","subagent_type":"reviewer"}"#
                )
                .is_deny()
        );
        assert!(
            !engine
                .check_permission("Agent", "ask worker to help")
                .is_deny()
        );
        assert!(
            !engine
                .check_permission(
                    "Agent",
                    r#"{"description":"spawn","prompt":"do work","subagent_type":"worker-extra"}"#
                )
                .is_deny()
        );
    }

    #[test]
    fn agent_rules_support_comma_lists_and_legacy_task_name() {
        let mut context = PermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Task(worker,reviewer)".to_string()],
        );
        let mut engine = PermissionEngine::new(context);

        assert!(
            engine
                .check_permission(
                    "Agent",
                    r#"{"description":"spawn","prompt":"do review","subagent_type":"reviewer"}"#
                )
                .is_allow()
        );
        assert!(
            engine
                .check_permission("Agent", r#"{"description":"spawn","prompt":"default"}"#)
                .is_ask()
        );
    }

    #[test]
    fn dont_ask_mode_denies() {
        let mut engine = default_engine();
        engine.set_mode(PermissionMode::DontAsk);
        let decision = engine.check_permission("Write", "write file");
        assert!(decision.is_deny());
    }

    #[test]
    fn accept_edits_allows_edit_tools() {
        let mut engine = default_engine();
        engine.set_mode(PermissionMode::AcceptEdits);
        let decision = engine.check_permission("Edit", "edit file");
        assert!(decision.is_allow());
    }

    #[test]
    fn default_mode_asks() {
        let mut engine = default_engine();
        let decision = engine.check_permission("Bash", "run command");
        assert!(decision.is_ask());
    }

    #[test]
    fn wildcard_rule_matches() {
        let mut context = PermissionContext::default();
        context
            .always_allow_rules
            .insert(PermissionRuleSource::UserSettings, vec!["*".to_string()]);
        let mut engine = PermissionEngine::new(context);
        let decision = engine.check_permission("AnyTool", "anything");
        assert!(decision.is_allow());
    }

    #[test]
    fn decision_history() {
        let mut engine = default_engine();
        engine.set_mode(PermissionMode::BypassPermissions);
        engine.check_permission("Read", "read");
        engine.check_permission("Write", "write");
        assert_eq!(engine.history().len(), 2);
    }

    #[test]
    fn denial_counting() {
        let mut engine = default_engine();
        engine.set_mode(PermissionMode::DontAsk);
        engine.check_permission("Write", "write1");
        engine.check_permission("Write", "write2");
        assert_eq!(engine.denial_count(), 2);
    }

    #[test]
    fn permission_mode_display() {
        assert_eq!(PermissionMode::Default.display_name(), "default");
        assert_eq!(PermissionMode::Auto.display_name(), "auto");
    }

    #[test]
    fn rule_value_from_string() {
        let rule = PermissionRuleValue::from_string("Bash(git push)");
        assert_eq!(rule.tool_name, "Bash");
        assert_eq!(rule.rule_content.as_deref(), Some("git push"));

        let rule = PermissionRuleValue::from_string("Read");
        assert_eq!(rule.tool_name, "Read");
        assert!(rule.rule_content.is_none());
    }

    #[test]
    fn rule_value_parses_ts_escaped_content() {
        let rule = PermissionRuleValue::from_string(r#"Bash(python -c "print\(1\)")"#);
        assert_eq!(rule.tool_name, "Bash");
        assert_eq!(
            rule.rule_content.as_deref(),
            Some(r#"python -c "print(1)""#)
        );

        let rule = PermissionRuleValue::from_string(r#"Bash(echo "test\\nvalue")"#);
        assert_eq!(rule.rule_content.as_deref(), Some(r#"echo "test\nvalue""#));
    }

    #[test]
    fn rule_value_formats_ts_escaped_content() {
        let rule = PermissionRuleValue::with_content("Bash", r#"python -c "print(1)""#);
        assert_eq!(rule.to_string_repr(), r#"Bash(python -c "print\(1\)")"#);
    }

    #[test]
    fn rule_value_treats_empty_or_star_content_as_tool_rule() {
        let empty = PermissionRuleValue::from_string("Bash()");
        assert_eq!(empty.tool_name, "Bash");
        assert!(empty.rule_content.is_none());

        let wildcard = PermissionRuleValue::from_string("Bash(*)");
        assert_eq!(wildcard.tool_name, "Bash");
        assert!(wildcard.rule_content.is_none());
    }

    #[test]
    fn rule_value_malformed_specs_are_tool_names() {
        let no_close = PermissionRuleValue::from_string("Bash(git status");
        assert_eq!(no_close.tool_name, "Bash(git status");
        assert!(no_close.rule_content.is_none());

        let suffix = PermissionRuleValue::from_string("Bash(git) trailing");
        assert_eq!(suffix.tool_name, "Bash(git) trailing");
        assert!(suffix.rule_content.is_none());

        let legacy_colon = PermissionRuleValue::from_string("Bash:git status");
        assert_eq!(legacy_colon.tool_name, "Bash:git status");
        assert!(legacy_colon.rule_content.is_none());
    }

    #[test]
    fn rule_value_normalizes_legacy_tool_names() {
        let task = PermissionRuleValue::from_string("Task(worker)");
        assert_eq!(task.tool_name, "Agent");
        assert_eq!(task.rule_content.as_deref(), Some("worker"));

        assert_eq!(
            PermissionRuleValue::from_string("KillShell").tool_name,
            "TaskStop"
        );
        assert_eq!(
            PermissionRuleValue::from_string("AgentOutputTool").tool_name,
            "TaskOutput"
        );
        assert_eq!(
            PermissionRuleValue::from_string("BashOutputTool").tool_name,
            "TaskOutput"
        );
    }

    #[test]
    fn rules_match_legacy_tool_names_and_mcp_server_rules() {
        let mut context = PermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec![
                "Task".to_string(),
                "KillShell".to_string(),
                "mcp__server1".to_string(),
                "mcp__server2__*".to_string(),
            ],
        );
        let mut engine = PermissionEngine::new(context);

        assert!(engine.check_permission("Agent", "spawn").is_allow());
        assert!(engine.check_permission("TaskStop", "stop").is_allow());
        assert!(
            engine
                .check_permission("mcp__server1__toolA", "call")
                .is_allow()
        );
        assert!(
            engine
                .check_permission("mcp__server2__toolB", "call")
                .is_allow()
        );
    }
}
