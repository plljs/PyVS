//! 成本阈值对话框。
//!
//! 提供成本超限警告和确认功能。

use crate::{TextStyle, TuiColor, UiNode};

/// 成本阈值状态。
#[derive(Debug, Clone, PartialEq)]
pub struct CostThresholdState {
    /// 当前成本（美元）。
    pub current_cost: f64,
    /// 阈值（美元）。
    pub threshold: f64,
    /// 是否已确认。
    pub confirmed: bool,
    /// 是否显示对话框。
    pub open: bool,
    /// 会话成本。
    pub session_cost: f64,
    /// 总 token 数。
    pub total_tokens: u64,
}

impl CostThresholdState {
    /// 创建成本阈值状态。
    pub fn new(threshold: f64) -> Self {
        Self {
            current_cost: 0.0,
            threshold,
            confirmed: false,
            open: false,
            session_cost: 0.0,
            total_tokens: 0,
        }
    }

    /// 更新成本。
    pub fn update(&mut self, cost: f64, tokens: u64) {
        self.current_cost = cost;
        self.session_cost = cost;
        self.total_tokens = tokens;

        // 检查是否超过阈值
        if cost >= self.threshold && !self.confirmed {
            self.open = true;
        }
    }

    /// 确认继续。
    pub fn confirm(&mut self) {
        self.confirmed = true;
        self.open = false;
    }

    /// 取消。
    ///
    /// 旧版 Ink Dialog 的取消回调与确认回调相同，都会记录已知晓并关闭弹窗。
    pub fn cancel(&mut self) {
        self.confirm();
    }

    /// 是否超过阈值。
    pub fn is_over_threshold(&self) -> bool {
        self.current_cost >= self.threshold
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &crate::KeyEvent) {
        if !self.open {
            return;
        }
        match event.code {
            crate::KeyCode::Enter => self.confirm(),
            crate::KeyCode::Escape => self.cancel(),
            _ => {}
        }
    }

    /// 渲染对话框。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();

        rows.push(UiNode::styled_text(
            poem_i18n::t_with_params(
                "tui.text.94dd53296e4e",
                &[("p0", &format!("{:.0}", self.threshold))],
            ),
            TextStyle::color(TuiColor::Warning),
        ));
        rows.push(UiNode::EmptyLine);

        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.342e6150e4e6"),
            TextStyle::default(),
        ));
        rows.push(UiNode::styled_text(
            "https://code.poem.com/docs/en/costs",
            TextStyle::dim(),
        ));
        rows.push(UiNode::EmptyLine);

        rows.push(UiNode::styled_text(
            "> Got it, thanks!",
            TextStyle::color(TuiColor::Suggestion),
        ));

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.821aa695a660"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_threshold_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = CostThresholdState::new(10.0);
        assert_eq!(state.threshold, 10.0);
        assert!(!state.open);
    }

    #[test]
    fn cost_threshold_update_triggers() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CostThresholdState::new(10.0);
        state.update(5.0, 100_000);
        assert!(!state.open);

        state.update(12.0, 200_000);
        assert!(state.open);
    }

    #[test]
    fn cost_threshold_confirm() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CostThresholdState::new(10.0);
        state.update(12.0, 200_000);
        state.confirm();
        assert!(state.confirmed);
        assert!(!state.open);
    }

    #[test]
    fn cost_threshold_cancel() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CostThresholdState::new(10.0);
        state.update(12.0, 200_000);
        state.cancel();
        assert!(!state.open);
        assert!(state.confirmed);
    }

    #[test]
    fn cost_threshold_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CostThresholdState::new(10.0);
        state.update(12.50, 250_000);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("You've spent $10"));
        assert!(output.contains("https://code.poem.com/docs/en/costs"));
        assert!(output.contains("Got it, thanks!"));
    }
}
