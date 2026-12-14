//! Agent 创建向导组件。
//!
//! 提供 Agent 创建向导的各个步骤和状态管理。

use crate::{TextStyle, TuiColor, UiNode};

/// Agent 向导步骤。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentWizardStep {
    /// 选择类型。
    Type,
    /// 输入名称。
    Name,
    /// 输入描述。
    Description,
    /// 选择模型。
    Model,
    /// 选择颜色。
    Color,
    /// 选择工具。
    Tools,
    /// 输入提示词。
    Prompt,
    /// 选择位置。
    Location,
    /// 选择记忆。
    Memory,
    /// 确认创建。
    Confirm,
    /// 生成中。
    Generate,
}

impl AgentWizardStep {
    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            AgentWizardStep::Type => "Type",
            AgentWizardStep::Name => "Name",
            AgentWizardStep::Description => "Description",
            AgentWizardStep::Model => "Model",
            AgentWizardStep::Color => "Color",
            AgentWizardStep::Tools => "Tools",
            AgentWizardStep::Prompt => "Prompt",
            AgentWizardStep::Location => "Location",
            AgentWizardStep::Memory => "Memory",
            AgentWizardStep::Confirm => "Confirm",
            AgentWizardStep::Generate => "Generate",
        }
    }

    /// 返回步骤编号。
    pub fn index(self) -> usize {
        match self {
            AgentWizardStep::Type => 0,
            AgentWizardStep::Name => 1,
            AgentWizardStep::Description => 2,
            AgentWizardStep::Model => 3,
            AgentWizardStep::Color => 4,
            AgentWizardStep::Tools => 5,
            AgentWizardStep::Prompt => 6,
            AgentWizardStep::Location => 7,
            AgentWizardStep::Memory => 8,
            AgentWizardStep::Confirm => 9,
            AgentWizardStep::Generate => 10,
        }
    }
}

/// 所有向导步骤。
const ALL_STEPS: &[AgentWizardStep] = &[
    AgentWizardStep::Type,
    AgentWizardStep::Name,
    AgentWizardStep::Description,
    AgentWizardStep::Model,
    AgentWizardStep::Color,
    AgentWizardStep::Tools,
    AgentWizardStep::Prompt,
    AgentWizardStep::Location,
    AgentWizardStep::Memory,
    AgentWizardStep::Confirm,
    AgentWizardStep::Generate,
];

/// Agent 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentType {
    /// 自定义 Agent。
    Custom,
    /// 子 Agent。
    SubAgent,
    /// 协调器。
    Coordinator,
}

impl AgentType {
    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            AgentType::Custom => "Custom Agent",
            AgentType::SubAgent => "Sub Agent",
            AgentType::Coordinator => "Coordinator",
        }
    }

    /// 返回描述。
    pub fn description(self) -> &'static str {
        match self {
            AgentType::Custom => "A custom agent with specific tools and behavior",
            AgentType::SubAgent => "A child agent that works under a coordinator",
            AgentType::Coordinator => "An agent that manages other agents",
        }
    }
}

/// Agent 创建向导状态。
#[derive(Debug, Clone, PartialEq)]
pub struct CreateAgentWizardState {
    /// 当前步骤。
    pub step: AgentWizardStep,
    /// Agent 类型。
    pub agent_type: AgentType,
    /// Agent 名称。
    pub name: String,
    /// Agent 描述。
    pub description: String,
    /// 选择的模型。
    pub model: String,
    /// 选择的颜色。
    pub color: String,
    /// 选择的工具。
    pub tools: Vec<String>,
    /// 工具选中状态。
    pub tool_selected: Vec<bool>,
    /// 工具光标。
    pub tool_cursor: usize,
    /// 提示词。
    pub prompt: String,
    /// 位置路径。
    pub location: String,
    /// 记忆内容。
    pub memory: String,
    /// 是否打开。
    pub open: bool,
    /// 类型选择光标。
    pub type_cursor: usize,
    /// 颜色选择光标。
    pub color_cursor: usize,
    /// 是否正在生成。
    pub generating: bool,
    /// 生成进度（0-100）。
    pub generate_progress: usize,
}

impl CreateAgentWizardState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            step: AgentWizardStep::Type,
            agent_type: AgentType::Custom,
            name: String::new(),
            description: String::new(),
            model: poem_utils::model_registry::default_model_id().to_string(),
            color: "blue".to_string(),
            tools: Vec::new(),
            tool_selected: Vec::new(),
            tool_cursor: 0,
            prompt: String::new(),
            location: String::new(),
            memory: String::new(),
            open: false,
            type_cursor: 0,
            color_cursor: 0,
            generating: false,
            generate_progress: 0,
        }
    }

    /// 前进到下一步。
    pub fn next_step(&mut self) {
        let idx = self.step.index();
        if idx + 1 < ALL_STEPS.len() {
            self.step = ALL_STEPS[idx + 1];
        }
    }

    /// 返回上一步。
    pub fn prev_step(&mut self) {
        let idx = self.step.index();
        if idx > 0 {
            self.step = ALL_STEPS[idx - 1];
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();

        // 进度条
        let progress = format!(
            "Step {}/{}: {}",
            self.step.index() + 1,
            ALL_STEPS.len(),
            poem_i18n::t_label(self.step.label())
        );
        rows.push(UiNode::styled_text(progress, TextStyle::bold()));
        rows.push(UiNode::EmptyLine);

        // 当前步骤内容
        match self.step {
            AgentWizardStep::Type => {
                rows.push(UiNode::styled_text(
                    poem_i18n::t("tui.text.454b7041cce4"),
                    TextStyle::default(),
                ));
                rows.push(UiNode::EmptyLine);
                let types = [
                    AgentType::Custom,
                    AgentType::SubAgent,
                    AgentType::Coordinator,
                ];
                for (i, t) in types.iter().enumerate() {
                    let selected = i == self.type_cursor;
                    let prefix = if selected { "> " } else { "  " };
                    let style = if selected {
                        TextStyle::color(TuiColor::Suggestion)
                    } else {
                        TextStyle::default()
                    };
                    rows.push(UiNode::row(vec![
                        UiNode::styled_text(prefix, style.clone()),
                        UiNode::styled_text(poem_i18n::t_label(t.label()), style),
                    ]));
                    rows.push(UiNode::styled_text(
                        format!("    {}", t.description()),
                        TextStyle::dim(),
                    ));
                }
            }
            AgentWizardStep::Name => {
                rows.push(UiNode::styled_text(
                    poem_i18n::t("tui.agentWizard.agentName"),
                    TextStyle::default(),
                ));
                rows.push(UiNode::styled_text(
                    if self.name.is_empty() {
                        poem_i18n::t("tui.label.846d0dc514b2")
                    } else {
                        self.name.clone()
                    },
                    if self.name.is_empty() {
                        TextStyle::dim()
                    } else {
                        TextStyle::default()
                    },
                ));
            }
            AgentWizardStep::Description => {
                rows.push(UiNode::styled_text(
                    poem_i18n::t("tui.agentWizard.description"),
                    TextStyle::default(),
                ));
                rows.push(UiNode::styled_text(
                    if self.description.is_empty() {
                        poem_i18n::t("tui.label.611f3914c6a8")
                    } else {
                        self.description.clone()
                    },
                    if self.description.is_empty() {
                        TextStyle::dim()
                    } else {
                        TextStyle::default()
                    },
                ));
            }
            AgentWizardStep::Model => {
                rows.push(UiNode::styled_text(
                    poem_i18n::t("tui.agentWizard.model"),
                    TextStyle::default(),
                ));
                rows.push(UiNode::styled_text(
                    &self.model,
                    TextStyle::color(TuiColor::Suggestion),
                ));
            }
            AgentWizardStep::Color => {
                rows.push(UiNode::styled_text(
                    poem_i18n::t("tui.agentWizard.color"),
                    TextStyle::default(),
                ));
                let colors = ["blue", "green", "red", "yellow", "purple", "cyan"];
                let color_icons = ["🔵", "🟢", "🔴", "🟡", "🟣", "🔵"];
                let row: Vec<UiNode> = colors
                    .iter()
                    .zip(color_icons.iter())
                    .enumerate()
                    .map(|(i, (_name, icon))| {
                        let selected = i == self.color_cursor;
                        let bracket = if selected { "[]" } else { "  " };
                        UiNode::styled_text(
                            format!("{bracket}{icon}{bracket} "),
                            if selected {
                                TextStyle::color(TuiColor::Suggestion)
                            } else {
                                TextStyle::default()
                            },
                        )
                    })
                    .collect();
                rows.push(UiNode::row(row));
            }
            AgentWizardStep::Tools => {
                rows.push(UiNode::styled_text(
                    poem_i18n::t("tui.agentWizard.selectTools"),
                    TextStyle::default(),
                ));
                rows.push(UiNode::EmptyLine);
                if self.tools.is_empty() {
                    rows.push(UiNode::styled_text(
                        poem_i18n::t("tui.mcp.toolList.empty"),
                        TextStyle::dim(),
                    ));
                } else {
                    for (i, tool) in self.tools.iter().enumerate() {
                        let selected = i == self.tool_cursor;
                        let checked = self.tool_selected.get(i).copied().unwrap_or(false);
                        let prefix = if selected { "> " } else { "  " };
                        let checkbox = if checked { "[x]" } else { "[ ]" };
                        let style = if selected {
                            TextStyle::color(TuiColor::Suggestion)
                        } else {
                            TextStyle::default()
                        };
                        rows.push(UiNode::row(vec![
                            UiNode::styled_text(prefix, style.clone()),
                            UiNode::styled_text(
                                checkbox,
                                if checked {
                                    TextStyle::color(TuiColor::Success)
                                } else {
                                    TextStyle::dim()
                                },
                            ),
                            UiNode::styled_text(" ", TextStyle::default()),
                            UiNode::styled_text(tool, style),
                        ]));
                    }
                }
            }
            AgentWizardStep::Prompt => {
                rows.push(UiNode::styled_text(
                    poem_i18n::t("tui.agentWizard.systemPrompt"),
                    TextStyle::default(),
                ));
                rows.push(UiNode::styled_text(
                    if self.prompt.is_empty() {
                        poem_i18n::t("tui.label.b5bc4359c182")
                    } else {
                        self.prompt.clone()
                    },
                    if self.prompt.is_empty() {
                        TextStyle::dim()
                    } else {
                        TextStyle::default()
                    },
                ));
            }
            AgentWizardStep::Location => {
                rows.push(UiNode::styled_text(
                    poem_i18n::t("tui.agentWizard.location"),
                    TextStyle::default(),
                ));
                rows.push(UiNode::styled_text(
                    if self.location.is_empty() {
                        poem_i18n::t("tui.label.0888222e3247")
                    } else {
                        self.location.clone()
                    },
                    if self.location.is_empty() {
                        TextStyle::dim()
                    } else {
                        TextStyle::default()
                    },
                ));
            }
            AgentWizardStep::Memory => {
                rows.push(UiNode::styled_text(
                    poem_i18n::t("tui.agentWizard.initialMemory"),
                    TextStyle::default(),
                ));
                rows.push(UiNode::styled_text(
                    if self.memory.is_empty() {
                        "(optional)"
                    } else {
                        &self.memory
                    },
                    if self.memory.is_empty() {
                        TextStyle::dim()
                    } else {
                        TextStyle::default()
                    },
                ));
            }
            AgentWizardStep::Confirm => {
                rows.push(UiNode::styled_text(
                    poem_i18n::t("tui.agentWizard.reviewCreate"),
                    TextStyle::bold(),
                ));
                rows.push(UiNode::EmptyLine);
                rows.push(UiNode::row(vec![
                    UiNode::styled_text(
                        poem_i18n::t("tui.permission.detail.fileWrite.type"),
                        TextStyle::dim(),
                    ),
                    UiNode::styled_text(
                        poem_i18n::t_label(self.agent_type.label()),
                        TextStyle::default(),
                    ),
                ]));
                rows.push(UiNode::row(vec![
                    UiNode::styled_text(poem_i18n::t("tui.agentWizard.name"), TextStyle::dim()),
                    UiNode::styled_text(&self.name, TextStyle::default()),
                ]));
                rows.push(UiNode::row(vec![
                    UiNode::styled_text(poem_i18n::t("tui.stats.model"), TextStyle::dim()),
                    UiNode::styled_text(&self.model, TextStyle::default()),
                ]));
                rows.push(UiNode::row(vec![
                    UiNode::styled_text(poem_i18n::t("tui.agents.detail.color"), TextStyle::dim()),
                    UiNode::styled_text(&self.color, TextStyle::default()),
                ]));
                let tool_count = self.tool_selected.iter().filter(|&&s| s).count();
                rows.push(UiNode::row(vec![
                    UiNode::styled_text(poem_i18n::t("tui.mcp.toolList.title"), TextStyle::dim()),
                    UiNode::styled_text(format!("{tool_count} selected"), TextStyle::default()),
                ]));
            }
            AgentWizardStep::Generate => {
                if self.generating {
                    rows.push(UiNode::styled_text(
                        poem_i18n::t("tui.agentWizard.creating"),
                        TextStyle::bold(),
                    ));
                    rows.push(UiNode::EmptyLine);
                    let bar_width = 30;
                    let filled = (self.generate_progress * bar_width) / 100;
                    let empty = bar_width - filled;
                    let bar = format!("[{}{}]", "█".repeat(filled), "░".repeat(empty));
                    rows.push(UiNode::styled_text(
                        format!("{bar} {}%", self.generate_progress),
                        TextStyle::color(TuiColor::Suggestion),
                    ));
                } else {
                    rows.push(UiNode::styled_text(
                        poem_i18n::t("tui.agentWizard.agentCreated"),
                        TextStyle::color(TuiColor::Success),
                    ));
                }
            }
        }

        UiNode::column(rows)
    }
}

impl Default for CreateAgentWizardState {
    fn default() -> Self {
        Self::new()
    }
}

/// Agent 向导导航页脚。
#[derive(Debug, Clone, PartialEq)]
pub struct WizardNavigationFooter {
    /// 当前步骤索引。
    pub current_step: usize,
    /// 总步骤数。
    pub total_steps: usize,
    /// 是否可以后退。
    pub can_go_back: bool,
    /// 是否可以前进。
    pub can_go_forward: bool,
}

impl WizardNavigationFooter {
    /// 创建。
    pub fn new(current_step: usize, total_steps: usize) -> Self {
        Self {
            current_step,
            total_steps,
            can_go_back: current_step > 0,
            can_go_forward: current_step < total_steps - 1,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let mut parts = Vec::new();

        if self.can_go_back {
            parts.push(UiNode::styled_text(
                poem_i18n::t("tui.agentWizard.back"),
                TextStyle::dim(),
            ));
        }
        parts.push(UiNode::styled_text("  ", TextStyle::default()));
        parts.push(UiNode::styled_text(
            format!("{}/{}", self.current_step + 1, self.total_steps),
            TextStyle::dim(),
        ));
        parts.push(UiNode::styled_text("  ", TextStyle::default()));
        if self.can_go_forward {
            parts.push(UiNode::styled_text(
                poem_i18n::t("tui.text.bcf0489a7b45"),
                TextStyle::color(TuiColor::Suggestion),
            ));
        } else {
            parts.push(UiNode::styled_text(
                poem_i18n::t("common.create"),
                TextStyle::color(TuiColor::Success),
            ));
        }

        UiNode::row(parts)
    }
}

/// 向导对话框布局。
#[derive(Debug, Clone, PartialEq)]
pub struct WizardDialogLayout {
    /// 标题。
    pub title: String,
    /// 是否打开。
    pub open: bool,
    /// 宽度。
    pub width: usize,
    /// 高度。
    pub height: usize,
}

impl WizardDialogLayout {
    /// 创建。
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            open: false,
            width: 60,
            height: 20,
        }
    }

    /// 渲染边框。
    pub fn render_border(&self) -> UiNode {
        let border = "─".repeat(self.width.saturating_sub(2));
        UiNode::column(vec![
            UiNode::styled_text(format!("┌{border}┐"), TextStyle::dim()),
            UiNode::styled_text(
                format!(
                    "│ {:<width$}│",
                    self.title,
                    width = self.width.saturating_sub(3)
                ),
                TextStyle::bold(),
            ),
            UiNode::styled_text(format!("├{border}┤"), TextStyle::dim()),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wizard_step_labels() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(AgentWizardStep::Type.label(), "Type");
        assert_eq!(AgentWizardStep::Confirm.index(), 9);
    }

    #[test]
    fn agent_type_display() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(AgentType::Custom.label(), "Custom Agent");
        assert!(!AgentType::Coordinator.description().is_empty());
    }

    #[test]
    fn create_wizard_navigation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CreateAgentWizardState::new();
        assert_eq!(state.step, AgentWizardStep::Type);
        state.next_step();
        assert_eq!(state.step, AgentWizardStep::Name);
        state.prev_step();
        assert_eq!(state.step, AgentWizardStep::Type);
    }

    #[test]
    fn wizard_navigation_footer() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let footer = WizardNavigationFooter::new(0, 10);
        assert!(footer.can_go_forward);
        assert!(!footer.can_go_back);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&footer.render());
        assert!(output.contains("1/10"));
    }

    #[test]
    fn wizard_dialog_layout() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let layout = WizardDialogLayout::new("Create Agent");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 3).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&layout.render_border());
        assert!(output.contains("Create Agent"));
    }
}
