use crate::{TextStyle, TuiColor, TuiError, UiNode};
use poem_i18n::t;

/// Agent 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentType {
    /// 通用 Agent。
    General,
    /// 规划 Agent。
    Planner,
    /// 编码 Agent。
    Coder,
    /// 测试 Agent。
    Tester,
    /// 审查 Agent。
    Reviewer,
    /// 自定义。
    Custom,
}

impl AgentType {
    pub fn as_str(self) -> &'static str {
        match self {
            AgentType::General => "general",
            AgentType::Planner => "planner",
            AgentType::Coder => "coder",
            AgentType::Tester => "tester",
            AgentType::Reviewer => "reviewer",
            AgentType::Custom => "custom",
        }
    }
}

/// Agent 状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentStatus {
    /// 空闲。
    Idle,
    /// 运行中。
    Running,
    /// 错误。
    Error,
    /// 已禁用。
    Disabled,
}

impl AgentStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            AgentStatus::Idle => "idle",
            AgentStatus::Running => "running",
            AgentStatus::Error => "error",
            AgentStatus::Disabled => "disabled",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            AgentStatus::Idle => "○",
            AgentStatus::Running => "●",
            AgentStatus::Error => "✗",
            AgentStatus::Disabled => "◌",
        }
    }

    pub fn color(self) -> TuiColor {
        match self {
            AgentStatus::Idle => TuiColor::Dim,
            AgentStatus::Running => TuiColor::Success,
            AgentStatus::Error => TuiColor::Error,
            AgentStatus::Disabled => TuiColor::Dim,
        }
    }
}

/// Agent 配置。
#[derive(Debug, Clone, PartialEq)]
pub struct AgentConfig {
    /// 名称。
    pub name: String,
    /// Agent 类型。
    pub agent_type: AgentType,
    /// 模型。
    pub model: String,
    /// 系统提示词。
    pub system_prompt: Option<String>,
    /// 可用工具。
    pub tools: Vec<String>,
    /// 温度。
    pub temperature: Option<f64>,
    /// 最大 tokens。
    pub max_tokens: Option<usize>,
}

impl AgentConfig {
    /// 创建 Agent 配置。
    pub fn new(name: impl Into<String>, agent_type: AgentType, model: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            agent_type,
            model: model.into(),
            system_prompt: None,
            tools: Vec::new(),
            temperature: None,
            max_tokens: None,
        }
    }

    /// 设置系统提示词。
    pub fn with_system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(prompt.into());
        self
    }

    /// 设置工具列表。
    pub fn with_tools(mut self, tools: Vec<String>) -> Self {
        self.tools = tools;
        self
    }
}

/// Agent 列表项。
#[derive(Debug, Clone, PartialEq)]
pub struct AgentListItem {
    /// Agent 配置。
    pub config: AgentConfig,
    /// 状态。
    pub status: AgentStatus,
    /// 已完成任务数。
    pub completed_tasks: usize,
    /// 最后活动时间。
    pub last_activity: Option<String>,
}

/// TS `/agents` 管理列表中的 agent 来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ResolvedAgentSource {
    /// 用户配置。
    UserSettings,
    /// 项目配置。
    ProjectSettings,
    /// 本地项目配置。
    LocalSettings,
    /// 管理策略配置。
    PolicySettings,
    /// 插件。
    Plugin,
    /// CLI 参数配置。
    FlagSettings,
    /// 内置 agent。
    BuiltIn,
}

impl ResolvedAgentSource {
    /// TS `AGENT_SOURCE_GROUPS` 使用的分组标题。
    pub fn group_label(self) -> &'static str {
        match self {
            ResolvedAgentSource::UserSettings => "User agents",
            ResolvedAgentSource::ProjectSettings => "Project agents",
            ResolvedAgentSource::LocalSettings => "Local agents",
            ResolvedAgentSource::PolicySettings => "Managed agents",
            ResolvedAgentSource::Plugin => "Plugin agents",
            ResolvedAgentSource::FlagSettings => "CLI arg agents",
            ResolvedAgentSource::BuiltIn => "Built-in agents (always available)",
        }
    }

    /// TS `getOverrideSourceLabel()` 的小写来源标签。
    pub fn override_label(self) -> &'static str {
        match self {
            ResolvedAgentSource::UserSettings => "user",
            ResolvedAgentSource::ProjectSettings => "project",
            ResolvedAgentSource::LocalSettings => "local",
            ResolvedAgentSource::PolicySettings => "managed",
            ResolvedAgentSource::Plugin => "plugin",
            ResolvedAgentSource::FlagSettings => "cli arg",
            ResolvedAgentSource::BuiltIn => "built-in",
        }
    }
}

/// TS `AgentsList` 使用的 resolved agent 展示项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAgentListItem {
    /// Agent 类型名。
    pub agent_type: String,
    /// 来源。
    pub source: ResolvedAgentSource,
    /// 展示模型；`None` 时按 TS 默认 subagent model 显示 inherit。
    pub model: Option<String>,
    /// memory scope。
    pub memory: Option<String>,
    /// 如果被覆盖，保存覆盖来源。
    pub overridden_by: Option<ResolvedAgentSource>,
    /// agent 文件所在目录。
    pub base_dir: Option<String>,
}

impl ResolvedAgentListItem {
    /// 创建 resolved agent 展示项。
    pub fn new(agent_type: impl Into<String>, source: ResolvedAgentSource) -> Self {
        Self {
            agent_type: agent_type.into(),
            source,
            model: None,
            memory: None,
            overridden_by: None,
            base_dir: None,
        }
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    pub fn with_memory(mut self, memory: impl Into<String>) -> Self {
        self.memory = Some(memory.into());
        self
    }

    pub fn with_overridden_by(mut self, source: ResolvedAgentSource) -> Self {
        self.overridden_by = Some(source);
        self
    }

    pub fn with_base_dir(mut self, base_dir: impl Into<String>) -> Self {
        self.base_dir = Some(base_dir.into());
        self
    }

    /// Built-in agent 在 TS `AgentsList` 中永远展示但不可选择、不可修改。
    pub fn is_built_in(&self) -> bool {
        self.source == ResolvedAgentSource::BuiltIn
    }

    /// 被覆盖或 built-in 的行在 TS UI 中默认 dim。
    pub fn is_dimmed(&self) -> bool {
        self.is_built_in() || self.overridden_by.is_some()
    }

    /// 是否可作为列表选择项。
    pub fn is_selectable(&self) -> bool {
        !self.is_built_in()
    }

    /// TS `resolveAgentModelDisplay()` 的展示子集。
    pub fn display_model(&self) -> Option<&str> {
        Some(self.model.as_deref().unwrap_or("inherit")).filter(|model| !model.is_empty())
    }

    /// TS `formatAgent()` 行主体。
    pub fn display_text(&self) -> String {
        let mut parts = vec![self.agent_type.clone()];
        if let Some(model) = self.display_model() {
            parts.push(model.to_string());
        }
        if let Some(memory) = &self.memory {
            parts.push(format!("{memory} memory"));
        }
        parts.join(" · ")
    }

    /// 渲染 TS `AgentsList#renderAgent` 的文本等价行。
    pub fn render_list_item(&self, selected: bool) -> UiNode {
        let dimmed = self.is_dimmed() && !selected;
        let style = if selected && self.is_selectable() {
            TextStyle::color(TuiColor::Suggestion)
        } else if dimmed {
            TextStyle::dim()
        } else {
            TextStyle::default()
        };
        let pointer = if self.is_built_in() {
            ""
        } else if selected {
            "> "
        } else {
            "  "
        };
        let mut parts = vec![
            UiNode::styled_text(pointer, style.clone()),
            UiNode::styled_text(self.display_text(), style.clone()),
        ];
        if let Some(overridden_by) = self.overridden_by {
            parts.push(UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.ad5841dd5814",
                    &[("p0", &format!("{}", overridden_by.override_label()))],
                ),
                if selected {
                    TextStyle::color(TuiColor::Warning)
                } else {
                    TextStyle::dim()
                },
            ));
        }
        UiNode::row(parts)
    }
}

/// TS `/agents` resolved list 状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAgentListState {
    /// 展示项。
    pub agents: Vec<ResolvedAgentListItem>,
    /// 可选项索引；None 表示没有非 built-in agent 可选。
    pub selected: Option<usize>,
    /// 是否显示 create new agent 选项。
    pub show_create_new: bool,
    /// create new 是否被选中。
    pub create_new_selected: bool,
}

impl ResolvedAgentListState {
    pub fn new(agents: Vec<ResolvedAgentListItem>) -> Self {
        let selected = agents.iter().position(ResolvedAgentListItem::is_selectable);
        Self {
            agents,
            selected,
            show_create_new: false,
            create_new_selected: false,
        }
    }

    pub fn with_create_new(mut self) -> Self {
        self.show_create_new = true;
        self.create_new_selected = true;
        self.selected = None;
        self
    }

    /// 按 TS `AgentsList` 规则：create new 在最前，built-in 不参与选择，列表循环移动。
    pub fn move_down(&mut self) {
        self.move_selection(1);
    }

    /// 按 TS `AgentsList` 规则：向上移动时从第一项循环到最后一项。
    pub fn move_up(&mut self) {
        self.move_selection(-1);
    }

    fn move_selection(&mut self, delta: isize) {
        let selectable = self.selectable_positions();
        let total_items = selectable.len() + usize::from(self.show_create_new);
        if total_items == 0 {
            return;
        }

        let current = if self.show_create_new && self.create_new_selected {
            0
        } else if let Some(selected) = self.selected {
            let agent_index = selectable
                .iter()
                .position(|index| *index == selected)
                .unwrap_or(0);
            agent_index + usize::from(self.show_create_new)
        } else {
            0
        };
        let next = (current as isize + delta).rem_euclid(total_items as isize) as usize;
        if self.show_create_new && next == 0 {
            self.create_new_selected = true;
            self.selected = None;
        } else {
            self.create_new_selected = false;
            let selectable_index = next - usize::from(self.show_create_new);
            self.selected = selectable.get(selectable_index).copied();
        }
    }

    fn selectable_positions(&self) -> Vec<usize> {
        self.agents
            .iter()
            .enumerate()
            .filter_map(|(index, agent)| agent.is_selectable().then_some(index))
            .collect()
    }

    /// 渲染 TS `AgentsList` 的主要列表区域。
    pub fn render(&self) -> UiNode {
        self.render_with_latest_change(None)
    }

    /// 渲染 TS `AgentsList` 的主要列表区域，并在顶部显示最新变更。
    pub fn render_with_latest_change(&self, latest_change: Option<&str>) -> UiNode {
        let mut rows = vec![UiNode::styled_text(t("agents.title"), TextStyle::bold())];
        rows.push(UiNode::EmptyLine);

        if let Some(change) = latest_change.filter(|change| !change.is_empty()) {
            rows.push(UiNode::styled_text(change, TextStyle::dim()));
            rows.push(UiNode::EmptyLine);
        }

        if self.show_create_new {
            let style = if self.create_new_selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            let pointer = if self.create_new_selected { "> " } else { "  " };
            rows.push(UiNode::row(vec![
                UiNode::styled_text(pointer, style.clone()),
                UiNode::styled_text(t("agents.createNew"), style),
            ]));
            rows.push(UiNode::EmptyLine);
        }

        if self.agents.is_empty() {
            rows.extend(
                empty_agents_messages()
                    .iter()
                    .map(|message| UiNode::styled_text((*message).to_string(), TextStyle::dim())),
            );
        } else {
            for source in resolved_agent_source_groups() {
                let mut group_agents = self
                    .agents
                    .iter()
                    .enumerate()
                    .filter(|(_, agent)| agent.source == *source)
                    .collect::<Vec<_>>();
                if group_agents.is_empty() {
                    continue;
                }
                group_agents.sort_by(|(_, left), (_, right)| {
                    left.agent_type
                        .to_ascii_lowercase()
                        .cmp(&right.agent_type.to_ascii_lowercase())
                        .then_with(|| left.agent_type.cmp(&right.agent_type))
                });

                rows.push(UiNode::styled_text(
                    agent_group_header(*source, &group_agents),
                    TextStyle::dim(),
                ));
                for (index, agent) in group_agents {
                    rows.push(agent.render_list_item(self.selected == Some(index)));
                }
                rows.push(UiNode::EmptyLine);
            }
            if matches!(rows.last(), Some(UiNode::EmptyLine)) {
                rows.pop();
            }
        }

        UiNode::column(rows)
    }
}

fn agent_group_header(
    source: ResolvedAgentSource,
    group_agents: &[(usize, &ResolvedAgentListItem)],
) -> String {
    let mut header = source.group_label().to_string();
    if source != ResolvedAgentSource::BuiltIn
        && let Some(base_dir) = group_agents
            .first()
            .and_then(|(_, agent)| agent.base_dir.as_deref())
            .filter(|base_dir| !base_dir.is_empty())
    {
        header.push_str(&format!(" ({base_dir})"));
    }
    header
}

fn empty_agents_messages() -> &'static [&'static str] {
    &[
        "No agents found. Create specialized subagents that Poem can delegate to.",
        "Each subagent has its own context window, custom system prompt, and specific tools.",
        "Try creating: Code Reviewer, Code Simplifier, Security Reviewer, Tech Lead, or UX Reviewer.",
    ]
}

fn resolved_agent_source_groups() -> &'static [ResolvedAgentSource] {
    &[
        ResolvedAgentSource::UserSettings,
        ResolvedAgentSource::ProjectSettings,
        ResolvedAgentSource::LocalSettings,
        ResolvedAgentSource::PolicySettings,
        ResolvedAgentSource::Plugin,
        ResolvedAgentSource::FlagSettings,
        ResolvedAgentSource::BuiltIn,
    ]
}

impl AgentListItem {
    /// 创建 Agent 列表项。
    pub fn new(config: AgentConfig, status: AgentStatus) -> Self {
        Self {
            config,
            status,
            completed_tasks: 0,
            last_activity: None,
        }
    }

    /// 渲染列表项。
    pub fn render_list_item(&self, selected: bool) -> UiNode {
        let pointer = if selected { "> " } else { "  " };
        let style = TextStyle::color(self.status.color());
        UiNode::styled_text(
            format!(
                "{pointer}{} ({}) [{}] tasks:{}",
                self.config.name,
                self.config.agent_type.as_str(),
                self.status.as_str(),
                self.completed_tasks,
            ),
            style,
        )
    }

    /// 渲染详情。
    pub fn render_detail(&self) -> UiNode {
        let mut rows = Vec::new();

        rows.push(UiNode::row(vec![
            UiNode::styled_text(&self.config.name, TextStyle::bold()),
            UiNode::text("  "),
            UiNode::styled_text(
                format!("[{}]", self.status.as_str()),
                TextStyle::color(self.status.color()),
            ),
        ]));

        rows.push(UiNode::text(format!(
            "type: {}",
            self.config.agent_type.as_str()
        )));
        rows.push(UiNode::text(format!("model: {}", self.config.model)));
        rows.push(UiNode::text(format!("tasks: {}", self.completed_tasks)));

        if let Some(activity) = &self.last_activity {
            rows.push(UiNode::text(format!("last: {activity}")));
        }

        if !self.config.tools.is_empty() {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(t("agents.tools"), TextStyle::bold()));
            for tool in &self.config.tools {
                rows.push(UiNode::text(format!("  • {tool}")));
            }
        }

        if let Some(prompt) = &self.config.system_prompt {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                t("agents.systemPrompt"),
                TextStyle::bold(),
            ));
            // 显示前几行
            for line in prompt.lines().take(5) {
                rows.push(UiNode::styled_text(format!("  {line}"), TextStyle::dim()));
            }
            if prompt.lines().count() > 5 {
                rows.push(UiNode::styled_text("  ...", TextStyle::dim()));
            }
        }

        if let Some(temp) = self.config.temperature {
            rows.push(UiNode::text(format!("temperature: {temp}")));
        }
        if let Some(max) = self.config.max_tokens {
            rows.push(UiNode::text(format!("max_tokens: {max}")));
        }

        UiNode::column(rows)
    }
}

/// Agent 列表状态。
#[derive(Debug, Clone, PartialEq)]
pub struct AgentListState {
    /// Agent 列表。
    pub agents: Vec<AgentListItem>,
    /// 选中索引。
    pub selected: usize,
    /// 是否显示详情。
    pub show_detail: bool,
}

impl AgentListState {
    /// 创建 Agent 列表。
    pub fn new(agents: Vec<AgentListItem>) -> Result<Self, TuiError> {
        if agents.is_empty() {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.agentListEmpty"),
            });
        }
        Ok(Self {
            agents,
            selected: 0,
            show_detail: false,
        })
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        self.selected = (self.selected + 1).min(self.agents.len() - 1);
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 切换详情。
    pub fn toggle_detail(&mut self) {
        self.show_detail = !self.show_detail;
    }

    /// 返回当前 Agent。
    pub fn current(&self) -> Option<&AgentListItem> {
        self.agents.get(self.selected)
    }

    /// 渲染列表。
    pub fn render(&self) -> UiNode {
        let mut rows = vec![UiNode::styled_text(t("agents.title"), TextStyle::bold())];
        rows.push(UiNode::EmptyLine);

        for (i, agent) in self.agents.iter().enumerate() {
            rows.push(agent.render_list_item(i == self.selected));
        }

        if self.show_detail {
            rows.push(UiNode::EmptyLine);
            if let Some(agent) = self.current() {
                rows.push(agent.render_detail());
            }
        }

        UiNode::column(rows)
    }
}

/// Agent 编辑器状态。
#[derive(Debug, Clone, PartialEq)]
pub struct AgentEditorState {
    /// 当前配置。
    pub config: AgentConfig,
    /// 编辑中的字段索引。
    pub field_index: usize,
    /// 是否已修改。
    pub dirty: bool,
    /// 可编辑字段列表。
    pub fields: Vec<String>,
}

impl AgentEditorState {
    /// 创建编辑器。
    pub fn new(config: AgentConfig) -> Self {
        let fields = vec![
            "name".to_string(),
            "model".to_string(),
            "temperature".to_string(),
            "max_tokens".to_string(),
        ];
        Self {
            config,
            field_index: 0,
            dirty: false,
            fields,
        }
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        self.field_index = (self.field_index + 1).min(self.fields.len() - 1);
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        self.field_index = self.field_index.saturating_sub(1);
    }

    /// 渲染编辑器。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();

        rows.push(UiNode::styled_text(
            format!("Editing: {}", self.config.name),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        for (i, field) in self.fields.iter().enumerate() {
            let pointer = if i == self.field_index { "> " } else { "  " };
            let value = match field.as_str() {
                "name" => self.config.name.clone(),
                "model" => self.config.model.clone(),
                "temperature" => self
                    .config
                    .temperature
                    .map(|t| format!("{t}"))
                    .unwrap_or_else(|| "default".to_string()),
                "max_tokens" => self
                    .config
                    .max_tokens
                    .map(|t| format!("{t}"))
                    .unwrap_or_else(|| "default".to_string()),
                _ => String::new(),
            };
            let style = if i == self.field_index {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            rows.push(UiNode::styled_text(
                format!("{pointer}{field}: {value}"),
                style,
            ));
        }

        if self.dirty {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                poem_i18n::t("tui.text.0f9e82fbd96d"),
                TextStyle::color(TuiColor::Warning),
            ));
        }

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_agents() -> Vec<AgentListItem> {
        vec![
            AgentListItem::new(
                AgentConfig::new("Main", AgentType::General, "model not selected"),
                AgentStatus::Idle,
            ),
            AgentListItem::new(
                AgentConfig::new("Planner", AgentType::Planner, "model not selected")
                    .with_tools(vec!["think".to_string(), "plan".to_string()]),
                AgentStatus::Running,
            ),
            AgentListItem::new(
                AgentConfig::new("Coder", AgentType::Coder, "model not selected")
                    .with_system_prompt("You are a coding assistant."),
                AgentStatus::Idle,
            ),
        ]
    }

    #[test]
    fn agent_type_display() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(AgentType::General.as_str(), "general");
        assert_eq!(AgentType::Planner.as_str(), "planner");
    }

    #[test]
    fn agent_status_display() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(AgentStatus::Running.as_str(), "running");
        assert_eq!(AgentStatus::Running.icon(), "●");
    }

    #[test]
    fn agent_list_item_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let agents = sample_agents();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&agents[0].render_list_item(false));
        assert!(output.contains("Main"));
        assert!(output.contains("general"));
    }

    #[test]
    fn agent_detail_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut agent = AgentListItem::new(
            AgentConfig::new("Coder", AgentType::Coder, "model not selected")
                .with_system_prompt("You are a coding assistant.")
                .with_tools(vec!["read".to_string(), "write".to_string()]),
            AgentStatus::Idle,
        );
        agent.completed_tasks = 5;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&agent.render_detail());
        assert!(output.contains("Coder"));
        assert!(output.contains("model not selected"));
        assert!(!output.contains("poem-mock"));
        assert!(output.contains("read"));
        assert!(output.contains("coding assistant"));
        assert!(output.contains("tasks: 5"));
    }

    #[test]
    fn resolved_agent_list_item_formats_model_memory_and_shadow_like_ts_agents_list() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let agent = ResolvedAgentListItem::new("reviewer", ResolvedAgentSource::ProjectSettings)
            .with_model("sonnet")
            .with_memory("project")
            .with_overridden_by(ResolvedAgentSource::LocalSettings);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&agent.render_list_item(false));

        assert_eq!(agent.display_text(), "reviewer · sonnet · project memory");
        assert!(output.contains("reviewer · sonnet · project memory"));
        assert!(output.contains("shadowed by local"));
        assert!(agent.is_dimmed());
    }

    #[test]
    fn resolved_agent_list_item_defaults_missing_model_to_inherit_like_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let agent = ResolvedAgentListItem::new("writer", ResolvedAgentSource::UserSettings);

        assert_eq!(agent.display_model(), Some("inherit"));
        assert_eq!(agent.display_text(), "writer · inherit");
    }

    #[test]
    fn resolved_agent_list_renders_groups_in_ts_order_and_sorts_each_group() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = ResolvedAgentListState::new(vec![
            ResolvedAgentListItem::new("zeta", ResolvedAgentSource::BuiltIn),
            ResolvedAgentListItem::new("beta", ResolvedAgentSource::UserSettings)
                .with_model("haiku"),
            ResolvedAgentListItem::new("Alpha", ResolvedAgentSource::UserSettings),
            ResolvedAgentListItem::new("reviewer", ResolvedAgentSource::ProjectSettings)
                .with_model("sonnet")
                .with_memory("project"),
        ]);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&state.render());

        let user_pos = output.find("User agents").unwrap();
        let project_pos = output.find("Project agents").unwrap();
        let built_in_pos = output.find("Built-in agents").unwrap();
        assert!(user_pos < project_pos);
        assert!(project_pos < built_in_pos);
        assert!(output.find("Alpha · inherit").unwrap() < output.find("beta · haiku").unwrap());
        assert!(output.contains("reviewer · sonnet · project memory"));
        assert!(output.contains("zeta · inherit"));
    }

    #[test]
    fn resolved_agent_list_navigation_matches_ts_create_first_and_skips_builtins() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ResolvedAgentListState::new(vec![
            ResolvedAgentListItem::new("builtin", ResolvedAgentSource::BuiltIn),
            ResolvedAgentListItem::new("user", ResolvedAgentSource::UserSettings),
            ResolvedAgentListItem::new("project", ResolvedAgentSource::ProjectSettings),
        ])
        .with_create_new();

        assert!(state.create_new_selected);
        assert_eq!(state.selected, None);

        state.move_down();
        assert_eq!(state.selected, Some(1));
        assert!(!state.create_new_selected);

        state.move_down();
        assert_eq!(state.selected, Some(2));

        state.move_down();
        assert!(state.create_new_selected);
        assert_eq!(state.selected, None);

        state.move_up();
        assert_eq!(state.selected, Some(2));
    }

    #[test]
    fn resolved_agent_list_builtins_are_visible_but_not_selectable_like_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ResolvedAgentListState::new(vec![
            ResolvedAgentListItem::new("general-purpose", ResolvedAgentSource::BuiltIn),
            ResolvedAgentListItem::new("statusline-setup", ResolvedAgentSource::BuiltIn)
                .with_model("sonnet"),
        ]);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        assert_eq!(state.selected, None);
        state.move_down();
        assert_eq!(state.selected, None);

        let output = renderer.render(&state.render());
        assert!(output.contains("Built-in agents (always available)"));
        assert!(output.contains("general-purpose · inherit"));
        assert!(output.contains("statusline-setup · sonnet"));
        assert!(!output.contains("> general-purpose"));
    }

    #[test]
    fn resolved_agent_list_renders_ts_latest_change_base_dir_and_empty_state_copy() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = ResolvedAgentListState::new(vec![
            ResolvedAgentListItem::new("reviewer", ResolvedAgentSource::ProjectSettings)
                .with_base_dir(".poem/agents"),
        ]);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output =
            renderer.render(&state.render_with_latest_change(Some("Deleted agent: writer")));

        assert!(output.contains("Deleted agent: writer"));
        assert!(output.contains("Project agents (.poem/agents)"));

        let empty = ResolvedAgentListState::new(Vec::new()).with_create_new();
        let empty_output = renderer.render(&empty.render());
        assert!(
            empty_output.contains(
                "No agents found. Create specialized subagents that Poem can delegate to."
            )
        );
        assert!(empty_output.contains(
            "Each subagent has its own context window, custom system prompt, and specific tools."
        ));
        assert!(empty_output.contains(
            "Try creating: Code Reviewer, Code Simplifier, Security Reviewer, Tech Lead, or UX Reviewer."
        ));
    }

    #[test]
    fn agent_list_navigation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = AgentListState::new(sample_agents()).unwrap();
        assert_eq!(state.selected, 0);
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn agent_list_render_snapshot() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = AgentListState::new(sample_agents()).unwrap();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains(t("agents.title").as_str()));
        assert!(output.contains("Main"));
        assert!(output.contains("Planner"));
    }

    #[test]
    fn agent_list_rejects_empty() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert!(AgentListState::new(vec![]).is_err());
    }

    #[test]
    fn agent_editor_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let config = AgentConfig::new("Test", AgentType::General, "model-1");
        let editor = AgentEditorState::new(config);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&editor.render());
        assert!(output.contains("Editing: Test"));
        assert!(output.contains("name:"));
        assert!(output.contains("model:"));
    }

    #[test]
    fn agent_editor_navigation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let config = AgentConfig::new("Test", AgentType::General, "model-1");
        let mut editor = AgentEditorState::new(config);
        assert_eq!(editor.field_index, 0);
        editor.move_down();
        assert_eq!(editor.field_index, 1);
    }
}
