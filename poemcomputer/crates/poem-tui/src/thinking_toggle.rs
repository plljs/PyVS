//! Thinking 模式切换。
//!
//! 提供 thinking（扩展思考）模式的开关和配置 UI。

use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// Thinking 预设。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThinkingPreset {
    /// 预设 ID。
    pub id: String,
    /// 显示名称。
    pub name: String,
    /// 描述。
    pub description: String,
    /// token 预算。
    pub token_budget: u32,
}

impl ThinkingPreset {
    /// 创建预设。
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        description: impl Into<String>,
        token_budget: u32,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            token_budget,
        }
    }
}

/// Thinking 切换状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ThinkingToggleState {
    /// 是否启用 thinking。
    pub enabled: bool,
    /// 当前 token 预算。
    pub token_budget: u32,
    /// 可用预设。
    pub presets: Vec<ThinkingPreset>,
    /// 当前选中预设索引。
    pub selected_preset: usize,
    /// 是否展开详情。
    pub expanded: bool,
}

impl ThinkingToggleState {
    /// 创建 thinking 切换状态。
    pub fn new() -> Self {
        Self {
            enabled: false,
            token_budget: 10000,
            presets: default_thinking_presets(),
            selected_preset: 1,
            expanded: false,
        }
    }

    /// 切换启用状态。
    pub fn toggle(&mut self) {
        self.enabled = !self.enabled;
    }

    /// 设置预设。
    pub fn set_preset(&mut self, index: usize) {
        if index < self.presets.len() {
            self.selected_preset = index;
            self.token_budget = self.presets[index].token_budget;
        }
    }

    /// 展开/折叠。
    pub fn toggle_expand(&mut self) {
        self.expanded = !self.expanded;
    }

    /// 渲染摘要行。
    pub fn render_summary(&self) -> UiNode {
        self.render_summary_for_locale(get_language())
    }

    /// 按指定语言渲染摘要行。
    pub fn render_summary_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let status_key = if self.enabled {
            "tui.thinking.enabledShort"
        } else {
            "tui.thinking.disabledShort"
        };
        let status = UiNode::styled_text(
            catalog.t(locale, status_key),
            if self.enabled {
                TextStyle::color(TuiColor::Success)
            } else {
                TextStyle::dim()
            },
        );

        let token_text = self.token_budget.to_string();
        UiNode::row(vec![
            UiNode::styled_text(
                catalog.t(locale, "tui.thinking.labelWithColon"),
                TextStyle::default(),
            ),
            status,
            if self.enabled {
                UiNode::styled_text(
                    catalog.t_with_params(
                        locale,
                        "tui.thinking.tokenSuffix",
                        &[("tokens", &token_text)],
                    ),
                    TextStyle::dim(),
                )
            } else {
                UiNode::text("")
            },
        ])
    }

    /// 渲染详情面板。
    pub fn render_detail(&self) -> UiNode {
        self.render_detail_for_locale(get_language())
    }

    /// 按指定语言渲染详情面板。
    pub fn render_detail_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();

        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.thinking.title"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        let toggle_text = if self.enabled {
            catalog.t(locale, "tui.thinking.enabledToggle")
        } else {
            catalog.t(locale, "tui.thinking.disabledToggle")
        };
        let toggle_style = if self.enabled {
            TextStyle::color(TuiColor::Success)
        } else {
            TextStyle::default()
        };
        rows.push(UiNode::styled_text(toggle_text, toggle_style));
        rows.push(UiNode::EmptyLine);

        if self.enabled {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.thinking.tokenBudget"),
                TextStyle::bold(),
            ));
            for (i, preset) in self.presets.iter().enumerate() {
                let selected = i == self.selected_preset;
                let prefix = if selected { "> " } else { "  " };
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };
                let token_text = preset.token_budget.to_string();
                rows.push(UiNode::row(vec![
                    UiNode::styled_text(prefix, style.clone()),
                    UiNode::styled_text(&preset.name, style),
                    UiNode::styled_text(
                        catalog.t_with_params(
                            locale,
                            "tui.thinking.presetSummary",
                            &[
                                ("description", &preset.description),
                                ("tokens", &token_text),
                            ],
                        ),
                        TextStyle::dim(),
                    ),
                ]));
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.thinking.controls"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

/// 默认 thinking 预设。
pub fn default_thinking_presets() -> Vec<ThinkingPreset> {
    vec![
        ThinkingPreset::new("minimal", "Minimal", "Quick reasoning", 5000),
        ThinkingPreset::new("standard", "Standard", "Balanced thinking", 10000),
        ThinkingPreset::new("deep", "Deep", "Extended reasoning", 25000),
        ThinkingPreset::new("maximum", "Maximum", "Maximum depth", 50000),
    ]
}

impl Default for ThinkingToggleState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_toggle_new() {
        let state = ThinkingToggleState::new();
        assert!(!state.enabled);
        assert_eq!(state.token_budget, 10000);
    }

    #[test]
    fn thinking_toggle_enable() {
        let mut state = ThinkingToggleState::new();
        state.toggle();
        assert!(state.enabled);
    }

    #[test]
    fn thinking_toggle_preset() {
        let mut state = ThinkingToggleState::new();
        state.set_preset(2);
        assert_eq!(state.token_budget, 25000);
        assert_eq!(state.selected_preset, 2);
    }

    #[test]
    fn thinking_toggle_expand() {
        let mut state = ThinkingToggleState::new();
        assert!(!state.expanded);
        state.toggle_expand();
        assert!(state.expanded);
    }

    #[test]
    fn thinking_presets_exist() {
        let presets = default_thinking_presets();
        assert!(presets.len() >= 3);
        assert!(presets.iter().any(|p| p.id == "standard"));
    }

    #[test]
    fn thinking_render_summary() {
        let state = ThinkingToggleState::new();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_summary_for_locale(Locale::En));
        assert!(output.contains("Thinking"));
        assert!(output.contains("OFF"));
    }

    #[test]
    fn thinking_render_detail() {
        let mut state = ThinkingToggleState::new();
        state.toggle();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_detail_for_locale(Locale::En));
        assert!(output.contains("Thinking Mode"));
        assert!(output.contains("Standard"));
    }
}
