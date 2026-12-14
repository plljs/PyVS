use crate::{KeyCode, KeyEvent, SelectOption, TextStyle, TuiColor, TuiError, UiNode, select};
use poem_i18n::{I18nCatalog, Locale, get_language, t};
use std::time::Duration;

/// 权限类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionType {
    /// Bash 命令执行。
    Bash,
    /// 文件编辑。
    FileEdit,
    /// 文件写入。
    FileWrite,
    /// 文件读取。
    FileRead,
    /// Web Fetch。
    WebFetch,
    /// MCP 工具。
    McpTool,
    /// 通用工具。
    Generic,
}

impl PermissionType {
    /// 返回权限类型的默认英文显示名。
    pub fn display_name(self) -> &'static str {
        match self {
            PermissionType::Bash => "Bash command",
            PermissionType::FileEdit => "File edit",
            PermissionType::FileWrite => "File write",
            PermissionType::FileRead => "File read",
            PermissionType::WebFetch => "Web fetch",
            PermissionType::McpTool => "MCP tool",
            PermissionType::Generic => "Tool",
        }
    }

    /// 返回指定语言的界面显示名。
    pub fn display_name_for_locale(self, locale: Locale) -> String {
        let key = match self {
            PermissionType::Bash => "tui.permission.type.bash",
            PermissionType::FileEdit => "tui.permission.type.fileEdit",
            PermissionType::FileWrite => "tui.permission.type.fileWrite",
            PermissionType::FileRead => "tui.permission.type.fileRead",
            PermissionType::WebFetch => "tui.permission.type.webFetch",
            PermissionType::McpTool => "tui.permission.type.mcpTool",
            PermissionType::Generic => "tui.permission.type.generic",
        };
        I18nCatalog::builtin().t(locale, key)
    }
}

/// 权限决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    /// 允许。
    Allow,
    /// 拒绝。
    Deny,
    /// 每次询问。
    Ask,
    /// 允许当前会话。
    AllowSession,
}

impl PermissionDecision {
    /// 返回决策的默认英文文本。
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionDecision::Allow => "Allow",
            PermissionDecision::Deny => "Deny",
            PermissionDecision::Ask => "Ask each time",
            PermissionDecision::AllowSession => "Allow for this session",
        }
    }

    /// 返回指定语言的界面文本。
    pub fn as_str_for_locale(self, locale: Locale) -> String {
        let key = match self {
            PermissionDecision::Allow => "tui.permission.decision.allow",
            PermissionDecision::Deny => "tui.permission.decision.deny",
            PermissionDecision::Ask => "tui.permission.decision.ask",
            PermissionDecision::AllowSession => "tui.permission.decision.allowSession",
        };
        I18nCatalog::builtin().t(locale, key)
    }
}

/// 权限规则解释。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRuleExplanation {
    /// 规则名称。
    pub rule_name: String,
    /// 规则说明。
    pub explanation: String,
}

impl PermissionRuleExplanation {
    /// 创建规则解释。
    pub fn new(name: impl Into<String>, explanation: impl Into<String>) -> Self {
        Self {
            rule_name: name.into(),
            explanation: explanation.into(),
        }
    }
}

/// 权限请求详情。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRequestDetail {
    /// 权限类型。
    pub permission_type: PermissionType,
    /// 工具名称。
    pub tool_name: String,
    /// 动作描述。
    pub action: String,
    /// 详细说明。
    pub description: String,
    /// 目标（脱敏后）。
    pub target: String,
    /// 规则解释。
    pub rule_explanation: Option<PermissionRuleExplanation>,
    /// 风险级别（0-10）。
    pub risk_level: u8,
}

impl PermissionRequestDetail {
    /// 创建权限请求。
    pub fn new(
        permission_type: PermissionType,
        tool_name: impl Into<String>,
        action: impl Into<String>,
        description: impl Into<String>,
        target: impl Into<String>,
    ) -> Self {
        Self {
            permission_type,
            tool_name: tool_name.into(),
            action: action.into(),
            description: description.into(),
            target: target.into(),
            rule_explanation: None,
            risk_level: 0,
        }
    }

    /// 设置规则解释。
    pub fn with_rule(mut self, rule: PermissionRuleExplanation) -> Self {
        self.rule_explanation = Some(rule);
        self
    }

    /// 设置风险级别。
    pub fn with_risk_level(mut self, level: u8) -> Self {
        self.risk_level = level.min(10);
        self
    }
}

/// 权限对话框动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionDialogAction {
    /// 决策已做出。
    Decided(PermissionDecision),
    /// 取消。
    Cancelled,
    /// 按键被忽略。
    Ignored,
}

/// 权限对话框状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDialogStateV2 {
    /// 请求详情。
    pub request: PermissionRequestDetail,
    /// 当前选中索引。
    pub selected_index: usize,
    /// 可用决策。
    pub decisions: Vec<PermissionDecision>,
    /// 超时时间。
    pub timeout: Duration,
    /// 是否取消。
    pub cancelled: bool,
    /// 信任模式（显示额外选项）。
    pub show_trust_options: bool,
}

impl PermissionDialogStateV2 {
    /// 创建权限对话框。
    pub fn new(request: PermissionRequestDetail) -> Self {
        let decisions = vec![
            PermissionDecision::Allow,
            PermissionDecision::Deny,
            PermissionDecision::Ask,
        ];
        Self {
            request,
            selected_index: 2, // 默认选中 "Ask"
            decisions,
            timeout: Duration::from_secs(30),
            cancelled: false,
            show_trust_options: false,
        }
    }

    /// 启用信任选项。
    pub fn with_trust_options(mut self) -> Self {
        self.show_trust_options = true;
        if !self.decisions.contains(&PermissionDecision::AllowSession) {
            self.decisions.push(PermissionDecision::AllowSession);
        }
        self
    }

    /// 设置超时。
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// 确认当前选择。
    pub fn confirm(&self) -> Result<PermissionDecision, TuiError> {
        if self.cancelled {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.permissionDialogCancelled"),
            });
        }
        self.decisions
            .get(self.selected_index)
            .copied()
            .ok_or_else(|| TuiError::InvalidInput {
                reason: t("tui.error.selectedIndexOutOfRange"),
            })
    }

    /// 应用按键。
    pub fn apply_key(&mut self, event: &KeyEvent) -> PermissionDialogAction {
        if self.cancelled {
            return PermissionDialogAction::Cancelled;
        }
        match event.code {
            KeyCode::Escape => {
                self.cancelled = true;
                PermissionDialogAction::Cancelled
            }
            KeyCode::Up => {
                self.selected_index = self.selected_index.saturating_sub(1);
                PermissionDialogAction::Ignored
            }
            KeyCode::Down => {
                self.selected_index = (self.selected_index + 1).min(self.decisions.len() - 1);
                PermissionDialogAction::Ignored
            }
            KeyCode::Enter => {
                if let Some(decision) = self.decisions.get(self.selected_index) {
                    PermissionDialogAction::Decided(*decision)
                } else {
                    PermissionDialogAction::Ignored
                }
            }
            _ => PermissionDialogAction::Ignored,
        }
    }

    /// 渲染权限对话框。
    pub fn render(&self) -> Result<UiNode, TuiError> {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染权限对话框。
    pub fn render_for_locale(&self, locale: Locale) -> Result<UiNode, TuiError> {
        if self.cancelled {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.permissionDialogCancelled"),
            });
        }

        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();
        let permission_type = self.request.permission_type.display_name_for_locale(locale);

        rows.push(UiNode::styled_text(
            catalog.t_with_params(
                locale,
                "tui.permission.requestTitle",
                &[("type", permission_type.as_str())],
            ),
            TextStyle::bold(),
        ));
        rows.push(UiNode::text(catalog.t_with_params(
            locale,
            "tui.permission.actionRequest",
            &[
                ("tool", self.request.tool_name.as_str()),
                ("action", self.request.action.as_str()),
            ],
        )));
        rows.push(UiNode::styled_text(
            &self.request.description,
            TextStyle::dim(),
        ));
        rows.push(UiNode::styled_text(
            catalog.t_with_params(
                locale,
                "tui.permission.targetValue",
                &[("target", self.request.target.as_str())],
            ),
            TextStyle::color(TuiColor::Warning),
        ));

        if self.request.risk_level > 0 {
            let risk_style = if self.request.risk_level >= 7 {
                TextStyle::color(TuiColor::Error)
            } else if self.request.risk_level >= 4 {
                TextStyle::color(TuiColor::Warning)
            } else {
                TextStyle::color(TuiColor::Success)
            };
            let risk_level = self.request.risk_level.to_string();
            rows.push(UiNode::styled_text(
                catalog.t_with_params(
                    locale,
                    "tui.permission.riskValue",
                    &[("level", risk_level.as_str())],
                ),
                risk_style,
            ));
        }

        if let Some(rule) = &self.request.rule_explanation {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                catalog.t_with_params(
                    locale,
                    "tui.permission.ruleValue",
                    &[("rule", rule.rule_name.as_str())],
                ),
                TextStyle::dim(),
            ));
            rows.push(UiNode::styled_text(&rule.explanation, TextStyle::dim()));
        }

        rows.push(UiNode::EmptyLine);
        let options: Vec<SelectOption> = self
            .decisions
            .iter()
            .enumerate()
            .map(|(i, d)| {
                SelectOption::new(
                    i.to_string(),
                    d.as_str_for_locale(locale),
                    i == self.selected_index,
                )
            })
            .collect();
        rows.push(select(&options, self.selected_index)?);

        Ok(UiNode::column(rows))
    }
}

/// 权限历史记录项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionHistoryEntry {
    /// 权限请求。
    pub request: PermissionRequestDetail,
    /// 做出的决策。
    pub decision: PermissionDecision,
    /// 时间戳描述。
    pub timestamp: String,
}

impl PermissionHistoryEntry {
    /// 创建历史记录。
    pub fn new(
        request: PermissionRequestDetail,
        decision: PermissionDecision,
        timestamp: impl Into<String>,
    ) -> Self {
        Self {
            request,
            decision,
            timestamp: timestamp.into(),
        }
    }
}

/// 权限历史状态。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PermissionHistoryState {
    /// 历史记录。
    pub entries: Vec<PermissionHistoryEntry>,
    /// 当前选中索引。
    pub selected: usize,
    /// 是否取消。
    pub cancelled: bool,
}

impl PermissionHistoryState {
    /// 创建空历史。
    pub fn new() -> Self {
        Self::default()
    }

    /// 添加记录。
    pub fn push(&mut self, entry: PermissionHistoryEntry) {
        self.entries.push(entry);
        self.selected = self.entries.len().saturating_sub(1);
    }

    /// 当前选中项。
    pub fn current(&self) -> Option<&PermissionHistoryEntry> {
        self.entries.get(self.selected)
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.entries.len() {
            self.selected += 1;
        }
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        match event.code {
            KeyCode::Escape => self.cancelled = true,
            KeyCode::Up => self.move_up(),
            KeyCode::Down => self.move_down(),
            _ => {}
        }
    }

    /// 渲染历史列表。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染历史列表。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();

        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.permission.history.title"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        if self.entries.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.permission.history.empty"),
                TextStyle::dim(),
            ));
        } else {
            for (i, entry) in self.entries.iter().enumerate() {
                let selected = i == self.selected;
                let pointer = if selected { "> " } else { "  " };
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };
                let decision_icon = match entry.decision {
                    PermissionDecision::Allow => "✓",
                    PermissionDecision::Deny => "✗",
                    PermissionDecision::Ask => "?",
                    PermissionDecision::AllowSession => "✓*",
                };
                rows.push(UiNode::styled_text(
                    format!(
                        "{pointer}{} [{}] {} - {}",
                        decision_icon,
                        entry.timestamp,
                        entry.request.tool_name,
                        entry.request.action
                    ),
                    style,
                ));
                if selected {
                    rows.push(UiNode::styled_text(
                        catalog.t_with_params(
                            locale,
                            "tui.permission.history.detail",
                            &[
                                ("target", entry.request.target.as_str()),
                                (
                                    "decision",
                                    entry.decision.as_str_for_locale(locale).as_str(),
                                ),
                            ],
                        ),
                        TextStyle::dim(),
                    ));
                }
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.permission.history.navigation"),
            TextStyle::dim(),
        ));
        UiNode::column(rows)
    }
}

/// 权限预设。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionPreset {
    /// 预设名称。
    pub name: String,
    /// 预设描述。
    pub description: String,
    /// 包含的权限规则。
    pub rules: Vec<PermissionPresetRule>,
}

/// 预设规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionPresetRule {
    /// 权限类型。
    pub permission_type: PermissionType,
    /// 目标模式（glob 或前缀）。
    pub pattern: String,
    /// 决策。
    pub decision: PermissionDecision,
}

impl PermissionPresetRule {
    /// 创建规则。
    pub fn new(
        permission_type: PermissionType,
        pattern: impl Into<String>,
        decision: PermissionDecision,
    ) -> Self {
        Self {
            permission_type,
            pattern: pattern.into(),
            decision,
        }
    }
}

impl PermissionPreset {
    /// 创建预设。
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            rules: Vec::new(),
        }
    }

    /// 添加规则。
    pub fn with_rule(mut self, rule: PermissionPresetRule) -> Self {
        self.rules.push(rule);
        self
    }
}

/// 预设选择器状态。
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionPresetPickerState {
    /// 可用预设。
    pub presets: Vec<PermissionPreset>,
    /// 当前选中索引。
    pub selected: usize,
    /// 是否取消。
    pub cancelled: bool,
    /// 是否已选择。
    pub chosen: bool,
}

impl PermissionPresetPickerState {
    /// 创建预设选择器。
    pub fn new(presets: Vec<PermissionPreset>) -> Self {
        Self {
            presets,
            selected: 0,
            cancelled: false,
            chosen: false,
        }
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.presets.len() {
            self.selected += 1;
        }
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    /// 选择当前预设。
    pub fn choose(&mut self) {
        self.chosen = true;
    }

    /// 获取选中的预设。
    pub fn selected_preset(&self) -> Option<&PermissionPreset> {
        self.presets.get(self.selected)
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        match event.code {
            KeyCode::Escape => self.cancelled = true,
            KeyCode::Up => self.move_up(),
            KeyCode::Down => self.move_down(),
            KeyCode::Enter => self.choose(),
            _ => {}
        }
    }

    /// 渲染预设选择器。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染预设选择器。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();

        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.permission.presets.title"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        if self.presets.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.permission.presets.empty"),
                TextStyle::dim(),
            ));
        } else {
            for (i, preset) in self.presets.iter().enumerate() {
                let selected = i == self.selected;
                let pointer = if selected { "> " } else { "  " };
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };
                rows.push(UiNode::styled_text(
                    catalog.t_with_params(
                        locale,
                        "tui.permission.presets.item",
                        &[
                            ("prefix", pointer),
                            ("name", preset.name.as_str()),
                            ("count", preset.rules.len().to_string().as_str()),
                        ],
                    ),
                    style,
                ));
                if selected {
                    rows.push(UiNode::styled_text(
                        format!("    {}", preset.description),
                        TextStyle::dim(),
                    ));
                }
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.permission.presets.navigation"),
            TextStyle::dim(),
        ));
        UiNode::column(rows)
    }
}

/// 创建内置预设。
pub fn builtin_presets() -> Vec<PermissionPreset> {
    vec![
        PermissionPreset::new(
            "Trust Project",
            "Allow all operations within the current project directory",
        )
        .with_rule(PermissionPresetRule::new(
            PermissionType::FileRead,
            "**",
            PermissionDecision::Allow,
        ))
        .with_rule(PermissionPresetRule::new(
            PermissionType::FileEdit,
            "**",
            PermissionDecision::Allow,
        ))
        .with_rule(PermissionPresetRule::new(
            PermissionType::FileWrite,
            "**",
            PermissionDecision::Allow,
        ))
        .with_rule(PermissionPresetRule::new(
            PermissionType::Bash,
            "*",
            PermissionDecision::Ask,
        )),
        PermissionPreset::new("Read Only", "Allow reading files but ask for modifications")
            .with_rule(PermissionPresetRule::new(
                PermissionType::FileRead,
                "**",
                PermissionDecision::Allow,
            ))
            .with_rule(PermissionPresetRule::new(
                PermissionType::FileEdit,
                "**",
                PermissionDecision::Ask,
            ))
            .with_rule(PermissionPresetRule::new(
                PermissionType::FileWrite,
                "**",
                PermissionDecision::Ask,
            ))
            .with_rule(PermissionPresetRule::new(
                PermissionType::Bash,
                "*",
                PermissionDecision::Deny,
            )),
        PermissionPreset::new(
            "Developer Mode",
            "Allow most operations including bash commands",
        )
        .with_rule(PermissionPresetRule::new(
            PermissionType::FileRead,
            "**",
            PermissionDecision::Allow,
        ))
        .with_rule(PermissionPresetRule::new(
            PermissionType::FileEdit,
            "**",
            PermissionDecision::Allow,
        ))
        .with_rule(PermissionPresetRule::new(
            PermissionType::FileWrite,
            "**",
            PermissionDecision::Allow,
        ))
        .with_rule(PermissionPresetRule::new(
            PermissionType::Bash,
            "*",
            PermissionDecision::Allow,
        ))
        .with_rule(PermissionPresetRule::new(
            PermissionType::WebFetch,
            "*",
            PermissionDecision::Allow,
        )),
    ]
}

/// Bash 命令权限请求详情。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BashPermissionDetail {
    /// 要执行的命令。
    pub command: String,
    /// 工作目录。
    pub working_dir: Option<String>,
    /// 是否使用管道。
    pub uses_pipe: bool,
    /// 是否使用 sudo。
    pub uses_sudo: bool,
    /// 是否有重定向。
    pub has_redirect: bool,
}

impl BashPermissionDetail {
    /// 从命令字符串解析详情。
    pub fn parse(command: &str) -> Self {
        let trimmed = command.trim();
        Self {
            command: trimmed.to_string(),
            working_dir: None,
            uses_pipe: trimmed.contains('|'),
            uses_sudo: trimmed.starts_with("sudo ") || trimmed.contains(" sudo "),
            has_redirect: trimmed.contains('>') || trimmed.contains('<'),
        }
    }

    /// 设置工作目录。
    pub fn with_working_dir(mut self, dir: impl Into<String>) -> Self {
        self.working_dir = Some(dir.into());
        self
    }

    /// 计算风险级别。
    pub fn risk_level(&self) -> u8 {
        let mut risk: u8 = 1;
        if self.uses_sudo {
            risk += 4;
        }
        if self.uses_pipe {
            risk += 1;
        }
        if self.has_redirect {
            risk += 1;
        }
        // 高危命令关键词
        let dangerous = [
            "rm ",
            "rm\t",
            "rmdir",
            "mkfs",
            "dd ",
            "format",
            "shutdown",
            "reboot",
            "kill ",
            "pkill",
            "chmod 777",
            "chown",
            "> /dev/",
        ];
        for kw in &dangerous {
            if self.command.contains(kw) {
                risk += 2;
                break;
            }
        }
        risk.min(10)
    }

    /// 渲染 Bash 权限详情。
    pub fn render(&self) -> Vec<UiNode> {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染 Bash 权限详情。
    pub fn render_for_locale(&self, locale: Locale) -> Vec<UiNode> {
        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();

        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.permission.detail.bash.title"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.permission.detail.bash.command"),
            TextStyle::dim(),
        ));
        rows.push(UiNode::styled_text(
            format!("  {}", self.command),
            TextStyle::color(TuiColor::Warning),
        ));

        if let Some(dir) = &self.working_dir {
            rows.push(UiNode::styled_text(
                format!(
                    "{}{}",
                    catalog.t(locale, "tui.permission.detail.bash.workingDirectory"),
                    dir
                ),
                TextStyle::dim(),
            ));
        }

        let mut flags = Vec::new();
        if self.uses_sudo {
            flags.push(catalog.t(locale, "tui.permission.detail.bash.flag.sudo"));
        }
        if self.uses_pipe {
            flags.push(catalog.t(locale, "tui.permission.detail.bash.flag.pipe"));
        }
        if self.has_redirect {
            flags.push(catalog.t(locale, "tui.permission.detail.bash.flag.redirect"));
        }
        if !flags.is_empty() {
            rows.push(UiNode::styled_text(
                format!(
                    "{}{}",
                    catalog.t(locale, "tui.permission.detail.bash.flags"),
                    flags.join(", ")
                ),
                TextStyle::color(TuiColor::Error),
            ));
        }

        let risk = self.risk_level();
        if risk >= 4 {
            rows.push(UiNode::EmptyLine);
            let risk_style = if risk >= 7 {
                TextStyle::color(TuiColor::Error)
            } else {
                TextStyle::color(TuiColor::Warning)
            };
            rows.push(UiNode::styled_text(
                catalog.t_with_params(
                    locale,
                    "tui.permission.detail.bash.risk",
                    &[("level", risk.to_string().as_str())],
                ),
                risk_style,
            ));
        }

        rows
    }
}

/// 文件编辑权限请求详情。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEditPermissionDetail {
    /// 文件路径。
    pub file_path: String,
    /// 编辑类型：insert, replace, delete。
    pub edit_type: String,
    /// 受影响的行范围（可选）。
    pub line_range: Option<(usize, usize)>,
    /// 变更大小（字节）。
    pub change_size: Option<usize>,
}

impl FileEditPermissionDetail {
    /// 创建文件编辑详情。
    pub fn new(file_path: impl Into<String>, edit_type: impl Into<String>) -> Self {
        Self {
            file_path: file_path.into(),
            edit_type: edit_type.into(),
            line_range: None,
            change_size: None,
        }
    }

    /// 设置行范围。
    pub fn with_line_range(mut self, start: usize, end: usize) -> Self {
        self.line_range = Some((start, end));
        self
    }

    /// 设置变更大小。
    pub fn with_change_size(mut self, bytes: usize) -> Self {
        self.change_size = Some(bytes);
        self
    }

    /// 渲染文件编辑详情。
    pub fn render(&self) -> Vec<UiNode> {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染文件编辑详情。
    pub fn render_for_locale(&self, locale: Locale) -> Vec<UiNode> {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![
            UiNode::styled_text(
                catalog.t(locale, "tui.permission.detail.fileEdit.title"),
                TextStyle::bold(),
            ),
            UiNode::EmptyLine,
            UiNode::styled_text(
                catalog.t(locale, "tui.permission.detail.file"),
                TextStyle::dim(),
            ),
            UiNode::styled_text(
                format!("  {}", self.file_path),
                TextStyle::color(TuiColor::Suggestion),
            ),
            UiNode::styled_text(
                format!(
                    "{}{}",
                    catalog.t(locale, "tui.permission.detail.fileEdit.type"),
                    self.edit_type
                ),
                TextStyle::default(),
            ),
        ];

        if let Some((start, end)) = self.line_range {
            rows.push(UiNode::styled_text(
                format!(
                    "{}{}-{}",
                    catalog.t(locale, "tui.permission.detail.fileEdit.lines"),
                    start,
                    end
                ),
                TextStyle::dim(),
            ));
        }

        if let Some(size) = self.change_size {
            let size_str = if size >= 1024 {
                format!("{:.1}KB", size as f64 / 1024.0)
            } else {
                format!("{}B", size)
            };
            rows.push(UiNode::styled_text(
                format!(
                    "{}{}",
                    catalog.t(locale, "tui.permission.detail.fileEdit.changeSize"),
                    size_str
                ),
                TextStyle::dim(),
            ));
        }

        rows
    }
}

/// 文件写入权限请求详情。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileWritePermissionDetail {
    /// 文件路径。
    pub file_path: String,
    /// 是否为新文件。
    pub is_new_file: bool,
    /// 写入大小（字节）。
    pub write_size: Option<usize>,
    /// 是否覆盖现有文件。
    pub overwrites: bool,
}

impl FileWritePermissionDetail {
    /// 创建文件写入详情。
    pub fn new(file_path: impl Into<String>) -> Self {
        Self {
            file_path: file_path.into(),
            is_new_file: false,
            write_size: None,
            overwrites: false,
        }
    }

    /// 标记为新文件。
    pub fn as_new_file(mut self) -> Self {
        self.is_new_file = true;
        self
    }

    /// 设置写入大小。
    pub fn with_write_size(mut self, bytes: usize) -> Self {
        self.write_size = Some(bytes);
        self
    }

    /// 标记为覆盖。
    pub fn as_overwrite(mut self) -> Self {
        self.overwrites = true;
        self
    }

    /// 渲染文件写入详情。
    pub fn render(&self) -> Vec<UiNode> {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染文件写入详情。
    pub fn render_for_locale(&self, locale: Locale) -> Vec<UiNode> {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![
            UiNode::styled_text(
                catalog.t(locale, "tui.permission.detail.fileWrite.title"),
                TextStyle::bold(),
            ),
            UiNode::EmptyLine,
            UiNode::styled_text(
                catalog.t(locale, "tui.permission.detail.file"),
                TextStyle::dim(),
            ),
            UiNode::styled_text(
                format!("  {}", self.file_path),
                TextStyle::color(TuiColor::Suggestion),
            ),
        ];

        let mut flags = Vec::new();
        if self.is_new_file {
            flags.push(catalog.t(locale, "tui.permission.detail.fileWrite.flag.new"));
        }
        if self.overwrites {
            flags.push(catalog.t(locale, "tui.permission.detail.fileWrite.flag.overwrite"));
        }
        if !flags.is_empty() {
            rows.push(UiNode::styled_text(
                format!(
                    "{}{}",
                    catalog.t(locale, "tui.permission.detail.fileWrite.type"),
                    flags.join(", ")
                ),
                TextStyle::default(),
            ));
        }

        if let Some(size) = self.write_size {
            let size_str = if size >= 1024 * 1024 {
                format!("{:.1}MB", size as f64 / (1024.0 * 1024.0))
            } else if size >= 1024 {
                format!("{:.1}KB", size as f64 / 1024.0)
            } else {
                format!("{}B", size)
            };
            rows.push(UiNode::styled_text(
                format!(
                    "{}{}",
                    catalog.t(locale, "tui.permission.detail.fileWrite.size"),
                    size_str
                ),
                TextStyle::dim(),
            ));
        }

        if self.overwrites {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.permission.detail.fileWrite.warning"),
                TextStyle::color(TuiColor::Warning),
            ));
        }

        rows
    }
}

/// Web Fetch 权限请求详情。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebFetchPermissionDetail {
    /// URL。
    pub url: String,
    /// HTTP 方法。
    pub method: String,
    /// 是否为 HTTPS。
    pub is_https: bool,
    /// 域名。
    pub domain: String,
}

impl WebFetchPermissionDetail {
    /// 从 URL 解析详情。
    pub fn parse(url: &str) -> Self {
        let is_https = url.starts_with("https://");
        let domain = url
            .split("://")
            .nth(1)
            .and_then(|s| s.split('/').next())
            .unwrap_or("unknown")
            .to_string();
        Self {
            url: url.to_string(),
            method: "GET".to_string(),
            is_https,
            domain,
        }
    }

    /// 设置 HTTP 方法。
    pub fn with_method(mut self, method: impl Into<String>) -> Self {
        self.method = method.into();
        self
    }

    /// 渲染 Web Fetch 详情。
    pub fn render(&self) -> Vec<UiNode> {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染 Web Fetch 详情。
    pub fn render_for_locale(&self, locale: Locale) -> Vec<UiNode> {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![
            UiNode::styled_text(
                catalog.t(locale, "tui.permission.detail.webFetch.title"),
                TextStyle::bold(),
            ),
            UiNode::EmptyLine,
            UiNode::styled_text(
                format!("{} {}", self.method, self.url),
                TextStyle::color(TuiColor::Suggestion),
            ),
            UiNode::styled_text(
                format!(
                    "{}{}",
                    catalog.t(locale, "tui.permission.detail.webFetch.domain"),
                    self.domain
                ),
                TextStyle::dim(),
            ),
        ];

        let proto = if self.is_https { "HTTPS" } else { "HTTP" };
        let proto_style = if self.is_https {
            TextStyle::color(TuiColor::Success)
        } else {
            TextStyle::color(TuiColor::Warning)
        };
        rows.push(UiNode::styled_text(
            format!(
                "{}{}",
                catalog.t(locale, "tui.permission.detail.webFetch.protocol"),
                proto
            ),
            proto_style,
        ));

        if !self.is_https {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.permission.detail.webFetch.warning"),
                TextStyle::color(TuiColor::Warning),
            ));
        }

        rows
    }
}

/// MCP 工具权限请求详情。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolPermissionDetail {
    /// MCP 服务器名称。
    pub server_name: String,
    /// 工具名称。
    pub tool_name: String,
    /// 工具描述。
    pub tool_description: String,
    /// 工具参数（JSON 字符串）。
    pub parameters: Option<String>,
    /// 服务器状态。
    pub server_status: String,
}

impl McpToolPermissionDetail {
    /// 创建 MCP 工具详情。
    pub fn new(
        server_name: impl Into<String>,
        tool_name: impl Into<String>,
        tool_description: impl Into<String>,
    ) -> Self {
        Self {
            server_name: server_name.into(),
            tool_name: tool_name.into(),
            tool_description: tool_description.into(),
            parameters: None,
            server_status: "connected".to_string(),
        }
    }

    /// 设置参数。
    pub fn with_parameters(mut self, params: impl Into<String>) -> Self {
        self.parameters = Some(params.into());
        self
    }

    /// 设置服务器状态。
    pub fn with_server_status(mut self, status: impl Into<String>) -> Self {
        self.server_status = status.into();
        self
    }

    /// 渲染 MCP 工具详情。
    pub fn render(&self) -> Vec<UiNode> {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染 MCP 工具详情。
    pub fn render_for_locale(&self, locale: Locale) -> Vec<UiNode> {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![
            UiNode::styled_text(
                catalog.t(locale, "tui.permission.detail.mcp.title"),
                TextStyle::bold(),
            ),
            UiNode::EmptyLine,
            UiNode::styled_text(
                format!(
                    "{}{}",
                    catalog.t(locale, "tui.permission.detail.mcp.server"),
                    self.server_name
                ),
                TextStyle::dim(),
            ),
        ];

        let status_style = if self.server_status == "connected" {
            TextStyle::color(TuiColor::Success)
        } else {
            TextStyle::color(TuiColor::Warning)
        };
        rows.push(UiNode::styled_text(
            format!(
                "{}{}",
                catalog.t(locale, "tui.permission.detail.mcp.status"),
                self.server_status
            ),
            status_style,
        ));
        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            format!(
                "{}{}",
                catalog.t(locale, "tui.permission.detail.mcp.tool"),
                self.tool_name
            ),
            TextStyle::color(TuiColor::Suggestion),
        ));
        rows.push(UiNode::styled_text(
            &self.tool_description,
            TextStyle::default(),
        ));

        if let Some(params) = &self.parameters {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.permission.detail.mcp.parameters"),
                TextStyle::dim(),
            ));
            let display = if params.len() > 200 {
                format!("{}...", &params[..200])
            } else {
                params.clone()
            };
            rows.push(UiNode::styled_text(
                format!("  {}", display),
                TextStyle::default(),
            ));
        }

        rows
    }
}

/// 脱敏目标文本。
pub fn redact_target(text: &str) -> String {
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

    fn sample_request() -> PermissionRequestDetail {
        PermissionRequestDetail::new(
            PermissionType::Bash,
            "shell",
            "run command",
            "The command will execute in the shell.",
            "npm test",
        )
        .with_risk_level(3)
    }

    #[test]
    fn permission_type_display_names() {
        assert_eq!(PermissionType::Bash.display_name(), "Bash command");
        assert_eq!(PermissionType::FileEdit.display_name(), "File edit");
        assert_eq!(PermissionType::WebFetch.display_name(), "Web fetch");
    }

    #[test]
    fn permission_decision_texts() {
        assert_eq!(PermissionDecision::Allow.as_str(), "Allow");
        assert_eq!(PermissionDecision::Deny.as_str(), "Deny");
        assert_eq!(PermissionDecision::Ask.as_str(), "Ask each time");
    }

    #[test]
    fn permission_dialog_render_snapshot() {
        let request = sample_request();
        let state = PermissionDialogStateV2::new(request);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En).unwrap());
        assert!(output.contains("Permission request"));
        assert!(output.contains("shell wants to run command"));
        assert!(output.contains("target: npm test"));
        assert!(output.contains("risk: 3/10"));
    }

    #[test]
    fn permission_dialog_navigation() {
        let request = sample_request();
        let mut state = PermissionDialogStateV2::new(request);
        assert_eq!(state.selected_index, 2); // Ask
        state.apply_key(&KeyEvent::plain(KeyCode::Up));
        assert_eq!(state.selected_index, 1); // Deny
        state.apply_key(&KeyEvent::plain(KeyCode::Up));
        assert_eq!(state.selected_index, 0); // Allow
        state.apply_key(&KeyEvent::plain(KeyCode::Down));
        assert_eq!(state.selected_index, 1); // Deny
    }

    #[test]
    fn permission_dialog_confirm() {
        let request = sample_request();
        let mut state = PermissionDialogStateV2::new(request);
        state.selected_index = 0;
        assert_eq!(state.confirm().unwrap(), PermissionDecision::Allow);
    }

    #[test]
    fn permission_dialog_cancel() {
        let request = sample_request();
        let mut state = PermissionDialogStateV2::new(request);
        let action = state.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert_eq!(action, PermissionDialogAction::Cancelled);
        assert!(state.render_for_locale(Locale::En).is_err());
    }

    #[test]
    fn permission_dialog_with_rule() {
        let request = sample_request().with_rule(PermissionRuleExplanation::new(
            "auto-allow test",
            "Test commands are auto-allowed.",
        ));
        let state = PermissionDialogStateV2::new(request);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En).unwrap());
        assert!(output.contains("auto-allow test"));
    }

    #[test]
    fn permission_dialog_with_trust_options() {
        let request = sample_request();
        let state = PermissionDialogStateV2::new(request).with_trust_options();
        assert_eq!(state.decisions.len(), 4);
        assert!(state.decisions.contains(&PermissionDecision::AllowSession));
    }

    #[test]
    fn redact_target_works() {
        assert_eq!(
            redact_target("token=abc123 npm test"),
            "token=<redacted> npm test"
        );
        assert_eq!(
            redact_target("secret=xyz key=123"),
            "secret=<redacted> key=<redacted>"
        );
        assert_eq!(redact_target("npm test"), "npm test");
    }

    #[test]
    fn risk_level_colors() {
        let low = PermissionRequestDetail::new(PermissionType::Bash, "t", "a", "d", "t")
            .with_risk_level(2);
        let mid = PermissionRequestDetail::new(PermissionType::Bash, "t", "a", "d", "t")
            .with_risk_level(5);
        let high = PermissionRequestDetail::new(PermissionType::Bash, "t", "a", "d", "t")
            .with_risk_level(8);
        assert_eq!(low.risk_level, 2);
        assert_eq!(mid.risk_level, 5);
        assert_eq!(high.risk_level, 8);
    }

    // ── Permission History Tests ──

    #[test]
    fn permission_history_new_is_empty() {
        let state = PermissionHistoryState::new();
        assert!(state.entries.is_empty());
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn permission_history_push_and_navigate() {
        let mut state = PermissionHistoryState::new();
        state.push(PermissionHistoryEntry::new(
            sample_request(),
            PermissionDecision::Allow,
            "10:00",
        ));
        state.push(PermissionHistoryEntry::new(
            PermissionRequestDetail::new(
                PermissionType::FileEdit,
                "editor",
                "edit file",
                "Editing src/main.rs",
                "src/main.rs",
            ),
            PermissionDecision::Deny,
            "10:01",
        ));
        assert_eq!(state.entries.len(), 2);
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_down(); // stays at end
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn permission_history_current() {
        let mut state = PermissionHistoryState::new();
        assert!(state.current().is_none());
        state.push(PermissionHistoryEntry::new(
            sample_request(),
            PermissionDecision::Allow,
            "10:00",
        ));
        assert_eq!(state.current().unwrap().decision, PermissionDecision::Allow);
    }

    #[test]
    fn permission_history_cancel() {
        let mut state = PermissionHistoryState::new();
        state.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert!(state.cancelled);
    }

    #[test]
    fn permission_history_render_empty() {
        let state = PermissionHistoryState::new();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("No permissions recorded"));
    }

    #[test]
    fn permission_history_render_with_entries() {
        let mut state = PermissionHistoryState::new();
        state.push(PermissionHistoryEntry::new(
            sample_request(),
            PermissionDecision::Allow,
            "10:00",
        ));
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Permission History"));
        assert!(output.contains("shell"));
        assert!(output.contains("10:00"));
    }

    // ── Permission Preset Tests ──

    #[test]
    fn permission_preset_builder() {
        let preset = PermissionPreset::new("Test", "A test preset").with_rule(
            PermissionPresetRule::new(PermissionType::FileRead, "**", PermissionDecision::Allow),
        );
        assert_eq!(preset.name, "Test");
        assert_eq!(preset.rules.len(), 1);
    }

    #[test]
    fn builtin_presets_exist() {
        let presets = builtin_presets();
        assert_eq!(presets.len(), 3);
        assert_eq!(presets[0].name, "Trust Project");
        assert_eq!(presets[1].name, "Read Only");
        assert_eq!(presets[2].name, "Developer Mode");
    }

    #[test]
    fn builtin_presets_have_rules() {
        let presets = builtin_presets();
        for preset in &presets {
            assert!(!preset.rules.is_empty());
        }
    }

    #[test]
    fn preset_picker_navigation() {
        let presets = builtin_presets();
        let mut state = PermissionPresetPickerState::new(presets);
        assert_eq!(state.selected, 0);
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_down();
        assert_eq!(state.selected, 2);
        state.move_down(); // stays at end
        assert_eq!(state.selected, 2);
        state.move_up();
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn preset_picker_choose() {
        let presets = builtin_presets();
        let mut state = PermissionPresetPickerState::new(presets);
        state.choose();
        assert!(state.chosen);
        assert_eq!(state.selected_preset().unwrap().name, "Trust Project");
    }

    #[test]
    fn preset_picker_cancel() {
        let presets = builtin_presets();
        let mut state = PermissionPresetPickerState::new(presets);
        state.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert!(state.cancelled);
    }

    #[test]
    fn preset_picker_render() {
        let presets = builtin_presets();
        let state = PermissionPresetPickerState::new(presets);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Permission Presets"));
        assert!(output.contains("Trust Project"));
        assert!(output.contains("Read Only"));
        assert!(output.contains("Developer Mode"));
    }

    #[test]
    fn preset_picker_empty_render() {
        let state = PermissionPresetPickerState::new(vec![]);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("No presets available"));
    }

    // ── Bash Permission Detail Tests ──

    #[test]
    fn bash_permission_parse_simple() {
        let detail = BashPermissionDetail::parse("npm test");
        assert_eq!(detail.command, "npm test");
        assert!(!detail.uses_pipe);
        assert!(!detail.uses_sudo);
        assert!(!detail.has_redirect);
        assert_eq!(detail.risk_level(), 1);
    }

    #[test]
    fn bash_permission_parse_pipe() {
        let detail = BashPermissionDetail::parse("cat file | grep pattern");
        assert!(detail.uses_pipe);
        assert_eq!(detail.risk_level(), 2);
    }

    #[test]
    fn bash_permission_parse_sudo() {
        let detail = BashPermissionDetail::parse("sudo apt install pkg");
        assert!(detail.uses_sudo);
        assert!(detail.risk_level() >= 5);
    }

    #[test]
    fn bash_permission_parse_redirect() {
        let detail = BashPermissionDetail::parse("echo hello > file.txt");
        assert!(detail.has_redirect);
    }

    #[test]
    fn bash_permission_parse_dangerous() {
        let detail = BashPermissionDetail::parse("rm -rf /");
        assert!(detail.risk_level() >= 3);
    }

    #[test]
    fn bash_permission_working_dir() {
        let detail = BashPermissionDetail::parse("ls").with_working_dir("/home/user");
        assert_eq!(detail.working_dir.as_deref(), Some("/home/user"));
    }

    #[test]
    fn bash_permission_render() {
        let detail = BashPermissionDetail::parse("npm test");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let node = UiNode::column(detail.render_for_locale(Locale::En));
        let output = renderer.render(&node);
        assert!(output.contains("Bash command"));
        assert!(output.contains("npm test"));
    }

    #[test]
    fn bash_permission_render_with_flags() {
        let detail = BashPermissionDetail::parse("sudo rm -rf /tmp/test");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let node = UiNode::column(detail.render_for_locale(Locale::En));
        let output = renderer.render(&node);
        assert!(output.contains("sudo"));
        assert!(output.contains("Risk level"));
    }

    // ── File Edit Permission Detail Tests ──

    #[test]
    fn file_edit_permission_basic() {
        let detail = FileEditPermissionDetail::new("src/main.rs", "replace");
        assert_eq!(detail.file_path, "src/main.rs");
        assert_eq!(detail.edit_type, "replace");
        assert!(detail.line_range.is_none());
    }

    #[test]
    fn file_edit_permission_with_range() {
        let detail = FileEditPermissionDetail::new("src/lib.rs", "insert")
            .with_line_range(10, 20)
            .with_change_size(500);
        assert_eq!(detail.line_range, Some((10, 20)));
        assert_eq!(detail.change_size, Some(500));
    }

    #[test]
    fn file_edit_permission_render() {
        let detail = FileEditPermissionDetail::new("src/main.rs", "replace")
            .with_line_range(5, 15)
            .with_change_size(2048);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let node = UiNode::column(detail.render_for_locale(Locale::En));
        let output = renderer.render(&node);
        assert!(output.contains("File edit"));
        assert!(output.contains("src/main.rs"));
        assert!(output.contains("replace"));
        assert!(output.contains("5-15"));
        assert!(output.contains("2.0KB"));
    }

    // ── File Write Permission Detail Tests ──

    #[test]
    fn file_write_permission_basic() {
        let detail = FileWritePermissionDetail::new("output.txt");
        assert_eq!(detail.file_path, "output.txt");
        assert!(!detail.is_new_file);
        assert!(!detail.overwrites);
    }

    #[test]
    fn file_write_permission_new_file() {
        let detail = FileWritePermissionDetail::new("new.txt").as_new_file();
        assert!(detail.is_new_file);
    }

    #[test]
    fn file_write_permission_overwrite() {
        let detail = FileWritePermissionDetail::new("existing.txt")
            .as_overwrite()
            .with_write_size(1024);
        assert!(detail.overwrites);
        assert_eq!(detail.write_size, Some(1024));
    }

    #[test]
    fn file_write_permission_render() {
        let detail = FileWritePermissionDetail::new("data.csv")
            .as_new_file()
            .with_write_size(2 * 1024 * 1024);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let node = UiNode::column(detail.render_for_locale(Locale::En));
        let output = renderer.render(&node);
        assert!(output.contains("File write"));
        assert!(output.contains("data.csv"));
        assert!(output.contains("new file"));
        assert!(output.contains("2.0MB"));
    }

    #[test]
    fn file_write_permission_overwrite_warning() {
        let detail = FileWritePermissionDetail::new("important.txt").as_overwrite();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let node = UiNode::column(detail.render_for_locale(Locale::En));
        let output = renderer.render(&node);
        assert!(output.contains("overwrite"));
    }

    // ── Web Fetch Permission Detail Tests ──

    #[test]
    fn web_fetch_permission_https() {
        let detail = WebFetchPermissionDetail::parse("https://api.example.com/data");
        assert!(detail.is_https);
        assert_eq!(detail.domain, "api.example.com");
        assert_eq!(detail.method, "GET");
    }

    #[test]
    fn web_fetch_permission_http() {
        let detail = WebFetchPermissionDetail::parse("http://localhost:3000/api");
        assert!(!detail.is_https);
        assert_eq!(detail.domain, "localhost:3000");
    }

    #[test]
    fn web_fetch_permission_with_method() {
        let detail = WebFetchPermissionDetail::parse("https://api.example.com").with_method("POST");
        assert_eq!(detail.method, "POST");
    }

    #[test]
    fn web_fetch_permission_render_https() {
        let detail = WebFetchPermissionDetail::parse("https://api.example.com/data");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let node = UiNode::column(detail.render_for_locale(Locale::En));
        let output = renderer.render(&node);
        assert!(output.contains("Web fetch"));
        assert!(output.contains("HTTPS"));
        assert!(output.contains("api.example.com"));
    }

    #[test]
    fn web_fetch_permission_render_http_warning() {
        let detail = WebFetchPermissionDetail::parse("http://example.com");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let node = UiNode::column(detail.render_for_locale(Locale::En));
        let output = renderer.render(&node);
        assert!(output.contains("not encrypted"));
    }

    // ── MCP Tool Permission Detail Tests ──

    #[test]
    fn mcp_tool_permission_basic() {
        let detail = McpToolPermissionDetail::new("filesystem", "read_file", "Read a file");
        assert_eq!(detail.server_name, "filesystem");
        assert_eq!(detail.tool_name, "read_file");
        assert_eq!(detail.server_status, "connected");
    }

    #[test]
    fn mcp_tool_permission_with_params() {
        let detail = McpToolPermissionDetail::new("git", "commit", "Create commit")
            .with_parameters(r#"{"message": "fix bug"}"#)
            .with_server_status("connected");
        assert!(detail.parameters.is_some());
        assert_eq!(detail.server_status, "connected");
    }

    #[test]
    fn mcp_tool_permission_render() {
        let detail = McpToolPermissionDetail::new("filesystem", "write_file", "Write to a file")
            .with_parameters(r#"{"path": "/tmp/test.txt", "content": "hello"}"#);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let node = UiNode::column(detail.render_for_locale(Locale::En));
        let output = renderer.render(&node);
        assert!(output.contains("MCP tool"));
        assert!(output.contains("filesystem"));
        assert!(output.contains("write_file"));
        assert!(output.contains("Write to a file"));
        assert!(output.contains("path"));
    }

    #[test]
    fn mcp_tool_permission_disconnected() {
        let detail = McpToolPermissionDetail::new("remote", "query", "Run query")
            .with_server_status("disconnected");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let node = UiNode::column(detail.render_for_locale(Locale::En));
        let output = renderer.render(&node);
        assert!(output.contains("disconnected"));
    }
}
