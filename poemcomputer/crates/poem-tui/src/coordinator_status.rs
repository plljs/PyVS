//! 协调 Agent 状态组件。
//!
//! 提供多 Agent 协调的状态显示。

use crate::{TextStyle, TuiColor, UiNode};

/// Agent 状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentStatusType {
    /// 空闲。
    Idle,
    /// 工作中。
    Working,
    /// 等待。
    Waiting,
    /// 错误。
    Error,
    /// 完成。
    Done,
}

impl AgentStatusType {
    /// 返回颜色。
    pub fn color(self) -> TuiColor {
        match self {
            AgentStatusType::Idle => TuiColor::Dim,
            AgentStatusType::Working => TuiColor::Suggestion,
            AgentStatusType::Waiting => TuiColor::Warning,
            AgentStatusType::Error => TuiColor::Error,
            AgentStatusType::Done => TuiColor::Success,
        }
    }

    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            AgentStatusType::Idle => "Idle",
            AgentStatusType::Working => "Working",
            AgentStatusType::Waiting => "Waiting",
            AgentStatusType::Error => "Error",
            AgentStatusType::Done => "Done",
        }
    }

    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            AgentStatusType::Idle => "○",
            AgentStatusType::Working => "●",
            AgentStatusType::Waiting => "◐",
            AgentStatusType::Error => "✗",
            AgentStatusType::Done => "✓",
        }
    }
}

/// 协调 Agent 状态。
#[derive(Debug, Clone, PartialEq)]
pub struct CoordinatorAgentStatus {
    /// Agent 名称。
    pub name: String,
    /// 状态。
    pub status: AgentStatusType,
    /// 当前任务。
    pub current_task: Option<String>,
    /// 已完成任务数。
    pub completed_tasks: usize,
    /// 总任务数。
    pub total_tasks: usize,
}

impl CoordinatorAgentStatus {
    /// 创建。
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: AgentStatusType::Idle,
            current_task: None,
            completed_tasks: 0,
            total_tasks: 0,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let mut parts = vec![
            UiNode::styled_text(
                format!("{} ", self.status.icon()),
                TextStyle::color(self.status.color()),
            ),
            UiNode::styled_text(&self.name, TextStyle::default()),
            UiNode::styled_text(
                format!(" [{}]", poem_i18n::t_label(self.status.label())),
                TextStyle::color(self.status.color()),
            ),
        ];

        if let Some(ref task) = self.current_task {
            parts.push(UiNode::styled_text(
                format!(" - {}", task),
                TextStyle::dim(),
            ));
        }

        if self.total_tasks > 0 {
            parts.push(UiNode::styled_text(
                format!(" ({}/{})", self.completed_tasks, self.total_tasks),
                TextStyle::dim(),
            ));
        }

        UiNode::row(parts)
    }
}

/// 协调器状态。
#[derive(Debug, Clone, PartialEq)]
pub struct CoordinatorState {
    /// Agent 列表。
    pub agents: Vec<CoordinatorAgentStatus>,
    /// 是否展开。
    pub expanded: bool,
}

impl CoordinatorState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            agents: Vec::new(),
            expanded: false,
        }
    }

    /// 活跃 Agent 数。
    pub fn active_count(&self) -> usize {
        self.agents
            .iter()
            .filter(|a| a.status == AgentStatusType::Working)
            .count()
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if self.agents.is_empty() {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();

        let toggle = if self.expanded { "▼" } else { "▶" };
        rows.push(UiNode::row(vec![
            UiNode::styled_text(format!("{} Agents", toggle), TextStyle::bold()),
            UiNode::styled_text(
                format!(" ({} active)", self.active_count()),
                TextStyle::dim(),
            ),
        ]));

        if self.expanded {
            for agent in &self.agents {
                rows.push(agent.render());
            }
        }

        UiNode::column(rows)
    }
}

impl Default for CoordinatorState {
    fn default() -> Self {
        Self::new()
    }
}

/// 用户中断消息。
#[derive(Debug, Clone, PartialEq)]
pub struct InterruptedByUserState {
    /// 是否显示。
    pub visible: bool,
    /// 中断时间。
    pub timestamp: String,
}

impl InterruptedByUserState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            visible: false,
            timestamp: String::new(),
        }
    }

    /// 显示。
    pub fn show(&mut self, timestamp: impl Into<String>) {
        self.visible = true;
        self.timestamp = timestamp.into();
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.visible {
            return UiNode::EmptyLine;
        }

        UiNode::row(vec![
            UiNode::styled_text("⚡ ", TextStyle::color(TuiColor::Warning)),
            UiNode::styled_text(
                poem_i18n::t("tui.text.1fe252d5367c"),
                TextStyle::color(TuiColor::Warning),
            ),
            if !self.timestamp.is_empty() {
                UiNode::styled_text(format!(" ({})", self.timestamp), TextStyle::dim())
            } else {
                UiNode::text("")
            },
        ])
    }
}

impl Default for InterruptedByUserState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_status_type() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(AgentStatusType::Working.label(), "Working");
        assert_eq!(AgentStatusType::Done.icon(), "✓");
    }

    #[test]
    fn coordinator_agent() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut agent = CoordinatorAgentStatus::new("worker-1");
        agent.status = AgentStatusType::Working;
        agent.current_task = Some("Processing".to_string());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&agent.render());
        assert!(output.contains("worker-1"));
        assert!(output.contains("Working"));
    }

    #[test]
    fn coordinator_state() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CoordinatorState::new();
        state.agents.push(CoordinatorAgentStatus::new("a1"));
        state.agents.push(CoordinatorAgentStatus::new("a2"));
        state.expanded = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Agents"));
        assert!(output.contains("a1"));
    }

    #[test]
    fn interrupted_by_user() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = InterruptedByUserState::new();
        state.show("10:30:00");
        assert!(state.visible);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Interrupted"));
    }
}
