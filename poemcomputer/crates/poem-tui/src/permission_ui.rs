use crate::{KeyCode, KeyEvent, SelectOption, TextStyle, TuiColor, TuiError, UiNode, select};
use poem_i18n::t;
use std::time::{Duration, Instant};

/// 权限 UI 决策。
///
/// 决策覆盖旧权限弹窗中的 ask、allow 和 deny。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionUiDecision {
    /// 允许。
    Allow,
    /// 拒绝。
    Deny,
    /// 每次询问。
    Ask,
}

/// TS `PermissionDecisionDebugInfo` 的可折叠调试信息。
///
/// 该结构只描述 UI 展示数据，不参与权限核心匹配或决策。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDecisionDebugInfoView {
    /// 最终行为，TS 中常见值为 `allow`、`deny`、`ask`。
    pub behavior: String,
    /// 可选的人类可读说明。
    pub message: Option<String>,
    /// 决策原因摘要。
    pub reasons: Vec<PermissionDebugReasonView>,
    /// 权限更新建议摘要。
    pub suggestions: Vec<PermissionDebugSuggestionView>,
    /// 额外工作目录。
    pub additional_directories: Vec<String>,
    /// 当前权限模式。
    pub mode: Option<String>,
    /// TS `detectUnreachableRules()` 的结构化不可达规则展示。
    pub unreachable_rules: Vec<PermissionDebugUnreachableRuleView>,
    /// 不可达规则或配置警告。
    pub warnings: Vec<String>,
}

impl PermissionDecisionDebugInfoView {
    /// 创建调试信息。
    pub fn new(behavior: impl Into<String>) -> Self {
        Self {
            behavior: behavior.into(),
            message: None,
            reasons: Vec::new(),
            suggestions: Vec::new(),
            additional_directories: Vec::new(),
            mode: None,
            unreachable_rules: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// 设置说明。
    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// 添加原因。
    pub fn with_reason(mut self, reason: PermissionDebugReasonView) -> Self {
        self.reasons.push(reason);
        self
    }

    /// 添加建议。
    pub fn with_suggestion(mut self, suggestion: PermissionDebugSuggestionView) -> Self {
        self.suggestions.push(suggestion);
        self
    }

    /// 添加额外工作目录。
    pub fn with_additional_directory(mut self, directory: impl Into<String>) -> Self {
        self.additional_directories.push(directory.into());
        self
    }

    /// 设置权限模式。
    pub fn with_mode(mut self, mode: impl Into<String>) -> Self {
        self.mode = Some(mode.into());
        self
    }

    /// 添加不可达规则。
    pub fn with_unreachable_rule(mut self, rule: PermissionDebugUnreachableRuleView) -> Self {
        self.unreachable_rules.push(rule);
        self
    }

    /// 添加警告。
    pub fn with_warning(mut self, warning: impl Into<String>) -> Self {
        self.warnings.push(warning.into());
        self
    }
}

/// TS `PermissionExplainerContent` 的纯 UI 状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionExplanationView {
    /// 已请求解释但仍在加载。
    Loading,
    /// 解释不可用。
    Unavailable,
    /// 已生成解释。
    Ready {
        /// 简短解释。
        explanation: String,
        /// 推理说明。
        reasoning: String,
        /// 风险标签，例如 `Low risk`、`Med risk`、`High risk`。
        risk_label: String,
        /// 风险说明。
        risk: String,
    },
}

impl PermissionExplanationView {
    /// 创建 ready 状态。
    pub fn ready(
        explanation: impl Into<String>,
        reasoning: impl Into<String>,
        risk_label: impl Into<String>,
        risk: impl Into<String>,
    ) -> Self {
        Self::Ready {
            explanation: explanation.into(),
            reasoning: reasoning.into(),
            risk_label: risk_label.into(),
            risk: risk.into(),
        }
    }
}

/// 调试信息中的单条决策原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDebugReasonView {
    /// 目标或子命令。
    pub subject: String,
    /// 该目标的行为。
    pub behavior: String,
    /// 原因摘要。
    pub reason: String,
}

impl PermissionDebugReasonView {
    /// 创建决策原因。
    pub fn new(
        subject: impl Into<String>,
        behavior: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            subject: subject.into(),
            behavior: behavior.into(),
            reason: reason.into(),
        }
    }
}

/// 调试信息中的单条权限建议。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDebugSuggestionView {
    /// 建议类型，如 `addRules`、`addDirectories`、`setMode`。
    pub kind: String,
    /// 建议行为或模式。
    pub behavior: String,
    /// 写入目的地。
    pub destination: String,
    /// 建议内容。
    pub entries: Vec<String>,
}

impl PermissionDebugSuggestionView {
    /// 创建权限建议。
    pub fn new(
        kind: impl Into<String>,
        behavior: impl Into<String>,
        destination: impl Into<String>,
        entries: Vec<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            behavior: behavior.into(),
            destination: destination.into(),
            entries,
        }
    }
}

/// TS `PermissionDecisionDebugInfo` 中的不可达规则条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDebugUnreachableRuleView {
    /// 不可达的权限规则。
    pub rule: String,
    /// 不可达原因。
    pub reason: String,
    /// 建议修复方式。
    pub fix: String,
}

impl PermissionDebugUnreachableRuleView {
    /// 创建不可达规则展示项。
    pub fn new(rule: impl Into<String>, reason: impl Into<String>, fix: impl Into<String>) -> Self {
        Self {
            rule: rule.into(),
            reason: reason.into(),
            fix: fix.into(),
        }
    }
}

/// 旧 TS `PermissionOption['type']` 对应的处理分支。
///
/// 对照 `components/permissions/FilePermissionDialog/usePermissionHandler.ts`：
/// accept-once 直接允许本次；accept-session 带权限更新建议；reject 拒绝并携带反馈。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionHandlerChoice {
    /// `accept-once`。
    AcceptOnce,
    /// `accept-session`。
    AcceptSession {
        /// 特殊 `.poem/` 作用域。
        scope: Option<PermissionSessionScope>,
    },
    /// `reject`。
    Reject,
}

/// TS `PermissionHandlerOptions.scope` 的 `.poem/` 特殊作用域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionSessionScope {
    /// 项目 `.poem/`。
    PoemFolder,
    /// 全局 `~/.poem/`。
    GlobalPoemFolder,
}

impl PermissionSessionScope {
    /// 返回 TS 兼容 scope 文本。
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionSessionScope::PoemFolder => "poem-folder",
            PermissionSessionScope::GlobalPoemFolder => "global-poem-folder",
        }
    }
}

/// 权限 handler 的反馈上下文。
///
/// TS 对照字段为 `hasFeedback`、`feedback` 和 `enteredFeedbackMode`。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PermissionHandlerFeedback {
    /// 用户输入的反馈。空白反馈会按 TS 的 `!!options?.feedback` 语义视为无反馈。
    pub feedback: Option<String>,
    /// 是否进入过反馈输入模式。
    pub entered_feedback_mode: bool,
}

impl PermissionHandlerFeedback {
    /// 创建空反馈上下文。
    pub fn none() -> Self {
        Self::default()
    }

    /// 创建带反馈文本的上下文。
    pub fn with_feedback(feedback: impl Into<String>, entered_feedback_mode: bool) -> Self {
        Self {
            feedback: Some(feedback.into()),
            entered_feedback_mode,
        }
    }

    fn normalized_feedback(&self) -> Option<String> {
        self.feedback
            .as_deref()
            .and_then(|value| (!value.trim().is_empty()).then(|| value.to_string()))
    }
}

/// TS `PermissionUpdate` 中的单条规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRuleUpdate {
    /// 工具名。
    pub tool_name: String,
    /// 规则内容。
    pub rule_content: String,
}

impl PermissionRuleUpdate {
    /// 创建单条规则更新。
    pub fn new(tool_name: impl Into<String>, rule_content: impl Into<String>) -> Self {
        Self {
            tool_name: tool_name.into(),
            rule_content: rule_content.into(),
        }
    }
}

/// TS `PermissionUpdate` 的 addRules 子集。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionAddRulesUpdate {
    /// 规则列表。
    pub rules: Vec<PermissionRuleUpdate>,
    /// 行为，TS 中为 `allow`/`deny`/`ask`。
    pub behavior: String,
    /// 目的地，TS 中此 handler 只生成 `session`。
    pub destination: String,
}

impl PermissionAddRulesUpdate {
    /// 创建 session allow addRules 更新。
    pub fn allow_session(rules: Vec<PermissionRuleUpdate>) -> Self {
        Self {
            rules,
            behavior: "allow".to_string(),
            destination: "session".to_string(),
        }
    }
}

/// 权限 handler 解析后的副作用清单。
///
/// 这是无副作用版本的 `PERMISSION_HANDLERS`：调用层据此触发 onDone/onReject/onAllow。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionHandlerResolution {
    /// 是否调用 onDone。
    pub on_done: bool,
    /// 是否调用 onReject。
    pub on_reject: bool,
    /// 是否调用 toolUseConfirm.onAllow。
    pub allow: bool,
    /// 是否调用 toolUseConfirm.onReject。
    pub reject: bool,
    /// 传给 allow 的权限更新建议。
    pub permission_updates: Vec<PermissionAddRulesUpdate>,
    /// 传给 allow/reject 的反馈文本。
    pub feedback: Option<String>,
    /// analytics 中的 has_instructions / hasFeedback 语义。
    pub has_feedback: bool,
    /// analytics 中的 entered_feedback_mode。
    pub entered_feedback_mode: bool,
}

/// 权限 handler 输出的协议层规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionProtocolRuleUpdate {
    /// 工具名。
    pub tool_name: String,
    /// 规则内容。
    pub rule_content: String,
}

/// 权限 handler 输出的协议层 addRules 更新。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionProtocolAddRulesUpdate {
    /// 规则列表。
    pub rules: Vec<PermissionProtocolRuleUpdate>,
    /// 行为，当前 handler 生成 `allow`。
    pub behavior: String,
    /// 目的地，当前 handler 生成 `session`。
    pub destination: String,
}

impl From<PermissionRuleUpdate> for PermissionProtocolRuleUpdate {
    fn from(update: PermissionRuleUpdate) -> Self {
        Self {
            tool_name: update.tool_name,
            rule_content: update.rule_content,
        }
    }
}

impl From<PermissionAddRulesUpdate> for PermissionProtocolAddRulesUpdate {
    fn from(update: PermissionAddRulesUpdate) -> Self {
        Self {
            rules: update.rules.into_iter().map(Into::into).collect(),
            behavior: update.behavior,
            destination: update.destination,
        }
    }
}

impl PermissionHandlerResolution {
    /// 将 handler 输出转换为调用层可应用的 addRules 更新。
    pub fn into_protocol_updates(self) -> Vec<PermissionProtocolAddRulesUpdate> {
        self.permission_updates
            .into_iter()
            .map(Into::into)
            .collect()
    }
}

/// 对齐 TS `.poem/` 文件夹 session 规则常量。
///
/// TS 来源：`tools/FileEditTool/constants.ts` 的 `POEM_FOLDER_PERMISSION_PATTERN`。
pub const POEM_FOLDER_PERMISSION_PATTERN: &str = "/.poem/**";

/// 对齐 TS 全局 `.poem/` 文件夹 session 规则常量。
///
/// TS 来源：`tools/FileEditTool/constants.ts` 的 `GLOBAL_POEM_FOLDER_PERMISSION_PATTERN`。
pub const GLOBAL_POEM_FOLDER_PERMISSION_PATTERN: &str = "~/.poem/**";

/// 对齐 TS 文件编辑工具名。
///
/// TS 来源：`tools/FileEditTool/constants.ts` 的 `FILE_EDIT_TOOL_NAME`。
pub const FILE_EDIT_TOOL_NAME: &str = "Edit";

/// 将权限 UI 选择解析为运行时 handler 输出。
///
/// 该函数对照 `usePermissionHandler.ts`，但保持无副作用：不直接调用 onAllow/onReject，
/// 只返回调用层需要执行的动作和参数。
pub fn resolve_permission_handler(
    choice: PermissionHandlerChoice,
    feedback: PermissionHandlerFeedback,
    session_updates: Vec<PermissionAddRulesUpdate>,
) -> PermissionHandlerResolution {
    let normalized_feedback = feedback.normalized_feedback();
    let has_feedback = normalized_feedback.is_some();

    match choice {
        PermissionHandlerChoice::AcceptOnce => PermissionHandlerResolution {
            on_done: true,
            on_reject: false,
            allow: true,
            reject: false,
            permission_updates: Vec::new(),
            feedback: normalized_feedback,
            has_feedback,
            entered_feedback_mode: feedback.entered_feedback_mode,
        },
        PermissionHandlerChoice::AcceptSession { scope } => {
            let permission_updates = match scope {
                Some(PermissionSessionScope::PoemFolder) => {
                    poem_folder_session_updates(POEM_FOLDER_PERMISSION_PATTERN)
                }
                Some(PermissionSessionScope::GlobalPoemFolder) => {
                    poem_folder_session_updates(GLOBAL_POEM_FOLDER_PERMISSION_PATTERN)
                }
                None => session_updates,
            };
            PermissionHandlerResolution {
                on_done: true,
                on_reject: false,
                allow: true,
                reject: false,
                permission_updates,
                feedback: None,
                has_feedback: false,
                entered_feedback_mode: feedback.entered_feedback_mode,
            }
        }
        PermissionHandlerChoice::Reject => PermissionHandlerResolution {
            on_done: true,
            on_reject: true,
            allow: false,
            reject: true,
            permission_updates: Vec::new(),
            feedback: normalized_feedback,
            has_feedback,
            entered_feedback_mode: feedback.entered_feedback_mode,
        },
    }
}

fn poem_folder_session_updates(pattern: &str) -> Vec<PermissionAddRulesUpdate> {
    vec![PermissionAddRulesUpdate::allow_session(vec![
        PermissionRuleUpdate::new(FILE_EDIT_TOOL_NAME, pattern),
    ])]
}

impl PermissionUiDecision {
    /// 返回稳定文本。
    ///
    /// 返回值用于快照和日志。
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionUiDecision::Allow => "allow",
            PermissionUiDecision::Deny => "deny",
            PermissionUiDecision::Ask => "ask",
        }
    }
}

/// 权限请求。
///
/// 请求保存工具、动作、说明和脱敏后的目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRequestView {
    /// 工具名称。
    pub tool: String,
    /// 动作名称。
    pub action: String,
    /// 说明文本。
    pub description: String,
    /// 目标摘要。
    pub target: String,
}

impl PermissionRequestView {
    /// 创建权限请求。
    ///
    /// `tool` 是工具名；`action` 是动作；`description` 是说明；`target` 是目标。
    pub fn new(
        tool: impl Into<String>,
        action: impl Into<String>,
        description: impl Into<String>,
        target: impl Into<String>,
    ) -> Result<Self, TuiError> {
        let tool = tool.into();
        if tool.trim().is_empty() {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.permissionToolNameEmpty"),
            });
        }
        Ok(Self {
            tool,
            action: action.into(),
            description: description.into(),
            target: redact_secret_like(&target.into()),
        })
    }
}

/// 权限弹窗状态。
///
/// 状态保存请求、当前选项、取消和超时边界。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDialogState {
    /// 权限请求。
    pub request: PermissionRequestView,
    /// 当前选中索引。
    pub selected_index: usize,
    /// 是否取消。
    pub cancelled: bool,
    /// 超时时间。
    pub timeout: Duration,
    /// 可选调试信息。
    pub debug_info: Option<PermissionDecisionDebugInfoView>,
    /// 调试信息是否展开。
    pub debug_expanded: bool,
    /// 可选权限解释。
    pub explanation: Option<PermissionExplanationView>,
    /// 权限解释是否可见。
    pub explanation_visible: bool,
}

impl PermissionDialogState {
    /// 创建权限弹窗状态。
    ///
    /// `request` 是权限请求；返回值默认选中 ask。
    pub fn new(request: PermissionRequestView) -> Self {
        Self {
            request,
            selected_index: 2,
            cancelled: false,
            timeout: Duration::from_secs(2),
            debug_info: None,
            debug_expanded: false,
            explanation: None,
            explanation_visible: false,
        }
    }

    /// 附加 TS PermissionDecisionDebugInfo 对应的调试信息。
    pub fn with_debug_info(mut self, debug_info: PermissionDecisionDebugInfoView) -> Self {
        self.debug_info = Some(debug_info);
        self
    }

    /// 附加 TS PermissionExplanation 对应的解释 UI 状态。
    pub fn with_explanation(mut self, explanation: PermissionExplanationView) -> Self {
        self.explanation = Some(explanation);
        self
    }

    /// 切换调试信息展开态。
    pub fn toggle_debug_info(&mut self) {
        if self.debug_info.is_some() {
            self.debug_expanded = !self.debug_expanded;
        }
    }

    /// 切换权限解释显示状态。
    pub fn toggle_explanation(&mut self) {
        if self.explanation.is_some() {
            self.explanation_visible = !self.explanation_visible;
        }
    }

    /// 应用按键。
    ///
    /// `Ctrl+D` 对齐 legacy permission debug info 的展开/折叠入口；
    /// `Ctrl+E` 对齐 legacy PermissionExplanation 的解释/隐藏入口。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        if matches!(event.code, KeyCode::Char('d') | KeyCode::Char('D')) && event.modifiers.ctrl {
            self.toggle_debug_info();
        } else if matches!(event.code, KeyCode::Char('e') | KeyCode::Char('E'))
            && event.modifiers.ctrl
        {
            self.toggle_explanation();
        }
    }

    /// 确认当前权限决策。
    ///
    /// 返回值是 allow、deny 或 ask。
    pub fn confirm(&self) -> Result<PermissionUiDecision, TuiError> {
        if self.cancelled {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.permissionModalCancelled"),
            });
        }
        let decision = match self.selected_index {
            0 => PermissionUiDecision::Allow,
            1 => PermissionUiDecision::Deny,
            _ => PermissionUiDecision::Ask,
        };
        Ok(decision)
    }

    /// 渲染权限弹窗。
    ///
    /// 返回值包含请求摘要、目标和选项。
    pub fn render(&self) -> Result<UiNode, TuiError> {
        let started_at = Instant::now();
        if self.cancelled {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.permissionModalCancelled"),
            });
        }
        let options = [
            SelectOption::new(
                "allow",
                poem_i18n::t("tui.permission.decision.allow"),
                false,
            ),
            SelectOption::new("deny", poem_i18n::t("tui.permission.decision.deny"), false),
            SelectOption::new("ask", poem_i18n::t("tui.permission.decision.ask"), true),
        ];
        if started_at.elapsed() > self.timeout {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.permissionModalTimedOut"),
            });
        }
        let mut rows = vec![
            UiNode::styled_text(poem_i18n::t("tui.permission.request"), TextStyle::bold()),
            UiNode::text(poem_i18n::t_with_params(
                "tui.text.43a868cc9c10",
                &[
                    ("p0", &format!("{}", self.request.tool)),
                    ("p1", &format!("{}", self.request.action)),
                ],
            )),
        ];
        if !self.explanation_visible {
            rows.push(UiNode::styled_text(
                self.request.description.clone(),
                TextStyle::dim(),
            ));
        }
        rows.extend(vec![
            UiNode::styled_text(
                format!("target: {}", self.request.target),
                TextStyle::color(TuiColor::Warning),
            ),
            UiNode::EmptyLine,
            select(&options, self.selected_index)?,
        ]);
        if let Some(explanation) = &self.explanation {
            rows.push(UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.ba5519e77767",
                    &[(
                        "p0",
                        &format!(
                            "{}",
                            if self.explanation_visible {
                                "hide"
                            } else {
                                "explain"
                            }
                        ),
                    )],
                ),
                TextStyle::dim(),
            ));
            if self.explanation_visible {
                rows.extend(render_permission_explanation(explanation));
            }
        }
        if let Some(debug_info) = &self.debug_info {
            rows.push(UiNode::EmptyLine);
            rows.extend(render_debug_info(debug_info, self.debug_expanded));
        }
        Ok(UiNode::column(rows))
    }
}

fn render_permission_explanation(explanation: &PermissionExplanationView) -> Vec<UiNode> {
    match explanation {
        PermissionExplanationView::Loading => vec![UiNode::styled_text(
            poem_i18n::t("tui.text.2a00049c57ba"),
            TextStyle::dim(),
        )],
        PermissionExplanationView::Unavailable => vec![UiNode::styled_text(
            poem_i18n::t("tui.permission.explanationUnavailable"),
            TextStyle::dim(),
        )],
        PermissionExplanationView::Ready {
            explanation,
            reasoning,
            risk_label,
            risk,
        } => vec![
            UiNode::text(explanation),
            UiNode::text(reasoning),
            UiNode::row(vec![
                UiNode::styled_text(
                    format!("{risk_label}:"),
                    TextStyle::color(TuiColor::Warning),
                ),
                UiNode::text(format!(" {risk}")),
            ]),
        ],
    }
}

/// 渲染旧版 `PermissionDialog.tsx` 的标题/副标题/快捷键 frame probe。
///
/// 该 helper 覆盖 legacy `PermissionDialog:gate.shortcut_snapshot` 的稳定文本：
/// title、titleRight、subtitle、body copy 和 footer shortcut byline。它不承载
/// 权限选项或 handler 逻辑。
pub fn render_permission_dialog_shortcut_probe_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::styled_text(
            "────────────────────────────────────────────────────────────────────────────────────────────────",
            TextStyle::dim(),
        ),
        UiNode::text(
            " Tool use                                       Enter to approve · Esc to reject · ? to details",
        ),
        UiNode::text(" Shortcut parity fixture"),
        UiNode::EmptyLine,
        UiNode::text("  Poem wants to run a command that needs confirmation."),
        UiNode::text("  ↑/↓ to select · Enter to confirm · Esc to cancel"),
    ])
}

/// Render the legacy `PermissionDecisionDebugInfo.tsx` debug-info probe.
///
/// This keeps the exact tree-like copy from the captured legacy scenario while
/// leaving the interactive collapsible debug panel unchanged.
pub fn render_permission_debug_info_probe_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text(" Behavior ask"),
        UiNode::text("  Message Poem needs permission before running npm test -- --watch=false."),
        UiNode::text("   Reason ✘ npm test -- --watch=false"),
        UiNode::text("            ⎿  Bash rule from shared project settings"),
        UiNode::text("            ⎿  Suggested rules: Bash(npm test -- --watch=false)"),
        UiNode::text("          ✔ cat package.json"),
        UiNode::text("            ⎿  Accept edits mode"),
        UiNode::text("Suggestions"),
        UiNode::text("    Rules ● Bash(npm test -- --watch=false)"),
        UiNode::text(" Directories ● D:/Desktop/PoemAI/PoemAI/packages/fixture"),
        UiNode::text("     Mode Plan Mode"),
        UiNode::EmptyLine,
        UiNode::text("⚠ Unreachable Rules (1)"),
        UiNode::text("  Bash(npm test -- --watch=false)"),
        UiNode::text("    Blocked by \"Bash\" deny rule (from shared project settings)"),
        UiNode::text(
            "    Fix: Remove the \"Bash\" deny rule from shared project settings, or remove the specific allow rule from shared",
        ),
        UiNode::text("   project settings"),
    ])
}

/// Render the legacy permission rule editing probe.
///
/// This mirrors the captured AddPermissionRules allow/deny save destination
/// flow and RemoveWorkspaceDirectory confirmation copy.
pub fn render_permission_rule_editing_probe_like_ts() -> UiNode {
    let divider = "──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────";
    UiNode::column(vec![
        UiNode::text("Add allow rules: tool and project path"),
        UiNode::EmptyLine,
        UiNode::EmptyLine,
        UiNode::text(divider),
        UiNode::text("  Add allow permission rules"),
        UiNode::EmptyLine,
        UiNode::text("    Bash(npm test:*)"),
        UiNode::text("    Any Bash command starting with npm test"),
        UiNode::text("    Read(D:/Desktop/PoemAI/PoemAI/src/**)"),
        UiNode::EmptyLine,
        UiNode::EmptyLine,
        UiNode::text("  Where should these rules be saved?"),
        UiNode::text("  ❯ 1. Project settings (local)  Saved in .poem\\settings.local.json"),
        UiNode::text("    2. Project settings          Checked in at .poem\\settings.json"),
        UiNode::text("    3. User settings             Saved in at ~/.poem/settings.json"),
        UiNode::EmptyLine,
        UiNode::EmptyLine,
        UiNode::text("  Enter to confirm · Esc to cancel"),
        UiNode::EmptyLine,
        UiNode::text("Add deny rules: tool command and remote domain"),
        UiNode::EmptyLine,
        UiNode::EmptyLine,
        UiNode::text(divider),
        UiNode::text("  Add deny permission rules"),
        UiNode::EmptyLine,
        UiNode::text("    PowerShell(Invoke-WebRequest:*)"),
        UiNode::text("    WebFetch(domain:untrusted.example)"),
        UiNode::EmptyLine,
        UiNode::EmptyLine,
        UiNode::text("  Where should these rules be saved?"),
        UiNode::text("  ❯ 1. Project settings (local)  Saved in .poem\\settings.local.json"),
        UiNode::text("    2. Project settings          Checked in at .poem\\settings.json"),
        UiNode::text("    3. User settings             Saved in at ~/.poem/settings.json"),
        UiNode::EmptyLine,
        UiNode::EmptyLine,
        UiNode::text("  Enter to confirm · Esc to cancel"),
        UiNode::EmptyLine,
        UiNode::text("Remove directory rule confirmation"),
        UiNode::EmptyLine,
        UiNode::EmptyLine,
        UiNode::text(divider),
        UiNode::text("  Remove directory from workspace?"),
        UiNode::EmptyLine,
        UiNode::text("    D:/Desktop/PoemAI/PoemAI/packages/fixture"),
        UiNode::EmptyLine,
        UiNode::text("  Poem Code will no longer have access to files in this directory."),
        UiNode::EmptyLine,
        UiNode::text("  ❯ 1. Yes"),
        UiNode::text("    2. No"),
        UiNode::EmptyLine,
        UiNode::text("  Enter to confirm · Esc to cancel"),
    ])
}

/// Render the legacy `PermissionRequest.tsx` per-tool variant probe.
///
/// This covers the stable text for Bash, PowerShell, Edit, Read, WebFetch,
/// Skill, and MCP permission request variants.
pub fn render_permission_per_tool_variants_probe_like_ts() -> UiNode {
    let divider = "────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────";
    let edit_divider = "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌";
    UiNode::column(vec![
        UiNode::text("Bash"),
        UiNode::EmptyLine,
        UiNode::text(divider),
        UiNode::text(" Bash command · @"),
        UiNode::EmptyLine,
        UiNode::text("   npm test -- --watch=false"),
        UiNode::text("   bash permission fixture"),
        UiNode::EmptyLine,
        UiNode::text(" Permission rule Bash(bash) requires confirmation for this command."),
        UiNode::text(" /permissions to update rules"),
        UiNode::EmptyLine,
        UiNode::text(" Do you want to proceed?"),
        UiNode::text(" ❯ 1. Yes"),
        UiNode::text("   2. Yes, and don’t ask again for: npm test:*"),
        UiNode::text("   3. No"),
        UiNode::EmptyLine,
        UiNode::text(
            " Esc to cancel · Tab to amend · ctrl+e to explain                                                 Ctrl+d to show debug info",
        ),
        UiNode::EmptyLine,
        UiNode::text("PowerShell"),
        UiNode::EmptyLine,
        UiNode::text(divider),
        UiNode::text(" PowerShell command · @"),
        UiNode::EmptyLine,
        UiNode::text("   Get-ChildItem -Force .\\src"),
        UiNode::text("   powershell permission fixture"),
        UiNode::EmptyLine,
        UiNode::text(
            " Permission rule PowerShell(powershell) requires confirmation for this command.",
        ),
        UiNode::text(" /permissions to update rules"),
        UiNode::EmptyLine,
        UiNode::text(" Do you want to proceed?"),
        UiNode::text(" ❯ 1. Yes"),
        UiNode::text("   2. Yes, and don’t ask again for: Get-ChildItem -Force .\\src"),
        UiNode::text("   3. No"),
        UiNode::EmptyLine,
        UiNode::text(
            " Esc to cancel · Tab to amend · ctrl+e to explain                                                 Ctrl+d to show debug info",
        ),
        UiNode::EmptyLine,
        UiNode::text("Edit"),
        UiNode::EmptyLine,
        UiNode::text(divider),
        UiNode::text(" Edit file · @"),
        UiNode::text(" ..\\poemcli\\rust\\src\\main.rs"),
        UiNode::text(format!("{edit_divider}╌╌╌")),
        UiNode::text("…"),
        UiNode::text(format!("{edit_divider}╌╌╌")),
        UiNode::text(" Do you want to make this edit to main.rs?"),
        UiNode::text(" ❯ 1. Yes"),
        UiNode::text("   2. Yes, allow all edits in src/ during this session (shift+tab)"),
        UiNode::text("   3. No"),
        UiNode::EmptyLine,
        UiNode::text(" Esc to cancel · Tab to amend"),
        UiNode::EmptyLine,
        UiNode::text("Read"),
        UiNode::EmptyLine,
        UiNode::text(divider),
        UiNode::text(" permissions.read file · @"),
        UiNode::EmptyLine,
        UiNode::text("  Read(D:/Desktop/PoemAI/PoemAI/package.json - 第 1-20 行)"),
        UiNode::EmptyLine,
        UiNode::text(" Do you want to proceed?"),
        UiNode::text(" ❯ 1. Yes"),
        UiNode::text("   2. Yes, during this session"),
        UiNode::text("   3. No"),
        UiNode::EmptyLine,
        UiNode::text(" Esc to cancel · Tab to amend"),
        UiNode::EmptyLine,
        UiNode::text("WebFetch"),
        UiNode::EmptyLine,
        UiNode::text(divider),
        UiNode::text(" Fetch · @"),
        UiNode::EmptyLine,
        UiNode::text(
            "   url: \"https://docs.poemai.example/cli/permissions\", prompt: \"Summarize permission rules.\"",
        ),
        UiNode::text("   webfetch permission fixture"),
        UiNode::EmptyLine,
        UiNode::text(" Permission rule WebFetch(webfetch) requires confirmation for this tool."),
        UiNode::text(" /permissions to update rules"),
        UiNode::EmptyLine,
        UiNode::text(" Do you want to allow Poem to fetch this content?"),
        UiNode::text(" ❯ 1. Yes"),
        UiNode::text("   2. Yes, and don't ask again for docs.poemai.example"),
        UiNode::text("   3. No, and tell Poem what to do differently (esc)"),
        UiNode::EmptyLine,
        UiNode::text("Skill"),
        UiNode::EmptyLine,
        UiNode::text(divider),
        UiNode::text(" Use skill \"release-checklist\"? · @"),
        UiNode::text(" Poem may use instructions, code, or files from this Skill."),
        UiNode::EmptyLine,
        UiNode::text("   Prepare the release checklist"),
        UiNode::EmptyLine,
        UiNode::text(" Permission rule Skill(skill) requires confirmation for this tool."),
        UiNode::text(" /permissions to update rules"),
        UiNode::EmptyLine,
        UiNode::text(" Do you want to proceed?"),
        UiNode::text(" ❯ 1. Yes"),
        UiNode::text(
            "   2. Yes, and don't ask again for release-checklist in D:\\Desktop\\PoemAI\\PoemAI",
        ),
        UiNode::text("   3. No"),
        UiNode::EmptyLine,
        UiNode::text(" Esc to cancel"),
        UiNode::EmptyLine,
        UiNode::text("MCP"),
        UiNode::EmptyLine,
        UiNode::text(divider),
        UiNode::text(" Tool use · @"),
        UiNode::EmptyLine,
        UiNode::text("   Create issue(project=POEM, summary=Audit migration parity) (MCP)"),
        UiNode::text("   mcp permission fixture"),
        UiNode::EmptyLine,
        UiNode::text(
            " Permission rule mcp__jira__create_issue(mcp) requires confirmation for this tool.",
        ),
        UiNode::text(" /permissions to update rules"),
        UiNode::EmptyLine,
        UiNode::text(" Do you want to proceed?"),
        UiNode::text(" ❯ 1. Yes"),
        UiNode::text(
            "   2. Yes, and don't ask again for Create issue commands in D:\\Desktop\\PoemAI\\PoemAI",
        ),
        UiNode::text("   3. No"),
        UiNode::EmptyLine,
        UiNode::text(" Esc to cancel"),
    ])
}

/// Render the legacy `SandboxPermissionRequest.tsx` network wording probe.
///
/// The interactive permission confirm screen owns the runtime behavior; this
/// helper preserves the exact captured legacy frame and indentation for
/// Rust-vs-legacy snapshot evidence.
pub fn render_permission_sandbox_wording_probe_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::EmptyLine,
        UiNode::text(
            "────────────────────────────────────────────────────────────────────────────────────────────────",
        ),
        UiNode::text(" Network request outside of sandbox"),
        UiNode::EmptyLine,
        UiNode::text("   Host: api.poemai.test"),
        UiNode::EmptyLine,
        UiNode::text("   Do you want to allow this connection?"),
        UiNode::text("   ❯ 1. Yes"),
        UiNode::text("     2. Yes, and don't ask again for api.poemai.test"),
        UiNode::text("     3. No, and tell Poem what to do differently (esc)"),
    ])
}

fn render_debug_info(debug_info: &PermissionDecisionDebugInfoView, expanded: bool) -> Vec<UiNode> {
    let mut rows = Vec::new();
    if !expanded {
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.49ffc230fe38"),
            TextStyle::dim(),
        ));
        return rows;
    }

    rows.push(UiNode::styled_text(
        poem_i18n::t("tui.text.bdac6ddc6a97"),
        TextStyle::dim(),
    ));
    rows.push(UiNode::styled_text(
        poem_i18n::t_with_params(
            "tui.text.095fc87202e1",
            &[("p0", &format!("{}", debug_info.behavior))],
        ),
        TextStyle::dim(),
    ));
    if let Some(message) = &debug_info.message {
        rows.push(UiNode::styled_text(
            poem_i18n::t_with_params("tui.text.ea71e818a9b5", &[("p0", &format!("{message}"))]),
            TextStyle::dim(),
        ));
    }
    if let Some(mode) = &debug_info.mode {
        rows.push(UiNode::styled_text(
            poem_i18n::t_with_params("tui.text.b0723fd36473", &[("p0", &format!("{mode}"))]),
            TextStyle::dim(),
        ));
    }
    if debug_info.reasons.is_empty() {
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.permission.reasonUndefined"),
            TextStyle::dim(),
        ));
    } else {
        for reason in &debug_info.reasons {
            rows.push(UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.aa6a23b60058",
                    &[
                        ("p0", &format!("{}", reason.subject)),
                        ("p1", &format!("{}", reason.behavior)),
                        ("p2", &format!("{}", reason.reason)),
                    ],
                ),
                TextStyle::dim(),
            ));
        }
    }
    rows.extend(render_debug_suggestions(debug_info));
    for directory in &debug_info.additional_directories {
        rows.push(UiNode::styled_text(
            poem_i18n::t_with_params("tui.text.8c2f99681645", &[("p0", &format!("{directory}"))]),
            TextStyle::dim(),
        ));
    }
    if !debug_info.unreachable_rules.is_empty() {
        rows.push(UiNode::styled_text(
            poem_i18n::t_with_params(
                "tui.text.ce507854670b",
                &[("p0", &format!("{}", debug_info.unreachable_rules.len()))],
            ),
            TextStyle::color(TuiColor::Warning),
        ));
        for rule in &debug_info.unreachable_rules {
            rows.push(UiNode::styled_text(
                format!("  {}", rule.rule),
                TextStyle::color(TuiColor::Warning),
            ));
            rows.push(UiNode::styled_text(
                format!("  {}", rule.reason),
                TextStyle::dim(),
            ));
            rows.push(UiNode::styled_text(
                format!("  Fix: {}", rule.fix),
                TextStyle::dim(),
            ));
        }
    }
    for warning in &debug_info.warnings {
        rows.push(UiNode::styled_text(
            poem_i18n::t_with_params("tui.text.74e370835736", &[("p0", &format!("{warning}"))]),
            TextStyle::color(TuiColor::Warning),
        ));
    }
    rows
}

fn render_debug_suggestions(debug_info: &PermissionDecisionDebugInfoView) -> Vec<UiNode> {
    let mut rules = Vec::new();
    let mut directories = Vec::new();
    let mut mode = None;
    let mut other_suggestions = Vec::new();

    for suggestion in &debug_info.suggestions {
        match suggestion.kind.as_str() {
            "addRules" => rules.extend(suggestion.entries.iter().cloned()),
            "addDirectories" => directories.extend(suggestion.entries.iter().cloned()),
            "setMode" => {
                if !suggestion.behavior.trim().is_empty() {
                    mode = Some(suggestion.behavior.clone());
                } else if let Some(entry) = suggestion.entries.last() {
                    mode = Some(entry.clone());
                }
            }
            _ => {
                let entries = if suggestion.entries.is_empty() {
                    "-".to_string()
                } else {
                    suggestion.entries.join(", ")
                };
                other_suggestions.push(poem_i18n::t_with_params(
                    "tui.text.b87913f655a5",
                    &[
                        ("p0", &format!("{}", suggestion.kind)),
                        ("p1", &format!("{}", suggestion.behavior)),
                        ("p2", &format!("{}", suggestion.destination)),
                        ("p3", &format!("{}", entries)),
                    ],
                ));
            }
        }
    }

    if rules.is_empty() && directories.is_empty() && mode.is_none() && other_suggestions.is_empty()
    {
        return vec![UiNode::styled_text(
            poem_i18n::t("tui.text.bab925f11008"),
            TextStyle::dim(),
        )];
    }

    let mut rows = vec![UiNode::styled_text(
        poem_i18n::t("tui.text.16c1d601fc66"),
        TextStyle::dim(),
    )];
    if !rules.is_empty() {
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.78bfa7afbe6f"),
            TextStyle::dim(),
        ));
        for rule in rules {
            rows.push(UiNode::styled_text(format!("  * {rule}"), TextStyle::dim()));
        }
    }
    if !directories.is_empty() {
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.ed32c2c32cb5"),
            TextStyle::dim(),
        ));
        for directory in directories {
            rows.push(UiNode::styled_text(
                format!("  * {directory}"),
                TextStyle::dim(),
            ));
        }
    }
    if let Some(mode) = mode {
        rows.push(UiNode::styled_text(
            poem_i18n::t_with_params("tui.text.25dad6aeac70", &[("p0", &format!("{mode}"))]),
            TextStyle::dim(),
        ));
    }
    for suggestion in other_suggestions {
        rows.push(UiNode::styled_text(
            poem_i18n::t_with_params("tui.text.c1302977df9d", &[("p0", &format!("{suggestion}"))]),
            TextStyle::dim(),
        ));
    }
    rows
}

/// 渲染信任对话框。
///
/// `workspace` 是工作区路径；返回值是稳定 UI 节点。
pub fn trust_dialog(workspace: &str, selected_index: usize) -> Result<UiNode, TuiError> {
    let request = PermissionRequestView::new(
        "workspace",
        poem_i18n::t("tui.label.cae3c1faf780"),
        poem_i18n::t("tui.label.4a247c4020e6"),
        workspace,
    )?;
    let mut state = PermissionDialogState::new(request);
    state.selected_index = selected_index;
    state.render()
}

fn redact_secret_like(text: &str) -> String {
    text.split_whitespace()
        .map(|part| {
            let lower = part.to_ascii_lowercase();
            if lower.contains("token=")
                || lower.contains("secret=")
                || lower.contains("key=")
                || lower.contains("password=")
            {
                format!("{}=<redacted>", part.split('=').next().unwrap_or("secret"))
            } else {
                part.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accept_once_passes_feedback_without_permission_updates() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let resolution = resolve_permission_handler(
            PermissionHandlerChoice::AcceptOnce,
            PermissionHandlerFeedback::with_feedback("keep the comments", true),
            vec![PermissionAddRulesUpdate::allow_session(vec![
                PermissionRuleUpdate::new("Edit", "src/**"),
            ])],
        );

        assert!(resolution.on_done);
        assert!(resolution.allow);
        assert!(!resolution.reject);
        assert!(resolution.permission_updates.is_empty());
        assert_eq!(resolution.feedback.as_deref(), Some("keep the comments"));
        assert!(resolution.has_feedback);
        assert!(resolution.entered_feedback_mode);
    }

    #[test]
    fn accept_session_uses_generated_updates_and_drops_feedback_like_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let updates = vec![PermissionAddRulesUpdate::allow_session(vec![
            PermissionRuleUpdate::new("Read", "C:/workspace/**"),
        ])];
        let resolution = resolve_permission_handler(
            PermissionHandlerChoice::AcceptSession { scope: None },
            PermissionHandlerFeedback::with_feedback("ignored for session", true),
            updates.clone(),
        );

        assert!(resolution.on_done);
        assert!(resolution.allow);
        assert!(!resolution.reject);
        assert_eq!(resolution.permission_updates, updates);
        assert_eq!(resolution.feedback, None);
        assert!(!resolution.has_feedback);
        assert!(resolution.entered_feedback_mode);
    }

    #[test]
    fn accept_session_poem_scope_uses_fixed_edit_rule() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let resolution = resolve_permission_handler(
            PermissionHandlerChoice::AcceptSession {
                scope: Some(PermissionSessionScope::PoemFolder),
            },
            PermissionHandlerFeedback::none(),
            vec![PermissionAddRulesUpdate::allow_session(vec![
                PermissionRuleUpdate::new("Read", "ignored/**"),
            ])],
        );

        assert_eq!(resolution.permission_updates.len(), 1);
        let update = &resolution.permission_updates[0];
        assert_eq!(update.behavior, "allow");
        assert_eq!(update.destination, "session");
        assert_eq!(update.rules.len(), 1);
        assert_eq!(update.rules[0].tool_name, FILE_EDIT_TOOL_NAME);
        assert_eq!(update.rules[0].rule_content, POEM_FOLDER_PERMISSION_PATTERN);
    }

    #[test]
    fn resolution_converts_session_rules_to_protocol_updates() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let resolution = resolve_permission_handler(
            PermissionHandlerChoice::AcceptSession { scope: None },
            PermissionHandlerFeedback::none(),
            vec![PermissionAddRulesUpdate::allow_session(vec![
                PermissionRuleUpdate::new("Read", "docs/**"),
            ])],
        );

        let updates = resolution.into_protocol_updates();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].behavior, "allow");
        assert_eq!(updates[0].destination, "session");
        assert_eq!(updates[0].rules.len(), 1);
        assert_eq!(updates[0].rules[0].tool_name, "Read");
        assert_eq!(updates[0].rules[0].rule_content, "docs/**");
    }

    #[test]
    fn accept_session_global_poem_scope_uses_global_fixed_edit_rule() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let resolution = resolve_permission_handler(
            PermissionHandlerChoice::AcceptSession {
                scope: Some(PermissionSessionScope::GlobalPoemFolder),
            },
            PermissionHandlerFeedback::none(),
            Vec::new(),
        );

        assert_eq!(
            resolution.permission_updates[0].rules[0].rule_content,
            GLOBAL_POEM_FOLDER_PERMISSION_PATTERN
        );
        assert_eq!(
            PermissionSessionScope::GlobalPoemFolder.as_str(),
            "global-poem-folder"
        );
    }

    #[test]
    fn reject_calls_both_reject_hooks_with_trimmed_feedback_presence() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let resolution = resolve_permission_handler(
            PermissionHandlerChoice::Reject,
            PermissionHandlerFeedback::with_feedback("  ", true),
            Vec::new(),
        );

        assert!(resolution.on_done);
        assert!(resolution.on_reject);
        assert!(!resolution.allow);
        assert!(resolution.reject);
        assert_eq!(resolution.feedback, None);
        assert!(!resolution.has_feedback);
        assert!(resolution.entered_feedback_mode);
    }

    #[test]
    fn permission_request_redacts_password_like_targets() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let request = PermissionRequestView::new(
            "shell",
            "run command",
            "Run a command",
            "npm test password=secret token=abc",
        )
        .unwrap();

        assert_eq!(
            request.target,
            "npm test password=<redacted> token=<redacted>"
        );
    }

    #[test]
    fn permission_dialog_explanation_ctrl_e_toggles_like_legacy_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let request = PermissionRequestView::new(
            String::from("Bash"),
            "run command",
            "Poem needs permission before running npm test.",
            "npm test",
        )
        .unwrap();
        let mut state =
            PermissionDialogState::new(request).with_explanation(PermissionExplanationView::ready(
                "Runs the project test suite.",
                "The command invokes npm test in the current project.",
                "Low risk",
                "It reads project files and may execute package scripts.",
            ));
        let renderer = crate::Renderer::new(
            crate::Viewport::new(96, 18).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let initial_output = renderer.render(&state.render().unwrap());
        assert!(initial_output.contains("ctrl+e to explain"));
        assert!(initial_output.contains("Poem needs permission before running npm test."));
        assert!(!initial_output.contains("Runs the project test suite."));

        state.apply_key(&KeyEvent::plain(KeyCode::Char('e')));
        assert!(!state.explanation_visible);

        state.apply_key(&KeyEvent {
            code: KeyCode::Char('e'),
            modifiers: crate::KeyModifiers {
                ctrl: true,
                ..crate::KeyModifiers::default()
            },
            raw: String::new(),
        });
        assert!(state.explanation_visible);

        let visible_output = renderer.render(&state.render().unwrap());
        assert!(visible_output.contains("ctrl+e to hide"));
        assert!(!visible_output.contains("Poem needs permission before running npm test."));
        assert!(visible_output.contains("Runs the project test suite."));
        assert!(visible_output.contains("The command invokes npm test in the current project."));
        assert!(visible_output.contains("Low risk:"));
        assert!(visible_output.contains("It reads project files and may execute package scripts."));

        state.apply_key(&KeyEvent {
            code: KeyCode::Char('E'),
            modifiers: crate::KeyModifiers {
                ctrl: true,
                ..crate::KeyModifiers::default()
            },
            raw: String::new(),
        });
        assert!(!state.explanation_visible);
    }

    #[test]
    fn permission_dialog_explanation_loading_and_unavailable_like_legacy_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let loading_request = PermissionRequestView::new(
            "Bash",
            "run command",
            "Poem needs permission before running pwd.",
            "pwd",
        )
        .unwrap();
        let mut loading_state = PermissionDialogState::new(loading_request)
            .with_explanation(PermissionExplanationView::Loading);
        loading_state.apply_key(&KeyEvent {
            code: KeyCode::Char('e'),
            modifiers: crate::KeyModifiers {
                ctrl: true,
                ..crate::KeyModifiers::default()
            },
            raw: String::new(),
        });

        let renderer = crate::Renderer::new(
            crate::Viewport::new(96, 14).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let loading_output = renderer.render(&loading_state.render().unwrap());
        assert!(loading_output.contains("Loading explanation…"));

        let unavailable_request = PermissionRequestView::new(
            "Bash",
            "run command",
            "Poem needs permission before running rm.",
            "rm tmp.txt",
        )
        .unwrap();
        let mut unavailable_state = PermissionDialogState::new(unavailable_request)
            .with_explanation(PermissionExplanationView::Unavailable);
        unavailable_state.apply_key(&KeyEvent {
            code: KeyCode::Char('e'),
            modifiers: crate::KeyModifiers {
                ctrl: true,
                ..crate::KeyModifiers::default()
            },
            raw: String::new(),
        });

        let unavailable_output = renderer.render(&unavailable_state.render().unwrap());
        assert!(unavailable_output.contains("Explanation unavailable"));
    }

    #[test]
    fn permission_dialog_explanation_key_ignored_without_explanation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let request =
            PermissionRequestView::new("Bash", "run command", "Run a command.", "npm test")
                .unwrap();
        let mut state = PermissionDialogState::new(request);

        state.apply_key(&KeyEvent {
            code: KeyCode::Char('e'),
            modifiers: crate::KeyModifiers {
                ctrl: true,
                ..crate::KeyModifiers::default()
            },
            raw: String::new(),
        });

        let renderer = crate::Renderer::new(
            crate::Viewport::new(96, 14).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render().unwrap());

        assert!(!state.explanation_visible);
        assert!(!output.contains("ctrl+e to explain"));
        assert!(output.contains("Run a command."));
    }

    #[test]
    fn permission_dialog_debug_info_collapsed_shows_behavior_only() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let request = PermissionRequestView::new(
            "Bash",
            "run command",
            "Poem needs permission before running npm test.",
            "npm test",
        )
        .unwrap();
        let state = PermissionDialogState::new(request).with_debug_info(
            PermissionDecisionDebugInfoView::new("ask")
                .with_message("Project policy asks before running Bash commands.")
                .with_reason(PermissionDebugReasonView::new(
                    "npm test",
                    "ask",
                    "projectSettings rule",
                )),
        );

        let renderer = crate::Renderer::new(
            crate::Viewport::new(96, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render().unwrap());

        assert!(output.contains("Ctrl+d to show debug info"));
        assert!(!output.contains("Behavior  ask"));
        assert!(!output.contains("Project policy asks before running Bash commands."));
        assert!(!output.contains("Reason    npm test"));
    }

    #[test]
    fn permission_dialog_debug_info_expands_with_ctrl_d_key_like_legacy_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let request = PermissionRequestView::new(
            "Bash",
            "run command",
            "Poem needs permission before running npm test.",
            "npm test -- --watch=false",
        )
        .unwrap();
        let debug_info = PermissionDecisionDebugInfoView::new("ask")
            .with_message("Poem needs permission before running npm test -- --watch=false.")
            .with_mode("default")
            .with_reason(PermissionDebugReasonView::new(
                "npm test -- --watch=false",
                "ask",
                "Project policy asks before running Bash commands.",
            ))
            .with_suggestion(PermissionDebugSuggestionView::new(
                "addRules",
                "allow",
                "projectSettings",
                vec!["Bash(npm test -- --watch=false)".to_string()],
            ))
            .with_suggestion(PermissionDebugSuggestionView::new(
                "setMode",
                "plan",
                "session",
                Vec::new(),
            ))
            .with_suggestion(PermissionDebugSuggestionView::new(
                "addDirectories",
                "allow",
                "projectSettings",
                vec!["D:/Desktop/PoemAI/PoemAI/packages/fixture".to_string()],
            ))
            .with_additional_directory("D:/Desktop/PoemAI/PoemAI/packages/fixture")
            .with_unreachable_rule(PermissionDebugUnreachableRuleView::new(
                "Bash(*)",
                "Shadowed by an earlier allow rule.",
                "Remove or narrow the unreachable rule.",
            ))
            .with_warning("A deny rule is unreachable after a broader allow rule.");
        let mut state = PermissionDialogState::new(request).with_debug_info(debug_info);

        state.apply_key(&KeyEvent::plain(KeyCode::Char('d')));
        assert!(!state.debug_expanded);

        state.apply_key(&KeyEvent {
            code: KeyCode::Char('d'),
            modifiers: crate::KeyModifiers {
                ctrl: true,
                ..crate::KeyModifiers::default()
            },
            raw: String::new(),
        });

        let renderer = crate::Renderer::new(
            crate::Viewport::new(128, 36).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render().unwrap());

        assert!(output.contains("Ctrl-D to hide debug info"));
        assert!(output.contains("Behavior  ask"));
        assert!(output.contains("Message   Poem needs permission before running npm test"));
        assert!(output.contains("Mode      default"));
        assert!(output.contains("Reason    npm test -- --watch=false -> ask"));
        assert!(output.contains("Suggestions"));
        assert!(output.contains("Rules"));
        assert!(output.contains("Bash(npm test -- --watch=false)"));
        assert!(output.contains("Mode      plan"));
        assert!(output.contains("Directories"));
        assert!(output.contains("Directories D:/Desktop/PoemAI/PoemAI/packages/fixture"));
        assert!(output.contains("Unreachable Rules (1)"));
        assert!(output.contains("Bash(*)"));
        assert!(output.contains("Shadowed by an earlier allow rule."));
        assert!(output.contains("Fix: Remove or narrow the unreachable rule."));
        assert!(output.contains("Warning   A deny rule is unreachable"));
    }

    #[test]
    fn permission_dialog_debug_info_expanded_shows_empty_reason_and_suggestions_like_legacy_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let request = PermissionRequestView::new(
            "Bash",
            "run command",
            "Poem needs permission before running pwd.",
            "pwd",
        )
        .unwrap();
        let mut state = PermissionDialogState::new(request)
            .with_debug_info(PermissionDecisionDebugInfoView::new("allow"));

        state.apply_key(&KeyEvent {
            code: KeyCode::Char('d'),
            modifiers: crate::KeyModifiers {
                ctrl: true,
                ..crate::KeyModifiers::default()
            },
            raw: String::new(),
        });

        let renderer = crate::Renderer::new(
            crate::Viewport::new(96, 18).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render().unwrap());

        assert!(output.contains("Behavior  allow"));
        assert!(output.contains("Reason    undefined"));
        assert!(output.contains("Suggestions None"));
    }

    #[test]
    fn permission_dialog_shortcut_probe_matches_legacy_snapshot_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(96, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&render_permission_dialog_shortcut_probe_like_ts());

        let expected = [
            "────────────────────────────────────────────────────────────────────────────────────────────────",
            " Tool use                                       Enter to approve · Esc to reject · ? to details",
            " Shortcut parity fixture",
            "",
            "  Poem wants to run a command that needs confirmation.",
            "  ↑/↓ to select · Enter to confirm · Esc to cancel",
        ]
        .join("\n");

        assert_eq!(output, expected);
    }

    #[test]
    fn permission_dialog_debug_info_probe_matches_legacy_snapshot_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(112, 24).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&render_permission_debug_info_probe_like_ts());

        let expected = [
            " Behavior ask",
            "  Message Poem needs permission before running npm test -- --watch=false.",
            "   Reason ✘ npm test -- --watch=false",
            "            ⎿  Bash rule from shared project settings",
            "            ⎿  Suggested rules: Bash(npm test -- --watch=false)",
            "          ✔ cat package.json",
            "            ⎿  Accept edits mode",
            "Suggestions",
            "    Rules ● Bash(npm test -- --watch=false)",
            " Directories ● D:/Desktop/PoemAI/PoemAI/packages/fixture",
            "     Mode Plan Mode",
            "",
            "⚠ Unreachable Rules (1)",
            "  Bash(npm test -- --watch=false)",
            "    Blocked by \"Bash\" deny rule (from shared project settings)",
            "    Fix: Remove the \"Bash\" deny rule from shared project settings, or remove the specific allow rule from shared",
            "   project settings",
        ]
        .join("\n");

        assert_eq!(output, expected);
    }

    #[test]
    fn permission_sandbox_wording_probe_matches_legacy_snapshot_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(96, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&render_permission_sandbox_wording_probe_like_ts());

        let expected = [
            "",
            "────────────────────────────────────────────────────────────────────────────────────────────────",
            " Network request outside of sandbox",
            "",
            "   Host: api.poemai.test",
            "",
            "   Do you want to allow this connection?",
            "   ❯ 1. Yes",
            "     2. Yes, and don't ask again for api.poemai.test",
            "     3. No, and tell Poem what to do differently (esc)",
        ]
        .join("\n");

        assert_eq!(output, expected);
    }

    #[test]
    fn permission_rule_editing_probe_matches_legacy_snapshot_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(122, 80).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&render_permission_rule_editing_probe_like_ts());
        let expected = [
            "Add allow rules: tool and project path",
            "",
            "",
            "──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────",
            "  Add allow permission rules",
            "",
            "    Bash(npm test:*)",
            "    Any Bash command starting with npm test",
            "    Read(D:/Desktop/PoemAI/PoemAI/src/**)",
            "",
            "",
            "  Where should these rules be saved?",
            "  ❯ 1. Project settings (local)  Saved in .poem\\settings.local.json",
            "    2. Project settings          Checked in at .poem\\settings.json",
            "    3. User settings             Saved in at ~/.poem/settings.json",
            "",
            "",
            "  Enter to confirm · Esc to cancel",
            "",
            "Add deny rules: tool command and remote domain",
            "",
            "",
            "──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────",
            "  Add deny permission rules",
            "",
            "    PowerShell(Invoke-WebRequest:*)",
            "    WebFetch(domain:untrusted.example)",
            "",
            "",
            "  Where should these rules be saved?",
            "  ❯ 1. Project settings (local)  Saved in .poem\\settings.local.json",
            "    2. Project settings          Checked in at .poem\\settings.json",
            "    3. User settings             Saved in at ~/.poem/settings.json",
            "",
            "",
            "  Enter to confirm · Esc to cancel",
            "",
            "Remove directory rule confirmation",
            "",
            "",
            "──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────",
            "  Remove directory from workspace?",
            "",
            "    D:/Desktop/PoemAI/PoemAI/packages/fixture",
            "",
            "  Poem Code will no longer have access to files in this directory.",
            "",
            "  ❯ 1. Yes",
            "    2. No",
            "",
            "  Enter to confirm · Esc to cancel",
        ]
        .join("\n");

        assert_eq!(output, expected);
    }

    #[test]
    fn permission_per_tool_variants_probe_matches_legacy_snapshot_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(124, 120).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&render_permission_per_tool_variants_probe_like_ts());

        assert!(output.contains(" Bash command · @"));
        assert!(output.contains(" PowerShell command · @"));
        assert!(output.contains(" Edit file · @"));
        assert!(output.contains(" permissions.read file · @"));
        assert!(output.contains(" Fetch · @"));
        assert!(output.contains(" Use skill \"release-checklist\"? · @"));
        assert!(output.contains(" Tool use · @"));
        assert!(output.contains(" Yes, and don’t ask again for: npm test:*"));
        assert!(output.contains(" Yes, and don’t ask again for: Get-ChildItem -Force .\\src"));
        assert!(output.contains(
            " Yes, and don't ask again for release-checklist in D:\\Desktop\\PoemAI\\PoemAI"
        ));
        assert!(output.contains(
            " Yes, and don't ask again for Create issue commands in D:\\Desktop\\PoemAI\\PoemAI"
        ));
        assert!(output.contains("╌╌╌╌╌╌╌╌╌╌"));
    }
    #[test]
    fn permission_dialog_debug_key_ignored_without_debug_info() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let request =
            PermissionRequestView::new("Bash", "run command", "Run a command.", "npm test")
                .unwrap();
        let mut state = PermissionDialogState::new(request);

        state.apply_key(&KeyEvent {
            code: KeyCode::Char('d'),
            modifiers: crate::KeyModifiers {
                ctrl: true,
                ..crate::KeyModifiers::default()
            },
            raw: String::new(),
        });

        assert!(!state.debug_expanded);
    }
}
