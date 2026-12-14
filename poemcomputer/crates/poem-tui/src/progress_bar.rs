//! 进度条组件。
//!
//! 提供可复用的进度条渲染。

use crate::{TextStyle, TuiColor, UiNode};

/// 进度条样式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressBarStyle {
    /// 标准块状。
    Block,
    /// 简单线条。
    Line,
    /// 圆点。
    Dots,
}

/// 进度条状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ProgressBarState {
    /// 当前值。
    pub value: f64,
    /// 最大值。
    pub max: f64,
    /// 宽度（字符数）。
    pub width: usize,
    /// 样式。
    pub style: ProgressBarStyle,
    /// 标签。
    pub label: Option<String>,
    /// 是否显示百分比。
    pub show_percentage: bool,
    /// 前景色。
    pub color: TuiColor,
}

impl ProgressBarState {
    /// 创建进度条。
    pub fn new(max: f64) -> Self {
        Self {
            value: 0.0,
            max,
            width: 20,
            style: ProgressBarStyle::Block,
            label: None,
            show_percentage: true,
            color: TuiColor::Suggestion,
        }
    }

    /// 设置值。
    pub fn with_value(mut self, value: f64) -> Self {
        self.value = value;
        self
    }

    /// 设置宽度。
    pub fn with_width(mut self, width: usize) -> Self {
        self.width = width;
        self
    }

    /// 设置样式。
    pub fn with_style(mut self, style: ProgressBarStyle) -> Self {
        self.style = style;
        self
    }

    /// 设置标签。
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// 设置颜色。
    pub fn with_color(mut self, color: TuiColor) -> Self {
        self.color = color;
        self
    }

    /// 百分比。
    pub fn percentage(&self) -> f64 {
        if self.max <= 0.0 {
            0.0
        } else {
            (self.value / self.max * 100.0).min(100.0)
        }
    }

    /// 渲染进度条。
    pub fn render(&self) -> UiNode {
        let pct = self.percentage();
        let filled = ((pct / 100.0) * self.width as f64) as usize;
        let empty = self.width - filled;

        let bar = match self.style {
            ProgressBarStyle::Block => {
                format!("{}{}", "█".repeat(filled), "░".repeat(empty))
            }
            ProgressBarStyle::Line => {
                format!("{}{}", "━".repeat(filled), "─".repeat(empty))
            }
            ProgressBarStyle::Dots => {
                format!("{}{}", "●".repeat(filled), "○".repeat(empty))
            }
        };

        let mut parts = Vec::new();

        if let Some(ref label) = self.label {
            parts.push(UiNode::styled_text(
                format!("{} ", label),
                TextStyle::default(),
            ));
        }

        parts.push(UiNode::styled_text(bar, TextStyle::color(self.color)));

        if self.show_percentage {
            parts.push(UiNode::styled_text(
                format!(" {:.0}%", pct),
                TextStyle::dim(),
            ));
        }

        UiNode::row(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_bar_new() {
        let bar = ProgressBarState::new(100.0);
        assert_eq!(bar.max, 100.0);
        assert_eq!(bar.width, 20);
    }

    #[test]
    fn progress_bar_percentage() {
        let bar = ProgressBarState::new(100.0).with_value(50.0);
        assert!((bar.percentage() - 50.0).abs() < 0.01);
    }

    #[test]
    fn progress_bar_render() {
        let bar = ProgressBarState::new(100.0)
            .with_value(75.0)
            .with_label("Loading");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&bar.render());
        assert!(output.contains("Loading"));
        assert!(output.contains("75%"));
    }

    #[test]
    fn progress_bar_styles() {
        let block = ProgressBarState::new(100.0)
            .with_value(50.0)
            .with_style(ProgressBarStyle::Block);
        let line = ProgressBarState::new(100.0)
            .with_value(50.0)
            .with_style(ProgressBarStyle::Line);
        let dots = ProgressBarState::new(100.0)
            .with_value(50.0)
            .with_style(ProgressBarStyle::Dots);

        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let out1 = renderer.render(&block.render());
        let out2 = renderer.render(&line.render());
        let out3 = renderer.render(&dots.render());
        // All should show 50% and have some bar characters
        assert!(out1.contains("50%"));
        assert!(out2.contains("50%"));
        assert!(out3.contains("50%"));
        // 样式应该产生不同的输出
        assert_ne!(out1, out2);
        assert_ne!(out2, out3);
    }

    #[test]
    fn progress_bar_over_100() {
        let bar = ProgressBarState::new(100.0).with_value(150.0);
        assert!((bar.percentage() - 100.0).abs() < 0.01);
    }
}
