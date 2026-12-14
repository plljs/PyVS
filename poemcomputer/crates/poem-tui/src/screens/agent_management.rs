//! Agent 管理屏幕。
//!
//! 本模块对齐 TS Agent 管理页面，提供 Agent 列表和配置管理。

use crate::agents::{AgentConfig, AgentStatus, AgentType};
use crate::{KeyCode, KeyEvent, TextStyle, TuiColor, UiNode, pane};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// Agent 列表条目。
#[derive(Debug, Clone, PartialEq)]
pub struct AgentListEntry {
    /// Agent 配置。
    pub config: AgentConfig,
    /// 当前状态。
    pub status: AgentStatus,
    /// 活跃任务数。
    pub active_tasks: usize,
}

impl AgentListEntry {
    /// 创建 Agent 列表条目。
    pub fn new(config: AgentConfig, status: AgentStatus) -> Self {
        Self {
            config,
            status,
            active_tasks: 0,
        }
    }

    /// 设置活跃任务数。
    pub fn with_active_tasks(mut self, count: usize) -> Self {
        self.active_tasks = count;
        self
    }
}

/// Agent 管理屏幕状态。
#[derive(Debug, Clone, PartialEq)]
pub struct AgentManagementState {
    /// Agent 列表。
    pub agents: Vec<AgentListEntry>,
    /// 选中索引。
    pub selected: usize,
    /// 是否显示详情。
    pub show_detail: bool,
    /// 是否显示编辑模式。
    pub edit_mode: bool,
}

impl AgentManagementState {
    /// 创建 Agent 管理屏幕。
    pub fn new(agents: Vec<AgentListEntry>) -> Self {
        Self {
            agents,
            selected: 0,
            show_detail: false,
            edit_mode: false,
        }
    }

    /// 示例数据。
    pub fn sample() -> Self {
        Self::new(vec![
            AgentListEntry::new(
                AgentConfig::new("coder", AgentType::Coder, "claude-sonnet-4-6")
                    .with_system_prompt("You are a coding assistant")
                    .with_tools(vec!["bash".to_string(), "read_file".to_string()]),
                AgentStatus::Running,
            )
            .with_active_tasks(2),
            AgentListEntry::new(
                AgentConfig::new("tester", AgentType::Tester, "claude-haiku-4-5"),
                AgentStatus::Idle,
            ),
            AgentListEntry::new(
                AgentConfig::new("reviewer", AgentType::Reviewer, "claude-sonnet-4-6"),
                AgentStatus::Idle,
            ),
            AgentListEntry::new(
                AgentConfig::new("planner", AgentType::Planner, "claude-opus-4-6"),
                AgentStatus::Disabled,
            ),
        ])
    }

    /// 当前 Agent。
    pub fn current_agent(&self) -> Option<&AgentListEntry> {
        self.agents.get(self.selected)
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.agents.len() {
            self.selected += 1;
        }
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    /// 切换详情面板。
    pub fn toggle_detail(&mut self) {
        self.show_detail = !self.show_detail;
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        if self.edit_mode {
            // 编辑模式下的按键由外部处理
            return;
        }
        match event.code {
            KeyCode::Up => self.move_up(),
            KeyCode::Down => self.move_down(),
            KeyCode::Enter | KeyCode::Char('d') => self.toggle_detail(),
            KeyCode::Char('e') => {
                self.edit_mode = true;
            }
            _ => {}
        }
    }

    /// 渲染 Agent 管理屏幕。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染 Agent 管理屏幕。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![UiNode::styled_text(
            catalog.t(locale, "agentManagement.title"),
            TextStyle::bold(),
        )];
        rows.push(UiNode::EmptyLine);

        if self.agents.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "agentManagement.empty"),
                TextStyle::dim(),
            ));
        } else {
            for (i, entry) in self.agents.iter().enumerate() {
                let selected = i == self.selected;
                let pointer = if selected { "> " } else { "  " };
                let status_style = TextStyle::color(entry.status.color());
                let row_style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };

                let tasks = if entry.active_tasks > 0 {
                    let count = entry.active_tasks.to_string();
                    catalog.t_with_params(
                        locale,
                        "agentManagement.activeTasks",
                        &[("count", &count)],
                    )
                } else {
                    String::new()
                };
                let agent_type = agent_type_label_for_locale(entry.config.agent_type, locale);

                rows.push(UiNode::row(vec![
                    UiNode::text(pointer),
                    UiNode::styled_text(entry.status.icon(), status_style),
                    UiNode::text(" "),
                    UiNode::styled_text(
                        format!(
                            "{} [{}] {}{}",
                            entry.config.name, agent_type, entry.config.model, tasks,
                        ),
                        row_style,
                    ),
                ]));
            }
        }

        // 详情面板
        if self.show_detail
            && let Some(entry) = self.current_agent()
        {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                catalog.t(locale, "agentManagement.detailHeader"),
                TextStyle::dim(),
            ));
            rows.push(UiNode::text(catalog.t_with_params(
                locale,
                "agentManagement.detail.name",
                &[("name", &entry.config.name)],
            )));
            let agent_type = agent_type_label_for_locale(entry.config.agent_type, locale);
            rows.push(UiNode::text(catalog.t_with_params(
                locale,
                "agentManagement.detail.type",
                &[("type", &agent_type)],
            )));
            rows.push(UiNode::text(catalog.t_with_params(
                locale,
                "agentManagement.detail.model",
                &[("model", &entry.config.model)],
            )));
            let status = agent_status_label_for_locale(entry.status, locale);
            rows.push(UiNode::text(catalog.t_with_params(
                locale,
                "agentManagement.detail.status",
                &[("status", &status)],
            )));

            if let Some(prompt) = &entry.config.system_prompt {
                let prompt_preview = prompt.chars().take(50).collect::<String>();
                rows.push(UiNode::text(catalog.t_with_params(
                    locale,
                    "agentManagement.detail.systemPrompt",
                    &[("prompt", &prompt_preview)],
                )));
            }

            if !entry.config.tools.is_empty() {
                let tools = entry.config.tools.join(", ");
                rows.push(UiNode::text(catalog.t_with_params(
                    locale,
                    "agentManagement.detail.tools",
                    &[("tools", &tools)],
                )));
            }

            if let Some(temp) = entry.config.temperature {
                let temperature = temp.to_string();
                rows.push(UiNode::text(catalog.t_with_params(
                    locale,
                    "agentManagement.detail.temperature",
                    &[("temperature", &temperature)],
                )));
            }
            if let Some(tokens) = entry.config.max_tokens {
                let max_tokens = tokens.to_string();
                rows.push(UiNode::text(catalog.t_with_params(
                    locale,
                    "agentManagement.detail.maxTokens",
                    &[("max_tokens", &max_tokens)],
                )));
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            catalog.t(locale, "agentManagement.footer"),
            TextStyle::dim(),
        ));

        pane(rows)
    }
}

fn agent_type_label_for_locale(agent_type: AgentType, locale: Locale) -> String {
    let catalog = I18nCatalog::builtin();
    match agent_type {
        AgentType::General => catalog.t(locale, "agentManagement.type.general"),
        AgentType::Planner => catalog.t(locale, "agentManagement.type.planner"),
        AgentType::Coder => catalog.t(locale, "agentManagement.type.coder"),
        AgentType::Tester => catalog.t(locale, "agentManagement.type.tester"),
        AgentType::Reviewer => catalog.t(locale, "agentManagement.type.reviewer"),
        AgentType::Custom => catalog.t(locale, "agentManagement.type.custom"),
    }
}

fn agent_status_label_for_locale(status: AgentStatus, locale: Locale) -> String {
    let catalog = I18nCatalog::builtin();
    match status {
        AgentStatus::Idle => catalog.t(locale, "agentManagement.status.idle"),
        AgentStatus::Running => catalog.t(locale, "agentManagement.status.running"),
        AgentStatus::Error => catalog.t(locale, "agentManagement.status.error"),
        AgentStatus::Disabled => catalog.t(locale, "agentManagement.status.disabled"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_management_render() {
        let state = AgentManagementState::sample();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Agents"));
        assert!(output.contains("coder"));
        assert!(output.contains("tester"));
    }

    #[test]
    fn agent_management_render_uses_chinese_locale() {
        let mut state = AgentManagementState::sample();
        state.toggle_detail();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 24).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::Zh));
        assert!(output.contains("代理"));
        assert!(output.contains("编码"));
        assert!(output.contains("详情"));
        assert!(output.contains("状态"));
    }

    #[test]
    fn agent_management_navigation() {
        let mut state = AgentManagementState::sample();
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn agent_management_detail() {
        let mut state = AgentManagementState::sample();
        state.toggle_detail();
        assert!(state.show_detail);

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 24).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Detail"));
        assert!(output.contains("claude-sonnet-4-6"));
    }

    #[test]
    fn agent_management_edit_mode() {
        let mut state = AgentManagementState::sample();
        state.apply_key(&KeyEvent::char('e'));
        assert!(state.edit_mode);
    }

    #[test]
    fn agent_status_display() {
        assert_eq!(AgentStatus::Running.icon(), "●");
        assert_eq!(AgentStatus::Idle.as_str(), "idle");
    }

    #[test]
    fn agent_type_display() {
        assert_eq!(AgentType::Coder.as_str(), "coder");
        assert_eq!(AgentType::Tester.as_str(), "tester");
    }
}
