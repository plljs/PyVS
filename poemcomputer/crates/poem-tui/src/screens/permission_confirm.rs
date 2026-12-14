//! 权限确认屏幕。
//!
//! 本模块对齐 TS 权限确认对话框，提供工具调用权限确认。

use crate::text_width::{text_display_width, wrap_display_width};
use crate::{KeyCode, KeyEvent, TextStyle, TuiColor, UiNode, pane};
use std::path::Path;

/// IDE diff 权限提示详情。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdeDiffPrompt {
    /// IDE 显示名称。
    pub ide_name: String,
    /// 是否显示“保存文件继续”的提示。
    pub save_file_to_continue: bool,
}

impl IdeDiffPrompt {
    /// 创建 IDE diff 权限提示详情。
    pub fn new(ide_name: impl Into<String>) -> Self {
        Self {
            ide_name: ide_name.into(),
            save_file_to_continue: false,
        }
    }

    /// 设置是否显示保存提示。
    pub fn with_save_file_to_continue(mut self, enabled: bool) -> Self {
        self.save_file_to_continue = enabled;
        self
    }
}

/// 权限请求详情。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRequest {
    /// 工具名称。
    pub tool_name: String,
    /// 操作描述。
    pub description: String,
    /// 目标（如文件路径）。
    pub target: Option<String>,
    /// 风险级别标签。
    pub risk_level: String,
    /// 命令详情（可选）。
    pub command_detail: Option<String>,
    /// 符号链接目标（可选）。
    pub symlink_target: Option<String>,
    /// 符号链接目标是否在工作目录外。
    pub symlink_outside_working_dir: bool,
    /// IDE diff 专用提示（可选）。
    pub ide_diff: Option<IdeDiffPrompt>,
}

impl PermissionRequest {
    /// 创建权限请求。
    pub fn new(tool_name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            tool_name: tool_name.into(),
            description: description.into(),
            target: None,
            risk_level: "medium".to_string(),
            command_detail: None,
            symlink_target: None,
            symlink_outside_working_dir: false,
            ide_diff: None,
        }
    }

    /// 设置目标。
    pub fn with_target(mut self, target: impl Into<String>) -> Self {
        self.target = Some(target.into());
        self
    }

    /// 设置风险级别。
    pub fn with_risk(mut self, level: impl Into<String>) -> Self {
        self.risk_level = level.into();
        self
    }

    /// 设置命令详情。
    pub fn with_command(mut self, cmd: impl Into<String>) -> Self {
        self.command_detail = Some(cmd.into());
        self
    }

    /// 设置符号链接目标。
    pub fn with_symlink_target(
        mut self,
        target: impl Into<String>,
        outside_working_dir: bool,
    ) -> Self {
        self.symlink_target = Some(target.into());
        self.symlink_outside_working_dir = outside_working_dir;
        self
    }

    /// 设置 IDE diff 专用提示。
    pub fn with_ide_diff_prompt(mut self, prompt: IdeDiffPrompt) -> Self {
        self.ide_diff = Some(prompt);
        self
    }
}

/// 权限决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    /// 允许一次。
    AllowOnce,
    /// 始终允许。
    AllowAlways,
    /// 本会话允许同类文件权限。
    AllowSession,
    /// 本会话允许 Poem 编辑项目 `.poem` 设置目录。
    AllowPoemFolderSession,
    /// 本会话允许 Poem 编辑全局 `~/.poem` 设置目录。
    AllowGlobalPoemFolderSession,
    /// 应用权限建议。
    ApplySuggestions,
    /// 本会话始终同意：之后所有权限请求自动同意，不写任何规则；显式 deny 规则仍然优先。
    AllowAllSession,
    /// 拒绝。
    Deny,
}

/// 文件权限操作类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilePermissionOperation {
    /// 读取文件。
    Read,
    /// 写入文件。
    Write,
    /// 创建文件。
    Create,
}

/// 文件路径相对于当前权限上下文的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilePermissionLocation {
    /// 位于允许的工作目录内。
    AllowedWorkingPath,
    /// 位于允许工作目录外；携带目录名称用于 session option 文案。
    OutsideWorkingPath,
    /// 位于项目 `.poem` 目录内。
    ProjectPoemFolder,
    /// 位于全局 `~/.poem` 目录内。
    GlobalPoemFolder,
}

/// 生成 TS FilePermissionDialog 对应的选项列表。
pub fn file_permission_options(
    operation: FilePermissionOperation,
    location: FilePermissionLocation,
    directory_name: Option<&str>,
) -> Vec<(String, PermissionDecision)> {
    let mut options = vec![("Yes".to_string(), PermissionDecision::AllowOnce)];

    if matches!(
        location,
        FilePermissionLocation::ProjectPoemFolder | FilePermissionLocation::GlobalPoemFolder
    ) && operation != FilePermissionOperation::Read
    {
        let decision = if location == FilePermissionLocation::ProjectPoemFolder {
            PermissionDecision::AllowPoemFolderSession
        } else {
            PermissionDecision::AllowGlobalPoemFolderSession
        };
        options.push((
            "Yes, and allow Poem to edit its own settings for this session".to_string(),
            decision,
        ));
    } else {
        let label = match (operation, location) {
            (FilePermissionOperation::Read, FilePermissionLocation::AllowedWorkingPath) => {
                "Yes, during this session".to_string()
            }
            (_, FilePermissionLocation::AllowedWorkingPath) => {
                "Yes, allow all edits during this session (Shift+Tab)".to_string()
            }
            (FilePermissionOperation::Read, _) => {
                let dir = directory_name
                    .filter(|name| !name.is_empty())
                    .unwrap_or("this directory");
                format!("Yes, allow reading from {dir}/ during this session")
            }
            (_, _) => {
                let dir = directory_name
                    .filter(|name| !name.is_empty())
                    .unwrap_or("this directory");
                format!("Yes, allow all edits in {dir}/ during this session (Shift+Tab)")
            }
        };
        options.push((label, PermissionDecision::AllowSession));
    }

    options.push(("No".to_string(), PermissionDecision::Deny));
    options
}

/// 权限反馈输入目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionFeedbackTarget {
    /// 允许一次反馈。
    Accept,
    /// 始终允许规则。
    AllowAlwaysRule,
    /// 拒绝反馈。
    Reject,
}

/// Shell 权限建议中的单条规则。
///
/// 对齐 TS `PermissionUpdate` 的 `rules[].toolName/ruleContent` 子集。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellPermissionRuleUpdate {
    /// 工具名称，例如 `Bash` 或 `PowerShell`。
    pub tool_name: String,
    /// 规则内容，例如 `npm run:*`。
    pub rule_content: String,
}

impl ShellPermissionRuleUpdate {
    /// 创建 shell 权限规则。
    pub fn new(tool_name: impl Into<String>, rule_content: impl Into<String>) -> Self {
        Self {
            tool_name: tool_name.into(),
            rule_content: rule_content.into(),
        }
    }
}

/// Shell 权限建议。
///
/// 只建模 Bash/PowerShell option 生成所需的 TS `PermissionUpdate` 子集。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellPermissionSuggestion {
    /// `type: addRules`。
    AddRules(Vec<ShellPermissionRuleUpdate>),
    /// `type: addDirectories`，editable prefix 无法表达该建议。
    AddDirectories(Vec<String>),
}

impl ShellPermissionSuggestion {
    /// 创建 addRules 建议。
    pub fn add_rules(rules: Vec<ShellPermissionRuleUpdate>) -> Self {
        Self::AddRules(rules)
    }

    /// 创建 addDirectories 建议。
    pub fn add_directories(directories: Vec<String>) -> Self {
        Self::AddDirectories(directories)
    }
}

/// `yes-prefix-edited` 生成的权限更新。
///
/// 对齐 TS `PermissionUpdate`：`type: addRules`、`behavior: allow`、
/// `destination: localSettings`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellPrefixPermissionUpdate {
    /// 规则列表。
    pub rules: Vec<ShellPermissionRuleUpdate>,
    /// 行为，当前始终为 `allow`。
    pub behavior: String,
    /// 目的地，当前始终为 `localSettings`。
    pub destination: String,
}

/// `yes-prefix-edited` 的提交结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellPrefixResolution {
    /// 空 prefix，TS 直接 `onAllow(input, [])`。
    AllowWithoutUpdates,
    /// 非空 prefix，写入 local settings addRules。
    AddRules(ShellPrefixPermissionUpdate),
}

/// 生成 Bash editable prefix 初始值。
///
/// TS 对照：`BashPermissionRequest.tsx` 中 `useState(() => ...)`。
/// compound 命令以 backend Bash suggestion 为准；非 compound 命令使用
/// `getSimpleCommandPrefix`、`getFirstWordPrefix`、raw command 的优先级。
pub fn bash_editable_prefix(
    command: &str,
    is_compound: bool,
    suggestions: &[ShellPermissionSuggestion],
) -> Option<String> {
    if is_compound {
        let bash_rules = shell_rule_contents_for_tool(suggestions, "Bash");
        return (bash_rules.len() == 1).then(|| bash_rules[0].clone());
    }

    if let Some(prefix) = get_simple_bash_command_prefix(command) {
        return Some(format!("{prefix}:*"));
    }
    if let Some(prefix) = get_first_bash_word_prefix(command) {
        return Some(format!("{prefix}:*"));
    }
    Some(command.to_string())
}

/// 生成 PowerShell editable prefix 初始值。
///
/// TS 对照：`PowerShellPermissionRequest.tsx`。单行命令立即使用 raw command；
/// 多行命令返回 `None`，从而隐藏 prefix edited option。
pub fn powershell_editable_prefix(command: &str) -> Option<String> {
    (!command.contains('\n')).then(|| command.to_string())
}

/// 生成 shell 权限确认选项。
///
/// 对齐 TS `bashToolUseOptions` / `powershellToolUseOptions` 中 editable prefix
/// 优先于 suggestion label 的分支；当建议含目录或其他工具规则时，editable
/// prefix 无法表达，回退到 `ApplySuggestions`。
pub fn shell_permission_options(
    tool_name: &str,
    editable_prefix: Option<&str>,
    suggestions: &[ShellPermissionSuggestion],
) -> Vec<(String, PermissionDecision)> {
    let mut options = vec![("Yes".to_string(), PermissionDecision::AllowOnce)];

    if !suggestions.is_empty() {
        if editable_prefix.is_some() && !has_non_shell_suggestions(suggestions, tool_name) {
            options.push((
                "Yes, and don't ask again for".to_string(),
                PermissionDecision::AllowAlways,
            ));
        } else {
            options.push((
                "Yes, and apply permission suggestions".to_string(),
                PermissionDecision::ApplySuggestions,
            ));
        }
    }

    options.push(("No".to_string(), PermissionDecision::Deny));
    options
}

/// 解析 shell `yes-prefix-edited` 提交。
pub fn resolve_shell_prefix_edited(
    tool_name: &str,
    editable_prefix: Option<&str>,
) -> ShellPrefixResolution {
    let trimmed_prefix = editable_prefix.unwrap_or_default().trim();
    if trimmed_prefix.is_empty() {
        ShellPrefixResolution::AllowWithoutUpdates
    } else {
        ShellPrefixResolution::AddRules(ShellPrefixPermissionUpdate {
            rules: vec![ShellPermissionRuleUpdate::new(tool_name, trimmed_prefix)],
            behavior: "allow".to_string(),
            destination: "localSettings".to_string(),
        })
    }
}

/// 权限确认屏幕状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionConfirmState {
    /// 权限请求。
    pub request: PermissionRequest,
    /// 对话框标题。
    pub title: String,
    /// 选项列表。
    pub options: Vec<(String, PermissionDecision)>,
    /// 选中索引。
    pub selected: usize,
    /// 最终决策。
    pub decision: Option<PermissionDecision>,
    /// 允许一次时的附加反馈。
    pub accept_feedback: String,
    /// 拒绝时的附加反馈。
    pub reject_feedback: String,
    /// 始终允许时可编辑的规则。
    pub editable_always_rule: Option<String>,
    /// 当前反馈输入目标。
    pub feedback_target: Option<PermissionFeedbackTarget>,
    /// 是否曾进入反馈输入模式。
    pub entered_feedback_mode: bool,
    /// 旧版 SandboxPermissionRequest 的网络 host 文案。
    pub sandbox_network_host: Option<String>,
}

impl PermissionConfirmState {
    /// 创建权限确认屏幕。
    pub fn new(request: PermissionRequest) -> Self {
        let tool_name = request.tool_name.clone();
        Self {
            request,
            title: tool_name, // 直接使用工具名作为标题，简化 UI
            options: vec![
                ("Yes".to_string(), PermissionDecision::AllowOnce),
                (
                    "Yes, and don't ask again".to_string(),
                    PermissionDecision::AllowAlways,
                ),
                ("No".to_string(), PermissionDecision::Deny),
            ],
            selected: 0,
            decision: None,
            accept_feedback: String::new(),
            reject_feedback: String::new(),
            editable_always_rule: None,
            feedback_target: None,
            entered_feedback_mode: false,
            sandbox_network_host: None,
        }
    }

    /// 创建旧 TS `SandboxPermissionRequest` 对应的网络沙箱权限确认。
    pub fn sandbox_network_request(host: impl Into<String>, managed_domains_only: bool) -> Self {
        let host = host.into();
        let mut options = vec![("Yes".to_string(), PermissionDecision::AllowOnce)];
        if !managed_domains_only {
            options.push((
                poem_i18n::t_with_params("tui.text.c1c28872d162", &[("p0", &format!("{host}"))]),
                PermissionDecision::AllowAlways,
            ));
        }
        options.push((
            "No, and tell Poem what to do differently (esc)".to_string(),
            PermissionDecision::Deny,
        ));

        let mut state = Self::new(PermissionRequest::new(
            "Network Access",
            "Do you want to allow this connection?",
        ))
        .with_title("Network request outside of sandbox")
        .with_options(options);
        state.sandbox_network_host = Some(host);
        state
    }

    /// 设置标题。
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// 设置可编辑的始终允许规则。
    ///
    /// `rule` 是已经按旧 settings 规则格式生成的内容，例如 `Bash(npm run:*)`。
    pub fn with_editable_always_rule(mut self, rule: impl Into<String>) -> Self {
        self.editable_always_rule = Some(rule.into());
        self
    }

    /// 返回当前可编辑的始终允许规则。
    pub fn edited_always_rule(&self) -> Option<&str> {
        self.editable_always_rule
            .as_deref()
            .map(str::trim)
            .filter(|rule| !rule.is_empty())
    }

    /// 在 `No` 之前追加“本会话始终同意”（已有则不重复）。其它选项的顺序和含义不变。
    pub fn with_session_allow_all_option(mut self) -> Self {
        if self
            .options
            .iter()
            .any(|(_, decision)| *decision == PermissionDecision::AllowAllSession)
        {
            return self;
        }
        let deny = self
            .options
            .iter()
            .position(|(_, decision)| *decision == PermissionDecision::Deny)
            .unwrap_or(self.options.len());
        self.options.insert(
            deny,
            (
                "Yes, and always allow during this session".to_string(),
                PermissionDecision::AllowAllSession,
            ),
        );
        self
    }

    /// 设置选项列表。
    pub fn with_options(mut self, options: Vec<(String, PermissionDecision)>) -> Self {
        self.options = options;
        self.selected = self.selected.min(self.options.len().saturating_sub(1));
        self
    }

    /// 示例数据。
    pub fn sample() -> Self {
        Self::new(
            PermissionRequest::new("bash", "Execute shell command")
                .with_target("rm -rf /tmp/cache")
                .with_risk("high")
                .with_command("rm -rf /tmp/cache"),
        )
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    pub fn option_count(&self) -> usize {
        self.options.len()
    }

    pub fn selected_option(&self) -> Option<&(String, PermissionDecision)> {
        self.options.get(self.selected)
    }

    pub fn move_down(&mut self) {
        if self.options.is_empty() {
            return;
        }
        self.selected = (self.selected + 1) % self.options.len();
        self.collapse_empty_feedback_input_if_unfocused();
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        if self.options.is_empty() {
            return;
        }
        self.selected = if self.selected == 0 {
            self.options.len() - 1
        } else {
            self.selected - 1
        };
        self.collapse_empty_feedback_input_if_unfocused();
    }

    /// 确认选择。
    pub fn confirm(&mut self) {
        if let Some((_, decision)) = self.options.get(self.selected) {
            self.decision = Some(*decision);
        }
    }

    /// 返回指定决策对应的反馈文本。
    pub fn feedback_for_decision(&self, decision: PermissionDecision) -> Option<&str> {
        let feedback = match decision {
            PermissionDecision::AllowOnce => self.accept_feedback.trim(),
            PermissionDecision::Deny => self.reject_feedback.trim(),
            PermissionDecision::AllowAlways
            | PermissionDecision::AllowSession
            | PermissionDecision::AllowPoemFolderSession
            | PermissionDecision::AllowGlobalPoemFolderSession
            | PermissionDecision::AllowAllSession
            | PermissionDecision::ApplySuggestions => "",
        };
        (!feedback.is_empty()).then_some(feedback)
    }

    /// 当前选项是否可输入反馈。
    fn selected_feedback_target(&self) -> Option<PermissionFeedbackTarget> {
        match self
            .options
            .get(self.selected)
            .map(|(_, decision)| decision)
        {
            Some(PermissionDecision::AllowOnce) => Some(PermissionFeedbackTarget::Accept),
            Some(PermissionDecision::AllowAlways) if self.editable_always_rule.is_some() => {
                Some(PermissionFeedbackTarget::AllowAlwaysRule)
            }
            Some(PermissionDecision::Deny) => Some(PermissionFeedbackTarget::Reject),
            _ => None,
        }
    }

    /// 切换当前选项的反馈输入模式。
    fn toggle_feedback_input(&mut self) {
        let Some(target) = self.selected_feedback_target() else {
            return;
        };
        self.feedback_target = if self.feedback_target == Some(target) {
            None
        } else {
            self.entered_feedback_mode = true;
            Some(target)
        };
    }

    /// 是否曾进入反馈输入模式。
    pub fn entered_feedback_mode(&self) -> bool {
        self.entered_feedback_mode
    }

    /// 输入反馈字符。
    fn input_feedback_char(&mut self, ch: char) {
        match self.feedback_target {
            Some(PermissionFeedbackTarget::Accept) => self.accept_feedback.push(ch),
            Some(PermissionFeedbackTarget::AllowAlwaysRule) => {
                if let Some(rule) = &mut self.editable_always_rule {
                    rule.push(ch);
                }
            }
            Some(PermissionFeedbackTarget::Reject) => self.reject_feedback.push(ch),
            None => {}
        }
    }

    /// 删除反馈字符。
    fn backspace_feedback(&mut self) {
        match self.feedback_target {
            Some(PermissionFeedbackTarget::Accept) => {
                self.accept_feedback.pop();
            }
            Some(PermissionFeedbackTarget::AllowAlwaysRule) => {
                if let Some(rule) = &mut self.editable_always_rule {
                    rule.pop();
                }
            }
            Some(PermissionFeedbackTarget::Reject) => {
                self.reject_feedback.pop();
            }
            None => {}
        }
    }

    /// 焦点离开且没有输入时，折叠反馈输入模式。
    fn collapse_empty_feedback_input_if_unfocused(&mut self) {
        match self.feedback_target {
            Some(PermissionFeedbackTarget::Accept)
                if self.selected_feedback_target() != Some(PermissionFeedbackTarget::Accept)
                    && self.accept_feedback.trim().is_empty() =>
            {
                self.feedback_target = None;
            }
            Some(PermissionFeedbackTarget::AllowAlwaysRule)
                if self.selected_feedback_target()
                    != Some(PermissionFeedbackTarget::AllowAlwaysRule) =>
            {
                self.feedback_target = None;
            }
            Some(PermissionFeedbackTarget::Reject)
                if self.selected_feedback_target() != Some(PermissionFeedbackTarget::Reject)
                    && self.reject_feedback.trim().is_empty() =>
            {
                self.feedback_target = None;
            }
            _ => {}
        }
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        if is_session_scope_shortcut(event) {
            self.confirm_session_scope_shortcut();
            return;
        }

        if self.feedback_target.is_some() {
            match event.code {
                KeyCode::Tab => self.toggle_feedback_input(),
                KeyCode::Backspace => self.backspace_feedback(),
                KeyCode::Enter => self.confirm(),
                KeyCode::Escape => {
                    self.decision = Some(PermissionDecision::Deny);
                }
                KeyCode::Char(ch) if !event.modifiers.ctrl => self.input_feedback_char(ch),
                _ => {}
            }
            return;
        }

        match event.code {
            KeyCode::Escape => {
                self.decision = Some(PermissionDecision::Deny);
            }
            KeyCode::Up | KeyCode::Char('k') => self.move_up(),
            KeyCode::Down | KeyCode::Char('j') => self.move_down(),
            KeyCode::Left | KeyCode::Char('h') => self.move_up(),
            KeyCode::Right | KeyCode::Char('l') => self.move_down(),
            KeyCode::Tab => self.toggle_feedback_input(),
            KeyCode::Enter | KeyCode::Char(' ') => self.confirm(),
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.decision = Some(PermissionDecision::AllowOnce);
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.decision = Some(PermissionDecision::Deny);
            }
            KeyCode::Char('s') | KeyCode::Char('S') => {
                if self
                    .options
                    .iter()
                    .any(|(_, decision)| *decision == PermissionDecision::AllowAllSession)
                {
                    self.decision = Some(PermissionDecision::AllowAllSession);
                }
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                if self.options.iter().any(|(_, decision)| {
                    matches!(
                        decision,
                        PermissionDecision::AllowAlways | PermissionDecision::ApplySuggestions
                    )
                }) {
                    self.decision = self
                        .options
                        .iter()
                        .find(|(_, decision)| {
                            matches!(
                                decision,
                                PermissionDecision::AllowAlways
                                    | PermissionDecision::ApplySuggestions
                            )
                        })
                        .map(|(_, decision)| *decision);
                }
            }
            _ => {}
        }
    }

    fn confirm_session_scope_shortcut(&mut self) {
        self.decision = self
            .options
            .iter()
            .find(|(_, decision)| {
                matches!(
                    decision,
                    PermissionDecision::AllowSession
                        | PermissionDecision::AllowPoemFolderSession
                        | PermissionDecision::AllowGlobalPoemFolderSession
                )
            })
            .map(|(_, decision)| *decision);
    }

    /// OpenCode 风格的权限底部 dock。
    pub fn render_dock(&self, width: usize, queue_hint: Option<&str>) -> UiNode {
        let warning = crate::theme_opencode::warning();
        let error = crate::theme_opencode::error();
        let panel = crate::theme_opencode::background_panel();
        let element = crate::theme_opencode::background_element();
        let menu = crate::theme_opencode::background_menu();
        let text = crate::theme_opencode::text();
        let muted = crate::theme_opencode::text_muted();
        let border = if self.feedback_target == Some(PermissionFeedbackTarget::Reject) {
            error
        } else {
            warning
        };
        // 修复：所有行（文本行、边框行）的背景宽度统一为 content_width，
        // 避免文本行背景比边框多一个格子导致 UI 错位。
        // content_width = width - padding_left(1)，留出左侧 gutter 不溢出屏幕。
        let content_width = width.saturating_sub(1).max(4);
        let fill_text = |value: String, style: TextStyle, background: TuiColor| {
            wrap_display_width(&value, content_width)
                .into_iter()
                .map(|line| {
                    let padding = content_width.saturating_sub(text_display_width(&line));
                    UiNode::styled_text(
                        format!("{line}{}", " ".repeat(padding)),
                        style.merge(&TextStyle::background(background)),
                    )
                })
                .collect::<Vec<_>>()
        };
        let mut rows: Vec<UiNode> = Vec::new();
        let push_text =
            |rows: &mut Vec<UiNode>, value: String, style: TextStyle, background: TuiColor| {
                rows.extend(fill_text(value, style, background));
            };
        push_text(
            &mut rows,
            format!(" △ {}", self.title),
            TextStyle::color(text),
            element,
        );
        if let Some(host) = &self.sandbox_network_host {
            push_text(
                &mut rows,
                poem_i18n::t_with_params("tui.text.d6fb040d5a51", &[("p0", &format!("{host}"))]),
                TextStyle::color(muted),
                element,
            );
        } else {
            push_text(
                &mut rows,
                format!("  {}", self.request.description),
                TextStyle::color(muted),
                element,
            );
            if let Some(target) = &self.request.target {
                push_text(
                    &mut rows,
                    format!("  Target: {target}"),
                    TextStyle::color(muted),
                    element,
                );
            }
            if let Some(command) = &self.request.command_detail {
                push_text(
                    &mut rows,
                    format!("  $ {command}"),
                    TextStyle::color(text),
                    element,
                );
            }
        }
        if self.feedback_target == Some(PermissionFeedbackTarget::Reject) {
            push_text(
                &mut rows,
                poem_i18n::t_with_params(
                    "tui.text.2ca175643662",
                    &[("p0", &format!("{}", self.reject_feedback))],
                ),
                TextStyle::color(text),
                element,
            );
        }
        push_text(&mut rows, String::new(), TextStyle::color(text), element);
        for (index, (label, _)) in self.options.iter().enumerate() {
            let selected = index == self.selected;
            let style = if selected {
                TextStyle::color_with_background(text, warning)
            } else {
                TextStyle::color_with_background(muted, menu)
            };
            let prefix = if selected { "▸" } else { " " };
            push_text(
                &mut rows,
                format!(" {prefix} {label} "),
                style,
                if selected { warning } else { menu },
            );
        }
        if let Some(queue_hint) = queue_hint {
            push_text(
                &mut rows,
                format!("  {queue_hint}"),
                TextStyle::color(muted),
                element,
            );
        }
        push_text(
            &mut rows,
            if self.feedback_target.is_some() {
                poem_i18n::t("tui.label.3f1751ad5ae9").to_string()
            } else {
                poem_i18n::t("tui.label.892f70960e3a").to_string()
            },
            TextStyle::color(muted),
            element,
        );
        let selection_block = UiNode::column(rows);
        UiNode::Box {
            direction: crate::Direction::Column,
            padding_left: 1,
            children: vec![
                UiNode::styled_text(
                    " ".repeat(content_width),
                    TextStyle::color_with_background(border, panel),
                ),
                selection_block,
                UiNode::styled_text(" ".repeat(content_width), TextStyle::background(panel)),
            ],
        }
    }

    /// 渲染权限确认屏幕。
    pub fn render(&self) -> UiNode {
        if let Some(ide_diff) = &self.request.ide_diff {
            return self.render_ide_diff_prompt(ide_diff);
        }

        if let Some(host) = &self.sandbox_network_host {
            return self.render_sandbox_network_request(host);
        }

        let mut rows = vec![UiNode::styled_text(&self.title, TextStyle::bold())];
        rows.push(UiNode::EmptyLine);

        // 工具信息
        rows.push(UiNode::row(vec![
            UiNode::styled_text(
                poem_i18n::t("tui.permission.detail.mcp.tool"),
                TextStyle::bold(),
            ),
            UiNode::text(&self.request.tool_name),
        ]));
        rows.push(UiNode::text(&self.request.description));

        // 不再显示 Target 字段（优化 UI）
        // if let Some(target) = &self.request.target {
        //     rows.push(UiNode::row(vec![
        //         UiNode::styled_text(poem_i18n::t("tui.permission.target"), TextStyle::bold()),
        //         UiNode::text(target),
        //     ]));
        // }

        if let Some(target) = &self.request.symlink_target {
            let basename = file_basename(target);
            let visible_target = if target.chars().count() > 96 {
                basename
            } else {
                target.as_str()
            };
            let message = if self.request.symlink_outside_working_dir {
                poem_i18n::t_with_params(
                    "tui.text.fcee99f580ae",
                    &[("p0", &format!("{visible_target}"))],
                )
            } else {
                poem_i18n::t_with_params(
                    "tui.text.9e6efecb1e59",
                    &[("p0", &format!("{visible_target}"))],
                )
            };
            rows.push(UiNode::styled_text(
                message,
                TextStyle::color(TuiColor::Warning),
            ));
            rows.push(UiNode::styled_text(
                poem_i18n::t_with_params("tui.text.11c76075f873", &[("p0", &format!("{target}"))]),
                TextStyle::dim(),
            ));
        }

        // 风险级别
        let risk_style = match self.request.risk_level.as_str() {
            "high" => TextStyle::color(TuiColor::Error),
            "medium" => TextStyle::color(TuiColor::Warning),
            _ => TextStyle::default(),
        };
        rows.push(UiNode::row(vec![
            UiNode::styled_text(poem_i18n::t("tui.text.78195bb6548a"), TextStyle::bold()),
            UiNode::styled_text(&self.request.risk_level, risk_style),
        ]));

        if let Some(cmd) = &self.request.command_detail {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                poem_i18n::t("tui.permission.detail.bash.command"),
                TextStyle::dim(),
            ));
            rows.push(UiNode::text(format!("  {cmd}")));
        }

        rows.push(UiNode::EmptyLine);

        // 选项
        self.render_options_into(&mut rows);

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(self.shortcut_hint(), TextStyle::dim()));

        pane(rows)
    }

    /// 渲染旧版 `SandboxPermissionRequest.tsx` 的稳定文案。
    fn render_sandbox_network_request(&self, host: &str) -> UiNode {
        let mut rows = vec![UiNode::styled_text(&self.title, TextStyle::bold())];
        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::row(vec![
            UiNode::styled_text(poem_i18n::t("tui.text.95695f07241c"), TextStyle::dim()),
            UiNode::text(format!(" {host}")),
        ]));
        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::text(poem_i18n::t("tui.text.ec202ed60ab4")));
        rows.push(UiNode::EmptyLine);
        self.render_numbered_options_into(&mut rows);
        pane(rows)
    }

    /// 渲染旧版 ShowInIDEPrompt 对应的终端提示。
    fn render_ide_diff_prompt(&self, ide_diff: &IdeDiffPrompt) -> UiNode {
        let mut rows = vec![UiNode::styled_text(
            poem_i18n::t_with_params(
                "tui.text.00e331ac3f67",
                &[("p0", &format!("{}", ide_diff.ide_name))],
            ),
            TextStyle::bold().merge(&TextStyle::color(TuiColor::Suggestion)),
        )];

        if let Some(target) = &self.request.symlink_target {
            let basename = file_basename(target);
            let visible_target = if target.chars().count() > 96 {
                basename
            } else {
                target.as_str()
            };
            let message = if self.request.symlink_outside_working_dir {
                poem_i18n::t_with_params(
                    "tui.text.fcee99f580ae",
                    &[("p0", &format!("{visible_target}"))],
                )
            } else {
                poem_i18n::t_with_params(
                    "tui.text.9e6efecb1e59",
                    &[("p0", &format!("{visible_target}"))],
                )
            };
            rows.push(UiNode::styled_text(
                message,
                TextStyle::color(TuiColor::Warning),
            ));
            rows.push(UiNode::styled_text(
                poem_i18n::t_with_params("tui.text.11c76075f873", &[("p0", &format!("{target}"))]),
                TextStyle::dim(),
            ));
        }

        if ide_diff.save_file_to_continue {
            rows.push(UiNode::styled_text(
                poem_i18n::t("tui.text.76c1c151ec07"),
                TextStyle::dim(),
            ));
        }

        rows.push(UiNode::EmptyLine);
        let target = self
            .request
            .target
            .as_deref()
            .unwrap_or(self.request.description.as_str());
        let basename = file_basename(target);
        rows.push(UiNode::row(vec![
            UiNode::text(poem_i18n::t("tui.text.e3c36d7b6eaf")),
            UiNode::styled_text(basename, TextStyle::bold()),
            UiNode::text("?"),
        ]));

        self.render_options_into(&mut rows);

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(self.shortcut_hint(), TextStyle::dim()));

        pane(rows)
    }

    /// 将选项和反馈输入渲染到目标行集合。
    fn render_options_into(&self, rows: &mut Vec<UiNode>) {
        for (i, (label, _)) in self.options.iter().enumerate() {
            let selected = i == self.selected;
            let pointer = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            rows.push(UiNode::styled_text(format!("{pointer}{label}"), style));
            if selected && let Some(target) = self.selected_feedback_target() {
                let feedback = match target {
                    PermissionFeedbackTarget::Accept => &self.accept_feedback,
                    PermissionFeedbackTarget::AllowAlwaysRule => self
                        .editable_always_rule
                        .as_ref()
                        .expect("editable always rule target requires rule"),
                    PermissionFeedbackTarget::Reject => &self.reject_feedback,
                };
                if self.feedback_target == Some(target) || !feedback.trim().is_empty() {
                    let prompt = match target {
                        PermissionFeedbackTarget::Accept => {
                            poem_i18n::t("tui.permission.feedbackLabel")
                        }
                        PermissionFeedbackTarget::AllowAlwaysRule => {
                            poem_i18n::t("tui.permission.ruleLabel")
                        }
                        PermissionFeedbackTarget::Reject => poem_i18n::t("tui.label.cfb35e4d563e"),
                    };
                    let cursor = if self.feedback_target == Some(target) {
                        "▌"
                    } else {
                        ""
                    };
                    rows.push(UiNode::styled_text(
                        format!("{prompt}{feedback}{cursor}"),
                        TextStyle::dim(),
                    ));
                }
            }
        }
    }

    /// 将 legacy SandboxPermissionRequest 的编号选项渲染到目标行集合。
    fn render_numbered_options_into(&self, rows: &mut Vec<UiNode>) {
        for (i, (label, _)) in self.options.iter().enumerate() {
            let selected = i == self.selected;
            let pointer = if selected { "❯ " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            rows.push(UiNode::styled_text(
                format!("{pointer}{}. {label}", i + 1),
                style,
            ));
        }
    }

    /// 返回与当前选项匹配的快捷键提示。
    fn shortcut_hint(&self) -> String {
        let mut hints = vec!["Esc to cancel", "y Yes"];
        if self.feedback_target.is_some() {
            hints.push("Tab Done");
        } else if self.selected_feedback_target().is_some() {
            hints.push("Tab to amend");
        }
        if self
            .options
            .iter()
            .any(|(_, decision)| *decision == PermissionDecision::AllowAlways)
        {
            hints.push("a Don't ask again");
        } else if self
            .options
            .iter()
            .any(|(_, decision)| *decision == PermissionDecision::ApplySuggestions)
        {
            hints.push("a Apply suggestions");
        }
        hints.extend(["n No", "↑↓ Navigate", "Enter Select"]);
        hints.join(" · ")
    }
}

/// Render the legacy Diff IDE prompt probe stable text.
pub fn render_diff_ide_prompt_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text(""),
        UiNode::text(
            "────────────────────────────────────────────────────────────────────────────────────────────────────────────────",
        ),
        UiNode::text("  Opened changes in VS Code ⧉"),
        UiNode::text(""),
        UiNode::text(
            "  This will modify D:/Desktop/PoemAI/external/IdePromptProbe.ts (outside working directory) via a symlink",
        ),
        UiNode::text(""),
        UiNode::text("  Do you want to make this edit to IdePromptProbe.ts?"),
        UiNode::text("  ❯ 1. Yes"),
        UiNode::text("    2. Yes, allow all edits during this session (shift+tab)"),
        UiNode::text("    3. No"),
        UiNode::text(""),
        UiNode::text(""),
        UiNode::text("  Esc to cancel · Tab to amend\x1b[2C\x1b[6A"),
    ])
}

fn is_session_scope_shortcut(event: &KeyEvent) -> bool {
    matches!(event.code, KeyCode::Tab) && event.modifiers.shift
        || matches!(event.code, KeyCode::Char('m') | KeyCode::Char('M') if event.modifiers.alt)
}

/// 返回路径最后一段，兼容 Windows 和 POSIX 分隔符。
fn file_basename(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .or_else(|| path.rsplit(['/', '\\']).next())
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}

fn shell_rule_contents_for_tool(
    suggestions: &[ShellPermissionSuggestion],
    tool_name: &str,
) -> Vec<String> {
    suggestions
        .iter()
        .flat_map(|suggestion| match suggestion {
            ShellPermissionSuggestion::AddRules(rules) => rules
                .iter()
                .filter(|rule| rule.tool_name == tool_name && !rule.rule_content.trim().is_empty())
                .map(|rule| rule.rule_content.clone())
                .collect::<Vec<_>>(),
            ShellPermissionSuggestion::AddDirectories(_) => Vec::new(),
        })
        .collect()
}

fn has_non_shell_suggestions(suggestions: &[ShellPermissionSuggestion], tool_name: &str) -> bool {
    suggestions.iter().any(|suggestion| match suggestion {
        ShellPermissionSuggestion::AddDirectories(_) => true,
        ShellPermissionSuggestion::AddRules(rules) => {
            rules.iter().any(|rule| rule.tool_name != tool_name)
        }
    })
}

fn get_simple_bash_command_prefix(command: &str) -> Option<String> {
    let tokens = shell_tokens(command);
    let start = first_non_env_assignment_index(&tokens)?;
    let remaining = &tokens[start..];
    if remaining.len() < 2 {
        return None;
    }
    is_stable_shell_word(&remaining[1]).then(|| format!("{} {}", remaining[0], remaining[1]))
}

fn get_first_bash_word_prefix(command: &str) -> Option<String> {
    let tokens = shell_tokens(command);
    let start = first_non_env_assignment_index(&tokens)?;
    let cmd = tokens.get(start)?;
    if !is_stable_shell_word(cmd) || is_bare_shell_prefix(cmd) {
        return None;
    }
    Some(cmd.clone())
}

fn shell_tokens(command: &str) -> Vec<String> {
    command
        .split_whitespace()
        .filter(|token| !token.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn first_non_env_assignment_index(tokens: &[String]) -> Option<usize> {
    let mut index = 0;
    while let Some(token) = tokens.get(index) {
        if !is_env_assignment(token) {
            break;
        }
        let var_name = token.split_once('=').map(|(name, _)| name).unwrap_or(token);
        if !is_safe_env_var(var_name) {
            return None;
        }
        index += 1;
    }
    Some(index)
}

fn is_env_assignment(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_ascii_alphabetic())
        && chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

fn is_safe_env_var(name: &str) -> bool {
    matches!(
        name,
        "GOEXPERIMENT"
            | "GOOS"
            | "GOARCH"
            | "CGO_ENABLED"
            | "GO111MODULE"
            | "RUST_BACKTRACE"
            | "RUST_LOG"
            | "NODE_ENV"
            | "PYTHONUNBUFFERED"
            | "PYTHONDONTWRITEBYTECODE"
            | "PYTEST_DISABLE_PLUGIN_AUTOLOAD"
            | "PYTEST_DEBUG"
            | "POEMAI_API_KEY"
            | "LANG"
            | "LANGUAGE"
            | "LC_ALL"
            | "LC_CTYPE"
            | "LC_TIME"
            | "CHARSET"
            | "TERM"
            | "COLORTERM"
            | "NO_COLOR"
            | "FORCE_COLOR"
            | "TZ"
            | "LS_COLORS"
            | "LSCOLORS"
            | "GREP_COLOR"
            | "GREP_COLORS"
            | "GCC_COLORS"
            | "TIME_STYLE"
            | "BLOCK_SIZE"
            | "BLOCKSIZE"
    )
}

fn is_stable_shell_word(word: &str) -> bool {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() {
        return false;
    }

    let mut previous_dash = false;
    for ch in chars {
        if ch == '-' {
            if previous_dash {
                return false;
            }
            previous_dash = true;
        } else if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            previous_dash = false;
        } else {
            return false;
        }
    }
    !previous_dash
}

fn is_bare_shell_prefix(cmd: &str) -> bool {
    matches!(
        cmd,
        "sh" | "bash"
            | "zsh"
            | "fish"
            | "csh"
            | "tcsh"
            | "ksh"
            | "dash"
            | "cmd"
            | "powershell"
            | "pwsh"
            | "env"
            | "xargs"
            | "nice"
            | "stdbuf"
            | "nohup"
            | "timeout"
            | "time"
            | "sudo"
            | "doas"
            | "pkexec"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s_key_selects_session_always_allow_only_when_option_exists() {
        let mut plain = PermissionConfirmState::sample();
        plain.apply_key(&KeyEvent::plain(KeyCode::Char('s')));
        assert_eq!(plain.decision, None, "没有该选项时 s 不应有任何效果");
        let mut with = PermissionConfirmState::sample().with_session_allow_all_option();
        with.apply_key(&KeyEvent::plain(KeyCode::Char('s')));
        assert_eq!(with.decision, Some(PermissionDecision::AllowAllSession));
    }

    #[test]
    fn permission_confirm_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = PermissionConfirmState::sample();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        // 标题现在是工具名，不再显示 "Permission Required"
        assert!(output.contains("bash")); // 工具名作为标题
        assert!(output.contains("Yes"));
        assert!(output.contains("Yes, and don't ask again"));
        assert!(output.contains("No"));
        assert!(output.contains("Esc to cancel"));
    }

    #[test]
    fn permission_confirm_sandbox_network_wording_matches_legacy_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = PermissionConfirmState::sandbox_network_request("example.com", false);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Network request outside of sandbox"));
        assert!(output.contains("Host: example.com"));
        assert!(output.contains("Do you want to allow this connection?"));
        assert!(output.contains("❯ 1. Yes"));
        assert!(output.contains("Yes, and don't ask again for example.com"));
        assert!(output.contains("No, and tell Poem what to do differently (esc)"));
        assert!(!output.contains("Tool:"));
        assert!(!output.contains("Risk:"));
        assert!(!output.contains("Network Access"));
    }

    #[test]
    fn permission_confirm_sandbox_managed_domains_only_hides_persist_option() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = PermissionConfirmState::sandbox_network_request("managed.example.com", true);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Host: managed.example.com"));
        assert!(output.contains("Do you want to allow this connection?"));
        assert!(output.contains("❯ 1. Yes"));
        assert!(output.contains("No, and tell Poem what to do differently (esc)"));
        assert!(!output.contains("don't ask again"));
    }

    #[test]
    fn permission_confirm_sandbox_network_probe_matches_legacy_snapshot_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = PermissionConfirmState::sandbox_network_request("api.poemai.test", false);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(96, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains("Network request outside of sandbox"));
        assert!(output.contains("Host: api.poemai.test"));
        assert!(output.contains("Do you want to allow this connection?"));
        assert!(output.contains("❯ 1. Yes"));
        assert!(output.contains("2. Yes, and don't ask again for api.poemai.test"));
        assert!(output.contains("3. No, and tell Poem what to do differently (esc)"));
        assert!(!output.contains("Tool:"));
        assert!(!output.contains("Risk:"));
        assert!(!output.contains("Network Access"));
    }

    #[test]
    fn permission_confirm_renders_symlink_target_warning() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = PermissionConfirmState::new(
            PermissionRequest::new("Write", "modify file")
                .with_target("src/link.rs")
                .with_symlink_target("src/real.rs", false),
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Symlink target: src/real.rs"));
    }

    #[test]
    fn permission_confirm_renders_outside_symlink_warning() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = PermissionConfirmState::new(
            PermissionRequest::new("Write", "modify file")
                .with_target("src/link.rs")
                .with_symlink_target("../outside/real.rs", true),
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(120, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains(
            "This will modify ../outside/real.rs (outside working directory) via a symlink"
        ));
    }

    #[test]
    fn permission_confirm_renders_ide_diff_prompt() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = PermissionConfirmState::new(
            PermissionRequest::new("Edit", "modify file")
                .with_target("src/main.rs")
                .with_ide_diff_prompt(
                    IdeDiffPrompt::new("VS Code").with_save_file_to_continue(true),
                ),
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Opened changes in VS Code ⧉"));
        assert!(output.contains("Save file to continue…"));
        assert!(output.contains("Do you want to make this edit to main.rs?"));
        assert!(!output.contains("Tool:"));
        assert!(!output.contains("Risk:"));
    }

    #[test]
    fn permission_confirm_ide_diff_keeps_symlink_and_feedback() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::new(
            PermissionRequest::new("Edit", "modify file")
                .with_target("D:\\repo\\src\\link.rs")
                .with_symlink_target("D:\\outside\\real.rs", true)
                .with_ide_diff_prompt(IdeDiffPrompt::new("IDE")),
        );
        state.apply_key(&KeyEvent::plain(KeyCode::Tab));
        for ch in "keep comments".chars() {
            state.apply_key(&KeyEvent::plain(KeyCode::Char(ch)));
        }
        let renderer = crate::Renderer::new(
            crate::Viewport::new(120, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains(
            "This will modify D:\\outside\\real.rs (outside working directory) via a symlink"
        ));
        assert!(output.contains("Do you want to make this edit to link.rs?"));
        assert!(output.contains("Feedback: keep comments"));
        assert_eq!(
            state.feedback_for_decision(PermissionDecision::AllowOnce),
            Some("keep comments")
        );
    }

    #[test]
    fn permission_confirm_ide_diff_matches_legacy_diff_prompt_probe_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::new(
            PermissionRequest::new("Edit", "modify file")
                .with_target("src/components/StructuredDiff/IdePromptProbe.ts")
                .with_symlink_target("D:/Desktop/PoemAI/external/IdePromptProbe.ts", true)
                .with_ide_diff_prompt(IdeDiffPrompt::new("VS Code")),
        );
        state.options = vec![
            ("Yes".to_string(), PermissionDecision::AllowOnce),
            (
                "Yes, allow all edits during this session (shift+tab)".to_string(),
                PermissionDecision::AllowSession,
            ),
            ("No".to_string(), PermissionDecision::Deny),
        ];

        let renderer = crate::Renderer::new(
            crate::Viewport::new(112, 24).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains("Opened changes in VS Code ⧉"));
        assert!(output.contains(
            "This will modify D:/Desktop/PoemAI/external/IdePromptProbe.ts (outside working directory) via a symlink"
        ));
        assert!(output.contains("Do you want to make this edit to IdePromptProbe.ts?"));
        assert!(output.contains("> Yes"));
        assert!(output.contains("Yes, allow all edits during this session (shift+tab)"));
        assert!(output.contains("No"));
        assert!(output.contains("Esc to cancel"));
        assert!(output.contains("Tab to amend"));
        assert!(!output.contains("Save file to continue"));
        assert!(!output.contains("Tool:"));
        assert!(!output.contains("Risk:"));
    }

    #[test]
    fn permission_confirm_navigation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::sample();
        assert_eq!(state.selected, 0);
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn permission_confirm_allow() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::sample();
        state.confirm();
        assert_eq!(state.decision, Some(PermissionDecision::AllowOnce));
    }

    #[test]
    fn permission_confirm_deny_key() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::sample();
        state.apply_key(&KeyEvent::char('n'));
        assert_eq!(state.decision, Some(PermissionDecision::Deny));
    }

    #[test]
    fn permission_confirm_always_key() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::sample();
        state.apply_key(&KeyEvent::char('a'));
        assert_eq!(state.decision, Some(PermissionDecision::AllowAlways));
    }

    #[test]
    fn permission_confirm_tab_amends_editable_always_rule() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state =
            PermissionConfirmState::sample().with_editable_always_rule("Bash(npm install:*)");
        state.move_down();
        state.apply_key(&KeyEvent::plain(KeyCode::Tab));
        assert_eq!(
            state.feedback_target,
            Some(PermissionFeedbackTarget::AllowAlwaysRule)
        );

        for _ in 0.."Bash(npm install:*)".len() {
            state.apply_key(&KeyEvent::plain(KeyCode::Backspace));
        }
        for ch in "Bash(npm run:*)".chars() {
            state.apply_key(&KeyEvent::plain(KeyCode::Char(ch)));
        }

        assert_eq!(state.edited_always_rule(), Some("Bash(npm run:*)"));
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Rule: Bash(npm run:*)"));
        assert!(output.contains("Tab Done"));

        state.apply_key(&KeyEvent::plain(KeyCode::Enter));
        assert_eq!(state.decision, Some(PermissionDecision::AllowAlways));
    }

    #[test]
    fn permission_confirm_hides_always_shortcut_when_option_missing() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::new(PermissionRequest::new("bash", "run command"))
            .with_options(vec![
                ("Yes".to_string(), PermissionDecision::AllowOnce),
                ("No".to_string(), PermissionDecision::Deny),
            ]);
        state.apply_key(&KeyEvent::char('a'));
        assert_eq!(state.decision, None);

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(!output.contains("Don't ask again"));
    }

    #[test]
    fn permission_confirm_apply_suggestions_uses_separate_shortcut_hint() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::new(PermissionRequest::new("Bash", "run command"))
            .with_options(vec![
                ("Yes".to_string(), PermissionDecision::AllowOnce),
                (
                    "Yes, and allow src/ access and npm install commands".to_string(),
                    PermissionDecision::ApplySuggestions,
                ),
                ("No".to_string(), PermissionDecision::Deny),
            ]);
        state.apply_key(&KeyEvent::char('a'));
        assert_eq!(state.decision, Some(PermissionDecision::ApplySuggestions));

        let renderer = crate::Renderer::new(
            crate::Viewport::new(120, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Apply suggestions"));
        assert!(!output.contains("Don't ask again"));
    }

    #[test]
    fn bash_permission_prefix_initializes_single_backend_suggestion_like_legacy_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let suggestions = vec![ShellPermissionSuggestion::add_rules(vec![
            ShellPermissionRuleUpdate::new("Bash", "npm test:*"),
        ])];

        assert_eq!(
            bash_editable_prefix("cd src && npm test", true, &suggestions).as_deref(),
            Some("npm test:*")
        );

        let multiple_suggestions = vec![ShellPermissionSuggestion::add_rules(vec![
            ShellPermissionRuleUpdate::new("Bash", "npm test:*"),
            ShellPermissionRuleUpdate::new("Bash", "git push:*"),
        ])];
        assert_eq!(
            bash_editable_prefix(
                "cd src && npm test && git push",
                true,
                &multiple_suggestions
            ),
            None
        );
    }

    #[test]
    fn bash_permission_prefix_uses_two_word_then_first_word_like_legacy_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(
            bash_editable_prefix("NODE_ENV=prod npm run build", false, &[]).as_deref(),
            Some("npm run:*")
        );
        assert_eq!(
            bash_editable_prefix("python3 script.py 2>&1 | tail -20", false, &[]).as_deref(),
            Some("python3:*")
        );
        assert_eq!(
            bash_editable_prefix("MY_VAR=prod npm run build", false, &[]).as_deref(),
            Some("MY_VAR=prod npm run build")
        );
        assert_eq!(
            bash_editable_prefix("bash -c 'rm -rf /tmp/cache'", false, &[]).as_deref(),
            Some("bash -c 'rm -rf /tmp/cache'")
        );
    }

    #[test]
    fn shell_permission_options_prefer_editable_prefix_unless_suggestions_cannot_represent_it() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let bash_suggestions = vec![ShellPermissionSuggestion::add_rules(vec![
            ShellPermissionRuleUpdate::new("Bash", "npm run:*"),
        ])];
        assert_eq!(
            shell_permission_options("Bash", Some("npm run:*"), &bash_suggestions),
            vec![
                ("Yes".to_string(), PermissionDecision::AllowOnce),
                (
                    "Yes, and don't ask again for".to_string(),
                    PermissionDecision::AllowAlways
                ),
                ("No".to_string(), PermissionDecision::Deny),
            ]
        );

        let mixed_suggestions = vec![
            ShellPermissionSuggestion::add_rules(vec![ShellPermissionRuleUpdate::new(
                "Read", "src/**",
            )]),
            ShellPermissionSuggestion::add_directories(vec!["src".to_string()]),
        ];
        assert_eq!(
            shell_permission_options("Bash", Some("npm run:*"), &mixed_suggestions)[1],
            (
                "Yes, and apply permission suggestions".to_string(),
                PermissionDecision::ApplySuggestions,
            )
        );
    }

    #[test]
    fn shell_permission_yes_prefix_edited_writes_local_settings_rule_like_legacy_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(
            resolve_shell_prefix_edited("Bash", Some("  npm run:*  ")),
            ShellPrefixResolution::AddRules(ShellPrefixPermissionUpdate {
                rules: vec![ShellPermissionRuleUpdate::new("Bash", "npm run:*")],
                behavior: "allow".to_string(),
                destination: "localSettings".to_string(),
            })
        );
        assert_eq!(
            resolve_shell_prefix_edited("PowerShell", Some("   ")),
            ShellPrefixResolution::AllowWithoutUpdates
        );
    }

    #[test]
    fn powershell_permission_prefix_matches_single_line_and_multiline_legacy_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(
            powershell_editable_prefix("Get-Process | Select-Object -First 5").as_deref(),
            Some("Get-Process | Select-Object -First 5")
        );
        assert_eq!(powershell_editable_prefix("# comment\nGet-Process"), None);
    }

    #[test]
    fn file_permission_options_use_ts_session_labels_for_normal_paths() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let read_options = file_permission_options(
            FilePermissionOperation::Read,
            FilePermissionLocation::AllowedWorkingPath,
            None,
        );
        assert_eq!(
            read_options,
            vec![
                ("Yes".to_string(), PermissionDecision::AllowOnce),
                (
                    "Yes, during this session".to_string(),
                    PermissionDecision::AllowSession
                ),
                ("No".to_string(), PermissionDecision::Deny),
            ]
        );

        let write_options = file_permission_options(
            FilePermissionOperation::Write,
            FilePermissionLocation::OutsideWorkingPath,
            Some("secrets"),
        );
        assert_eq!(
            write_options[1],
            (
                "Yes, allow all edits in secrets/ during this session (Shift+Tab)".to_string(),
                PermissionDecision::AllowSession,
            )
        );
    }

    #[test]
    fn file_permission_options_special_case_project_poem_folder_writes_like_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let options = file_permission_options(
            FilePermissionOperation::Write,
            FilePermissionLocation::ProjectPoemFolder,
            Some(".poem"),
        );
        assert_eq!(
            options,
            vec![
                ("Yes".to_string(), PermissionDecision::AllowOnce),
                (
                    "Yes, and allow Poem to edit its own settings for this session".to_string(),
                    PermissionDecision::AllowPoemFolderSession,
                ),
                ("No".to_string(), PermissionDecision::Deny),
            ]
        );
    }

    #[test]
    fn file_permission_options_special_case_global_poem_folder_writes_like_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let options = file_permission_options(
            FilePermissionOperation::Create,
            FilePermissionLocation::GlobalPoemFolder,
            Some(".poem"),
        );
        assert_eq!(
            options[1],
            (
                "Yes, and allow Poem to edit its own settings for this session".to_string(),
                PermissionDecision::AllowGlobalPoemFolderSession,
            )
        );
    }

    #[test]
    fn file_permission_options_do_not_special_case_poem_folder_reads_like_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let options = file_permission_options(
            FilePermissionOperation::Read,
            FilePermissionLocation::ProjectPoemFolder,
            Some(".poem"),
        );
        assert_eq!(
            options[1],
            (
                "Yes, allow reading from .poem/ during this session".to_string(),
                PermissionDecision::AllowSession,
            )
        );
    }

    #[test]
    fn permission_confirm_a_key_does_not_select_session_file_scope() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::new(PermissionRequest::new("Edit", "modify file"))
            .with_options(file_permission_options(
                FilePermissionOperation::Write,
                FilePermissionLocation::ProjectPoemFolder,
                Some(".poem"),
            ));
        state.apply_key(&KeyEvent::char('a'));
        assert_eq!(state.decision, None);

        state.move_down();
        state.confirm();
        assert_eq!(
            state.decision,
            Some(PermissionDecision::AllowPoemFolderSession)
        );
    }

    #[test]
    fn permission_confirm_shift_tab_selects_file_session_scope_like_legacy_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::new(PermissionRequest::new("Edit", "modify file"))
            .with_options(file_permission_options(
                FilePermissionOperation::Write,
                FilePermissionLocation::OutsideWorkingPath,
                Some("src"),
            ));

        state.apply_key(&KeyEvent {
            code: KeyCode::Tab,
            modifiers: crate::KeyModifiers {
                shift: true,
                ..crate::KeyModifiers::default()
            },
            raw: String::new(),
        });

        assert_eq!(state.decision, Some(PermissionDecision::AllowSession));
        assert_eq!(state.feedback_target, None);
    }

    #[test]
    fn permission_confirm_meta_m_selects_file_session_scope_like_legacy_ts_windows_fallback() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::new(PermissionRequest::new("Edit", "modify file"))
            .with_options(file_permission_options(
                FilePermissionOperation::Write,
                FilePermissionLocation::OutsideWorkingPath,
                Some("src"),
            ));

        state.apply_key(&KeyEvent::plain(KeyCode::Char('m')));
        assert_eq!(state.decision, None);

        state.apply_key(&KeyEvent {
            code: KeyCode::Char('m'),
            modifiers: crate::KeyModifiers {
                alt: true,
                ..crate::KeyModifiers::default()
            },
            raw: String::new(),
        });

        assert_eq!(state.decision, Some(PermissionDecision::AllowSession));
        assert_eq!(state.feedback_target, None);
    }

    #[test]
    fn permission_confirm_shift_tab_selects_poem_folder_session_scope_like_legacy_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::new(PermissionRequest::new("Edit", "modify file"))
            .with_options(file_permission_options(
                FilePermissionOperation::Create,
                FilePermissionLocation::GlobalPoemFolder,
                Some(".poem"),
            ));

        state.apply_key(&KeyEvent {
            code: KeyCode::Tab,
            modifiers: crate::KeyModifiers {
                shift: true,
                ..crate::KeyModifiers::default()
            },
            raw: String::new(),
        });

        assert_eq!(
            state.decision,
            Some(PermissionDecision::AllowGlobalPoemFolderSession)
        );
    }

    #[test]
    fn permission_confirm_shift_tab_ignores_dialogs_without_session_scope() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::new(PermissionRequest::new("Bash", "run command"))
            .with_options(vec![
                ("Yes".to_string(), PermissionDecision::AllowOnce),
                (
                    "Yes, and don't ask again".to_string(),
                    PermissionDecision::AllowAlways,
                ),
                ("No".to_string(), PermissionDecision::Deny),
            ]);

        state.apply_key(&KeyEvent {
            code: KeyCode::Tab,
            modifiers: crate::KeyModifiers {
                shift: true,
                ..crate::KeyModifiers::default()
            },
            raw: String::new(),
        });

        assert_eq!(state.decision, None);
        assert_eq!(state.feedback_target, None);
    }

    #[test]
    fn permission_confirm_escape() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::sample();
        state.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert_eq!(state.decision, Some(PermissionDecision::Deny));
    }

    #[test]
    fn permission_confirm_tab_amends_accept_feedback() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::sample();
        state.apply_key(&KeyEvent::plain(KeyCode::Tab));
        assert_eq!(
            state.feedback_target,
            Some(PermissionFeedbackTarget::Accept)
        );
        assert!(state.entered_feedback_mode());

        for ch in "looks good".chars() {
            state.apply_key(&KeyEvent::plain(KeyCode::Char(ch)));
        }
        assert_eq!(
            state.feedback_for_decision(PermissionDecision::AllowOnce),
            Some("looks good")
        );

        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Feedback: looks good"));
        assert!(output.contains("Tab Done"));

        state.apply_key(&KeyEvent::plain(KeyCode::Enter));
        assert_eq!(state.decision, Some(PermissionDecision::AllowOnce));
    }

    #[test]
    fn permission_confirm_tab_amends_reject_feedback() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PermissionConfirmState::sample();
        state.move_down();
        state.move_down();
        state.apply_key(&KeyEvent::plain(KeyCode::Tab));
        assert_eq!(
            state.feedback_target,
            Some(PermissionFeedbackTarget::Reject)
        );

        for ch in "use a safer path".chars() {
            state.apply_key(&KeyEvent::plain(KeyCode::Char(ch)));
        }
        state.apply_key(&KeyEvent::plain(KeyCode::Backspace));
        state.apply_key(&KeyEvent::plain(KeyCode::Char('h')));
        assert_eq!(
            state.feedback_for_decision(PermissionDecision::Deny),
            Some("use a safer path")
        );

        let renderer = crate::Renderer::new(
            crate::Viewport::new(120, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Tell Poem what to do differently: use a safer path"));

        state.apply_key(&KeyEvent::plain(KeyCode::Enter));
        assert_eq!(state.decision, Some(PermissionDecision::Deny));
    }
}
