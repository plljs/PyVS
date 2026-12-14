//! 内存使用指示器。
//!
//! 提供内存使用情况的显示。

use crate::{TextStyle, TuiColor, UiNode};

/// 内存使用状态。
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryUsageState {
    /// 已用内存（字节）。
    pub used_bytes: u64,
    /// 总内存（字节）。
    pub total_bytes: u64,
    /// 峰值内存（字节）。
    pub peak_bytes: u64,
}

impl MemoryUsageState {
    /// 创建。
    pub fn new(total_bytes: u64) -> Self {
        Self {
            used_bytes: 0,
            total_bytes,
            peak_bytes: 0,
        }
    }

    /// 更新使用量。
    pub fn update(&mut self, used: u64) {
        self.used_bytes = used;
        if used > self.peak_bytes {
            self.peak_bytes = used;
        }
    }

    /// 使用百分比。
    pub fn percentage(&self) -> f64 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.used_bytes as f64 / self.total_bytes as f64) * 100.0
        }
    }

    /// 格式化字节。
    fn format_bytes(bytes: u64) -> String {
        if bytes >= 1_073_741_824 {
            format!("{:.1} GB", bytes as f64 / 1_073_741_824.0)
        } else if bytes >= 1_048_576 {
            format!("{:.1} MB", bytes as f64 / 1_048_576.0)
        } else if bytes >= 1024 {
            format!("{:.1} KB", bytes as f64 / 1024.0)
        } else {
            format!("{} B", bytes)
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let pct = self.percentage();
        let style = if pct > 90.0 {
            TextStyle::color(TuiColor::Error)
        } else if pct > 70.0 {
            TextStyle::color(TuiColor::Warning)
        } else {
            TextStyle::color(TuiColor::Success)
        };

        let bar_width = 10;
        let filled = ((pct / 100.0) * bar_width as f64) as usize;
        let empty = bar_width - filled;
        let bar = format!("{}{}", "█".repeat(filled), "░".repeat(empty));

        UiNode::row(vec![
            UiNode::styled_text(poem_i18n::t("tui.agents.detail.memory"), TextStyle::dim()),
            UiNode::styled_text(bar, style),
            UiNode::styled_text(
                format!(
                    " {:.0}% ({} / {})",
                    pct,
                    Self::format_bytes(self.used_bytes),
                    Self::format_bytes(self.total_bytes)
                ),
                TextStyle::dim(),
            ),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_usage_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = MemoryUsageState::new(1024 * 1024 * 100); // 100 MB
        assert_eq!(state.total_bytes, 100 * 1024 * 1024);
    }

    #[test]
    fn memory_usage_update() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MemoryUsageState::new(1024 * 1024 * 100);
        state.update(50 * 1024 * 1024);
        assert!((state.percentage() - 50.0).abs() < 0.01);
    }

    #[test]
    fn memory_usage_peak() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MemoryUsageState::new(1024 * 1024 * 100);
        state.update(80 * 1024 * 1024);
        state.update(30 * 1024 * 1024);
        assert_eq!(state.peak_bytes, 80 * 1024 * 1024);
    }

    #[test]
    fn memory_format_bytes() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(MemoryUsageState::format_bytes(512), "512 B");
        assert_eq!(MemoryUsageState::format_bytes(1536), "1.5 KB");
        assert_eq!(MemoryUsageState::format_bytes(10 * 1024 * 1024), "10.0 MB");
        assert_eq!(
            MemoryUsageState::format_bytes(2 * 1024 * 1024 * 1024),
            "2.0 GB"
        );
    }

    #[test]
    fn memory_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MemoryUsageState::new(1024 * 1024 * 100);
        state.update(75 * 1024 * 1024);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Memory"));
        assert!(output.contains("75%"));
        assert!(output.contains("75.0 MB"));
    }
}
