//! Agent 详情和编辑器组件。
//!
//! 提供 Agent 的详细信息展示和编辑功能。

use crate::{TextStyle, TuiColor, UiNode};

/// Agent 详情状态。
#[derive(Debug, Clone, PartialEq)]
pub struct AgentDetailState {
    /// Agent 名称。
    pub name: String,
    /// Agent 描述。
    pub description: String,
    /// Agent 类型。
    pub agent_type: String,
    /// 系统提示。
    pub system_prompt: String,
    /// 模型。
    pub model: String,
    /// 工具列表。
    pub tools: Vec<String>,
    /// 是否展开系统提示。
    pub prompt_expanded: bool,
    /// 是否展开工具列表。
    pub tools_expanded: bool,
}

impl AgentDetailState {
    /// 创建。
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            agent_type: "default".to_string(),
            system_prompt: String::new(),
            model: String::new(),
            tools: Vec::new(),
            prompt_expanded: false,
            tools_expanded: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();

        rows.push(UiNode::row(vec![
            UiNode::styled_text(poem_i18n::t("tui.agent.agent"), TextStyle::bold()),
            UiNode::styled_text(&self.name, TextStyle::color(TuiColor::Suggestion)),
        ]));
        rows.push(UiNode::styled_text(&self.description, TextStyle::default()));
        rows.push(UiNode::EmptyLine);

        if !self.model.is_empty() {
            rows.push(UiNode::row(vec![
                UiNode::styled_text(poem_i18n::t("tui.stats.model"), TextStyle::dim()),
                UiNode::styled_text(&self.model, TextStyle::default()),
            ]));
        }

        if !self.tools.is_empty() {
            let toggle = if self.tools_expanded { "▼" } else { "▶" };
            rows.push(UiNode::row(vec![UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.dd5c0e353de1",
                    &[
                        ("p0", &format!("{}", toggle)),
                        ("p1", &format!("{}", self.tools.len())),
                    ],
                ),
                TextStyle::dim(),
            )]));
            if self.tools_expanded {
                for tool in &self.tools {
                    rows.push(UiNode::styled_text(
                        format!("  • {}", tool),
                        TextStyle::default(),
                    ));
                }
            }
        }

        UiNode::column(rows)
    }
}

/// 颜色选择器。
#[derive(Debug, Clone, PartialEq)]
pub struct ColorPickerState {
    /// 可用颜色。
    pub colors: Vec<(&'static str, &'static str)>,
    /// 当前选中索引。
    pub selected: usize,
    /// 是否打开。
    pub open: bool,
}

impl ColorPickerState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            colors: vec![
                ("red", "🔴"),
                ("green", "🟢"),
                ("blue", "🔵"),
                ("yellow", "🟡"),
                ("purple", "🟣"),
                ("orange", "🟠"),
                ("gray", "⚪"),
                ("black", "⚫"),
            ],
            selected: 0,
            open: false,
        }
    }

    /// 当前颜色。
    pub fn current(&self) -> Option<&str> {
        self.colors.get(self.selected).map(|(name, _)| *name)
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.agent.selectColor"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        let mut row_parts = Vec::new();
        for (i, (_name, icon)) in self.colors.iter().enumerate() {
            let selected = i == self.selected;
            let prefix = if selected { "[" } else { " " };
            let suffix = if selected { "]" } else { " " };
            row_parts.push(UiNode::styled_text(
                format!("{}{}{}", prefix, icon, suffix),
                if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                },
            ));
            row_parts.push(UiNode::styled_text(" ", TextStyle::default()));

            if (i + 1) % 4 == 0 {
                rows.push(UiNode::row(std::mem::take(&mut row_parts)));
            }
        }
        if !row_parts.is_empty() {
            rows.push(UiNode::row(row_parts));
        }

        UiNode::column(rows)
    }
}

impl Default for ColorPickerState {
    fn default() -> Self {
        Self::new()
    }
}

/// 工具选择器。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolSelectorState {
    /// 可用工具。
    pub tools: Vec<String>,
    /// 选中状态。
    pub selected: Vec<bool>,
    /// 光标位置。
    pub cursor: usize,
    /// 是否打开。
    pub open: bool,
}

impl ToolSelectorState {
    /// 创建。
    pub fn new(tools: Vec<String>) -> Self {
        let len = tools.len();
        Self {
            tools,
            selected: vec![false; len],
            cursor: 0,
            open: false,
        }
    }

    /// 切换选中。
    pub fn toggle(&mut self) {
        if self.cursor < self.selected.len() {
            self.selected[self.cursor] = !self.selected[self.cursor];
        }
    }

    /// 获取选中的工具。
    pub fn chosen(&self) -> Vec<&str> {
        self.tools
            .iter()
            .zip(self.selected.iter())
            .filter(|(_, s)| **s)
            .map(|(t, _)| t.as_str())
            .collect()
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.agent.selectTools"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        for (i, tool) in self.tools.iter().enumerate() {
            let check = if self.selected[i] { "✓" } else { " " };
            let prefix = if i == self.cursor { "> " } else { "  " };
            let style = if i == self.cursor {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(format!("[{}] ", check), TextStyle::color(TuiColor::Success)),
                UiNode::styled_text(tool, style),
            ]));
        }

        UiNode::column(rows)
    }
}

/// 模型选择器。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelSelectorState {
    /// 可用模型。
    pub models: Vec<String>,
    /// 当前选中。
    pub selected: usize,
    /// 是否打开。
    pub open: bool,
}

impl ModelSelectorState {
    /// 创建。
    pub fn new(models: Vec<String>) -> Self {
        Self {
            models,
            selected: 0,
            open: false,
        }
    }

    /// 当前模型。
    pub fn current(&self) -> Option<&str> {
        self.models.get(self.selected).map(|s| s.as_str())
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            poem_i18n::t("ui.text.1afed6a81a25"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        for (i, model) in self.models.iter().enumerate() {
            let selected = i == self.selected;
            let prefix = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(model, style),
            ]));
        }

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_detail() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = AgentDetailState::new("Test Agent", "A test agent");
        assert_eq!(state.name, "Test Agent");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Test Agent"));
    }

    #[test]
    fn color_picker() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ColorPickerState::new();
        state.open = true;
        assert_eq!(state.current(), Some("red"));
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Select Color"));
    }

    #[test]
    fn tool_selector() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state =
            ToolSelectorState::new(vec!["read_file".to_string(), "write_file".to_string()]);
        state.open = true;
        state.toggle();
        assert_eq!(state.chosen(), vec!["read_file"]);
    }

    #[test]
    fn model_selector() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state =
            ModelSelectorState::new(vec!["claude-sonnet".to_string(), "claude-opus".to_string()]);
        state.open = true;
        assert_eq!(state.current(), Some("claude-sonnet"));
    }
}
