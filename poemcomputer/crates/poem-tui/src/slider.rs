//! 滑块组件。
//!
//! 提供数值滑块选择 UI。

use crate::{TextStyle, TuiColor, UiNode};

/// 滑块状态。
#[derive(Debug, Clone, PartialEq)]
pub struct SliderState {
    /// 当前值。
    pub value: f64,
    /// 最小值。
    pub min: f64,
    /// 最大值。
    pub max: f64,
    /// 步长。
    pub step: f64,
    /// 宽度（字符数）。
    pub width: usize,
    /// 标签。
    pub label: Option<String>,
    /// 是否显示值。
    pub show_value: bool,
}

impl SliderState {
    /// 创建滑块。
    pub fn new(min: f64, max: f64) -> Self {
        Self {
            value: min,
            min,
            max,
            step: 1.0,
            width: 20,
            label: None,
            show_value: true,
        }
    }

    /// 设置值。
    pub fn with_value(mut self, value: f64) -> Self {
        self.value = value.clamp(self.min, self.max);
        self
    }

    /// 设置步长。
    pub fn with_step(mut self, step: f64) -> Self {
        self.step = step;
        self
    }

    /// 设置宽度。
    pub fn with_width(mut self, width: usize) -> Self {
        self.width = width;
        self
    }

    /// 设置标签。
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// 增加值。
    pub fn increase(&mut self) {
        self.value = (self.value + self.step).min(self.max);
    }

    /// 减少值。
    pub fn decrease(&mut self) {
        self.value = (self.value - self.step).max(self.min);
    }

    /// 设置为最小值。
    pub fn set_min(&mut self) {
        self.value = self.min;
    }

    /// 设置为最大值。
    pub fn set_max(&mut self) {
        self.value = self.max;
    }

    /// 百分比。
    pub fn percentage(&self) -> f64 {
        if self.max <= self.min {
            0.0
        } else {
            ((self.value - self.min) / (self.max - self.min) * 100.0).clamp(0.0, 100.0)
        }
    }

    /// 渲染滑块。
    pub fn render(&self) -> UiNode {
        let pct = self.percentage();
        let filled = ((pct / 100.0) * self.width as f64) as usize;
        let empty = self.width.saturating_sub(filled);

        let bar = format!(
            "{}{}{}",
            "─".repeat(filled),
            "●",
            "─".repeat(empty.saturating_sub(1))
        );

        let mut parts = Vec::new();

        if let Some(ref label) = self.label {
            parts.push(UiNode::styled_text(
                format!("{} ", label),
                TextStyle::default(),
            ));
        }

        parts.push(UiNode::styled_text("[", TextStyle::dim()));
        parts.push(UiNode::styled_text(
            bar,
            TextStyle::color(TuiColor::Suggestion),
        ));
        parts.push(UiNode::styled_text("]", TextStyle::dim()));

        if self.show_value {
            parts.push(UiNode::styled_text(
                format!(" {:.0}", self.value),
                TextStyle::default(),
            ));
        }

        UiNode::row(parts)
    }
}

/// 增减器（Ratchet）状态。
#[derive(Debug, Clone, PartialEq)]
pub struct RatchetState {
    /// 当前值。
    pub value: i64,
    /// 最小值。
    pub min: i64,
    /// 最大值。
    pub max: i64,
    /// 步长。
    pub step: i64,
    /// 标签。
    pub label: Option<String>,
}

impl RatchetState {
    /// 创建增减器。
    pub fn new(min: i64, max: i64) -> Self {
        Self {
            value: min,
            min,
            max,
            step: 1,
            label: None,
        }
    }

    /// 设置标签。
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// 增加。
    pub fn increase(&mut self) {
        self.value = (self.value + self.step).min(self.max);
    }

    /// 减少。
    pub fn decrease(&mut self) {
        self.value = (self.value - self.step).max(self.min);
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let mut parts = Vec::new();

        if let Some(ref label) = self.label {
            parts.push(UiNode::styled_text(
                format!("{} ", label),
                TextStyle::default(),
            ));
        }

        parts.push(UiNode::styled_text(
            "[-]",
            TextStyle::color(TuiColor::Suggestion),
        ));
        parts.push(UiNode::styled_text(
            format!(" {} ", self.value),
            TextStyle::default(),
        ));
        parts.push(UiNode::styled_text(
            "[+]",
            TextStyle::color(TuiColor::Suggestion),
        ));

        UiNode::row(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_new() {
        let slider = SliderState::new(0.0, 100.0);
        assert_eq!(slider.min, 0.0);
        assert_eq!(slider.max, 100.0);
    }

    #[test]
    fn slider_value() {
        let slider = SliderState::new(0.0, 100.0).with_value(50.0);
        assert!((slider.value - 50.0).abs() < 0.01);
    }

    #[test]
    fn slider_increase_decrease() {
        let mut slider = SliderState::new(0.0, 100.0).with_step(10.0);
        slider.increase();
        assert!((slider.value - 10.0).abs() < 0.01);
        slider.decrease();
        assert!((slider.value - 0.0).abs() < 0.01);
    }

    #[test]
    fn slider_clamp() {
        let mut slider = SliderState::new(0.0, 100.0);
        slider.set_max();
        slider.increase();
        assert!((slider.value - 100.0).abs() < 0.01);
    }

    #[test]
    fn slider_percentage() {
        let slider = SliderState::new(0.0, 100.0).with_value(75.0);
        assert!((slider.percentage() - 75.0).abs() < 0.01);
    }

    #[test]
    fn slider_render() {
        let slider = SliderState::new(0.0, 100.0)
            .with_value(50.0)
            .with_label("Volume");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&slider.render());
        assert!(output.contains("Volume"));
        assert!(output.contains("50"));
    }

    #[test]
    fn ratchet_new() {
        let ratchet = RatchetState::new(0, 10);
        assert_eq!(ratchet.min, 0);
        assert_eq!(ratchet.max, 10);
    }

    #[test]
    fn ratchet_increase_decrease() {
        let mut ratchet = RatchetState::new(0, 10);
        ratchet.increase();
        assert_eq!(ratchet.value, 1);
        ratchet.decrease();
        assert_eq!(ratchet.value, 0);
    }

    #[test]
    fn ratchet_clamp() {
        let mut ratchet = RatchetState::new(0, 10);
        for _ in 0..20 {
            ratchet.increase();
        }
        assert_eq!(ratchet.value, 10);
    }

    #[test]
    fn ratchet_render() {
        let ratchet = RatchetState::new(0, 10).with_label("Count");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&ratchet.render());
        assert!(output.contains("Count"));
        assert!(output.contains("[+]"));
        assert!(output.contains("[-]"));
    }
}
