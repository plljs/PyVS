//! Effort 指示器组件。
//!
//! 提供 effort 级别的可视化指示。

use crate::{TextStyle, TuiColor, UiNode};

/// Effort 级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EffortLevel {
    /// 低。
    Low,
    /// 中。
    Medium,
    /// 高。
    High,
    /// 最大。
    Maximum,
}

impl EffortLevel {
    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            EffortLevel::Low => "Low",
            EffortLevel::Medium => "Medium",
            EffortLevel::High => "High",
            EffortLevel::Maximum => "Maximum",
        }
    }

    /// 返回颜色。
    pub fn color(self) -> TuiColor {
        match self {
            EffortLevel::Low => TuiColor::Success,
            EffortLevel::Medium => TuiColor::Suggestion,
            EffortLevel::High => TuiColor::Warning,
            EffortLevel::Maximum => TuiColor::Error,
        }
    }

    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            EffortLevel::Low => "⚡",
            EffortLevel::Medium => "⚖️",
            EffortLevel::High => "🔥",
            EffortLevel::Maximum => "💎",
        }
    }

    /// 返回描述。
    pub fn description(self) -> &'static str {
        match self {
            EffortLevel::Low => "Quick, minimal reasoning",
            EffortLevel::Medium => "Balanced reasoning",
            EffortLevel::High => "Thorough reasoning",
            EffortLevel::Maximum => "Deep, exhaustive reasoning",
        }
    }
}

/// Effort 指示器状态。
#[derive(Debug, Clone, PartialEq)]
pub struct EffortIndicatorState {
    /// 当前级别。
    pub level: EffortLevel,
    /// 是否显示详情。
    pub show_detail: bool,
}

impl EffortIndicatorState {
    /// 创建指示器。
    pub fn new(level: EffortLevel) -> Self {
        Self {
            level,
            show_detail: false,
        }
    }

    /// 渲染摘要。
    pub fn render_summary(&self) -> UiNode {
        UiNode::row(vec![
            UiNode::styled_text(format!("{} ", self.level.icon()), TextStyle::default()),
            UiNode::styled_text(
                poem_i18n::t_label(self.level.label()),
                TextStyle::color(self.level.color()),
            ),
        ])
    }

    /// 渲染详情。
    pub fn render_detail(&self) -> UiNode {
        UiNode::row(vec![
            UiNode::styled_text(format!("{} ", self.level.icon()), TextStyle::default()),
            UiNode::styled_text(
                poem_i18n::t_label(self.level.label()),
                TextStyle::color(self.level.color()),
            ),
            UiNode::styled_text(
                format!(" - {}", poem_i18n::t_label(self.level.description())),
                TextStyle::dim(),
            ),
        ])
    }
}

/// 渲染 effort 选择器。
pub fn render_effort_selector(current: EffortLevel) -> UiNode {
    let levels = [
        EffortLevel::Low,
        EffortLevel::Medium,
        EffortLevel::High,
        EffortLevel::Maximum,
    ];

    let mut rows = Vec::new();
    rows.push(UiNode::styled_text(
        poem_i18n::t("tui.text.c6fed4d87d5b"),
        TextStyle::bold(),
    ));
    rows.push(UiNode::EmptyLine);

    for level in &levels {
        let selected = *level == current;
        let prefix = if selected { "> " } else { "  " };
        let style = if selected {
            TextStyle::color(TuiColor::Suggestion)
        } else {
            TextStyle::default()
        };

        rows.push(UiNode::row(vec![
            UiNode::styled_text(prefix, style.clone()),
            UiNode::styled_text(level.icon(), TextStyle::default()),
            UiNode::styled_text(" ", TextStyle::default()),
            UiNode::styled_text(poem_i18n::t_label(level.label()), style),
            UiNode::styled_text(
                format!(" - {}", poem_i18n::t_label(level.description())),
                TextStyle::dim(),
            ),
        ]));
    }

    UiNode::column(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effort_level_display() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(EffortLevel::Low.label(), "Low");
        assert_eq!(EffortLevel::Maximum.label(), "Maximum");
    }

    #[test]
    fn effort_level_ordering() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert!(EffortLevel::Low < EffortLevel::Medium);
        assert!(EffortLevel::High < EffortLevel::Maximum);
    }

    #[test]
    fn effort_indicator_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = EffortIndicatorState::new(EffortLevel::High);
        assert_eq!(state.level, EffortLevel::High);
    }

    #[test]
    fn effort_indicator_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = EffortIndicatorState::new(EffortLevel::Medium);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_summary());
        assert!(output.contains("Medium"));
    }

    #[test]
    fn effort_selector_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&render_effort_selector(EffortLevel::High));
        assert!(output.contains("Effort Level"));
        assert!(output.contains("Low"));
        assert!(output.contains("High"));
    }
}
