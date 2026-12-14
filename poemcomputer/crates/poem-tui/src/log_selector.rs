//! 日志选择器组件。
//!
//! 提供日志级别的选择和过滤。

use crate::{TextStyle, TuiColor, UiNode};

/// 日志级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    /// 调试。
    Debug,
    /// 信息。
    Info,
    /// 警告。
    Warn,
    /// 错误。
    Error,
}

impl LogLevel {
    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }

    /// 返回颜色。
    pub fn color(self) -> TuiColor {
        match self {
            LogLevel::Debug => TuiColor::Dim,
            LogLevel::Info => TuiColor::Suggestion,
            LogLevel::Warn => TuiColor::Warning,
            LogLevel::Error => TuiColor::Error,
        }
    }
}

/// 日志条目。
#[derive(Debug, Clone, PartialEq)]
pub struct LogEntry {
    /// 级别。
    pub level: LogLevel,
    /// 消息。
    pub message: String,
    /// 时间戳。
    pub timestamp: String,
    /// 来源。
    pub source: Option<String>,
}

impl LogEntry {
    /// 创建日志条目。
    pub fn new(level: LogLevel, message: impl Into<String>, timestamp: impl Into<String>) -> Self {
        Self {
            level,
            message: message.into(),
            timestamp: timestamp.into(),
            source: None,
        }
    }

    /// 设置来源。
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }
}

/// 日志选择器状态。
#[derive(Debug, Clone, PartialEq)]
pub struct LogSelectorState {
    /// 日志条目。
    pub entries: Vec<LogEntry>,
    /// 最小显示级别。
    pub min_level: LogLevel,
    /// 当前选中索引。
    pub selected: usize,
    /// 是否自动滚动。
    pub auto_scroll: bool,
    /// 最大条目数。
    pub max_entries: usize,
}

impl LogSelectorState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            min_level: LogLevel::Debug,
            selected: 0,
            auto_scroll: true,
            max_entries: 1000,
        }
    }

    /// 添加日志。
    pub fn add(&mut self, entry: LogEntry) {
        self.entries.push(entry);
        if self.entries.len() > self.max_entries {
            self.entries.remove(0);
        }
        if self.auto_scroll {
            self.selected = self.entries.len().saturating_sub(1);
        }
    }

    /// 过滤后的条目。
    pub fn filtered(&self) -> Vec<&LogEntry> {
        self.entries
            .iter()
            .filter(|e| e.level >= self.min_level)
            .collect()
    }

    /// 设置最小级别。
    pub fn set_min_level(&mut self, level: LogLevel) {
        self.min_level = level;
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let filtered = self.filtered();
        let mut rows = Vec::new();

        for entry in filtered.iter().take(50) {
            let mut parts = vec![
                UiNode::styled_text(format!("[{}] ", entry.timestamp), TextStyle::dim()),
                UiNode::styled_text(
                    format!("{:<5} ", poem_i18n::t_label(entry.level.label())),
                    TextStyle::color(entry.level.color()),
                ),
            ];

            if let Some(ref source) = entry.source {
                parts.push(UiNode::styled_text(
                    format!("{}: ", source),
                    TextStyle::dim(),
                ));
            }

            parts.push(UiNode::styled_text(&entry.message, TextStyle::default()));
            rows.push(UiNode::row(parts));
        }

        if rows.is_empty() {
            rows.push(UiNode::styled_text(
                poem_i18n::t("tui.text.40ec09bfbd01"),
                TextStyle::dim(),
            ));
        }

        UiNode::column(rows)
    }
}

impl Default for LogSelectorState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_level_ordering() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert!(LogLevel::Debug < LogLevel::Info);
        assert!(LogLevel::Warn < LogLevel::Error);
    }

    #[test]
    fn log_entry_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let entry = LogEntry::new(LogLevel::Info, "Test message", "10:30:00");
        assert_eq!(entry.level, LogLevel::Info);
        assert_eq!(entry.message, "Test message");
    }

    #[test]
    fn log_selector_add() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = LogSelectorState::new();
        state.add(LogEntry::new(LogLevel::Info, "msg1", "10:00"));
        state.add(LogEntry::new(LogLevel::Error, "msg2", "10:01"));
        assert_eq!(state.entries.len(), 2);
    }

    #[test]
    fn log_selector_filter() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = LogSelectorState::new();
        state.add(LogEntry::new(LogLevel::Debug, "debug", "10:00"));
        state.add(LogEntry::new(LogLevel::Info, "info", "10:01"));
        state.add(LogEntry::new(LogLevel::Error, "error", "10:02"));
        state.set_min_level(LogLevel::Info);
        let filtered = state.filtered();
        assert_eq!(filtered.len(), 2);
    }

    #[test]
    fn log_selector_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = LogSelectorState::new();
        state.add(LogEntry::new(LogLevel::Info, "Server started", "10:30:00"));
        state.add(
            LogEntry::new(LogLevel::Error, "Connection failed", "10:30:01").with_source("network"),
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Server started"));
        assert!(output.contains("Connection failed"));
        assert!(output.contains("network"));
    }

    #[test]
    fn log_selector_max_entries() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = LogSelectorState::new();
        state.max_entries = 5;
        for i in 0..10 {
            state.add(LogEntry::new(LogLevel::Info, format!("msg{}", i), "10:00"));
        }
        assert_eq!(state.entries.len(), 5);
    }
}
