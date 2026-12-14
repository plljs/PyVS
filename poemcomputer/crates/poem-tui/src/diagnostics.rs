//! 诊断显示组件。
//!
//! 提供文件诊断（错误、警告、信息）的显示功能。

use crate::{TextStyle, TuiColor, UiNode};

/// 诊断级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticLevel {
    /// 错误。
    Error,
    /// 警告。
    Warning,
    /// 信息。
    Info,
    /// 提示。
    Hint,
}

impl DiagnosticLevel {
    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            DiagnosticLevel::Error => "✗",
            DiagnosticLevel::Warning => "⚠",
            DiagnosticLevel::Info => "ℹ",
            DiagnosticLevel::Hint => "💡",
        }
    }

    /// 返回样式。
    pub fn style(self) -> TextStyle {
        match self {
            DiagnosticLevel::Error => TextStyle::color(TuiColor::Error),
            DiagnosticLevel::Warning => TextStyle::color(TuiColor::Warning),
            DiagnosticLevel::Info => TextStyle::color(TuiColor::Suggestion),
            DiagnosticLevel::Hint => TextStyle::dim(),
        }
    }

    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            DiagnosticLevel::Error => "error",
            DiagnosticLevel::Warning => "warning",
            DiagnosticLevel::Info => "info",
            DiagnosticLevel::Hint => "hint",
        }
    }
}

/// 单条诊断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// 文件路径。
    pub file: String,
    /// 行号。
    pub line: Option<usize>,
    /// 列号。
    pub column: Option<usize>,
    /// 级别。
    pub level: DiagnosticLevel,
    /// 消息。
    pub message: String,
    /// 来源（如 linter 名称）。
    pub source: Option<String>,
}

impl Diagnostic {
    /// 创建诊断。
    pub fn new(
        file: impl Into<String>,
        level: DiagnosticLevel,
        message: impl Into<String>,
    ) -> Self {
        Self {
            file: file.into(),
            line: None,
            column: None,
            level,
            message: message.into(),
            source: None,
        }
    }

    /// 设置行号。
    pub fn with_line(mut self, line: usize) -> Self {
        self.line = Some(line);
        self
    }

    /// 设置列号。
    pub fn with_column(mut self, column: usize) -> Self {
        self.column = Some(column);
        self
    }

    /// 设置来源。
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// 格式化位置。
    pub fn format_location(&self) -> String {
        match (self.line, self.column) {
            (Some(line), Some(col)) => format!(":{}:{}", line, col),
            (Some(line), None) => format!(":{}", line),
            _ => String::new(),
        }
    }
}

/// 文件诊断组。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiagnostics {
    /// 文件路径。
    pub file: String,
    /// 诊断列表。
    pub diagnostics: Vec<Diagnostic>,
}

impl FileDiagnostics {
    /// 创建文件诊断组。
    pub fn new(file: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            diagnostics: Vec::new(),
        }
    }

    /// 添加诊断。
    pub fn push(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    /// 错误数。
    pub fn error_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.level == DiagnosticLevel::Error)
            .count()
    }

    /// 警告数。
    pub fn warning_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.level == DiagnosticLevel::Warning)
            .count()
    }

    /// 总数。
    pub fn total_count(&self) -> usize {
        self.diagnostics.len()
    }
}

/// 诊断显示状态。
#[derive(Debug, Clone, PartialEq)]
pub struct DiagnosticsState {
    /// 文件诊断列表。
    pub files: Vec<FileDiagnostics>,
    /// 是否展开详情。
    pub expanded: bool,
    /// 选中的文件索引。
    pub selected_file: usize,
    /// 选中的诊断索引。
    pub selected_diagnostic: usize,
}

impl DiagnosticsState {
    /// 创建诊断显示。
    pub fn new(files: Vec<FileDiagnostics>) -> Self {
        Self {
            files,
            expanded: false,
            selected_file: 0,
            selected_diagnostic: 0,
        }
    }

    /// 总错误数。
    pub fn total_errors(&self) -> usize {
        self.files.iter().map(|f| f.error_count()).sum()
    }

    /// 总警告数。
    pub fn total_warnings(&self) -> usize {
        self.files.iter().map(|f| f.warning_count()).sum()
    }

    /// 总诊断数。
    pub fn total_diagnostics(&self) -> usize {
        self.files.iter().map(|f| f.total_count()).sum()
    }

    /// 是否有问题。
    pub fn has_issues(&self) -> bool {
        self.total_diagnostics() > 0
    }

    /// 切换展开。
    pub fn toggle(&mut self) {
        self.expanded = !self.expanded;
    }

    /// 渲染诊断摘要。
    pub fn render_summary(&self) -> UiNode {
        if !self.has_issues() {
            return UiNode::styled_text(
                poem_i18n::t("tui.text.4e370b39121e"),
                TextStyle::color(TuiColor::Success),
            );
        }

        let errors = self.total_errors();
        let warnings = self.total_warnings();
        let total = self.total_diagnostics();

        let mut parts = Vec::new();

        if errors > 0 {
            parts.push(UiNode::styled_text(
                format!("{} errors", errors),
                TextStyle::color(TuiColor::Error),
            ));
        }

        if warnings > 0 {
            if !parts.is_empty() {
                parts.push(UiNode::styled_text(", ", TextStyle::dim()));
            }
            parts.push(UiNode::styled_text(
                format!("{} warnings", warnings),
                TextStyle::color(TuiColor::Warning),
            ));
        }

        let remaining = total - errors - warnings;
        if remaining > 0 {
            if !parts.is_empty() {
                parts.push(UiNode::styled_text(", ", TextStyle::dim()));
            }
            parts.push(UiNode::styled_text(
                format!("{} info", remaining),
                TextStyle::dim(),
            ));
        }

        UiNode::row(parts)
    }

    /// 渲染诊断详情。
    pub fn render_detail(&self) -> UiNode {
        let mut rows = Vec::new();

        // 标题
        rows.push(UiNode::row(vec![
            UiNode::styled_text(poem_i18n::t("tui.settings.diagnostics"), TextStyle::bold()),
            UiNode::text("  "),
            UiNode::styled_text(
                format!(
                    "{} files, {} issues",
                    self.files.len(),
                    self.total_diagnostics()
                ),
                TextStyle::dim(),
            ),
        ]));
        rows.push(UiNode::EmptyLine);

        if self.files.is_empty() {
            rows.push(UiNode::styled_text(
                poem_i18n::t("tui.text.601e42a548ea"),
                TextStyle::dim(),
            ));
            return UiNode::column(rows);
        }

        // 文件列表
        for (file_i, file) in self.files.iter().enumerate() {
            let is_selected_file = file_i == self.selected_file;

            // 文件头
            let toggle = if self.expanded && is_selected_file {
                "▼"
            } else {
                "▶"
            };
            rows.push(UiNode::row(vec![
                UiNode::styled_text(format!("{} ", toggle), TextStyle::dim()),
                UiNode::styled_text(&file.file, TextStyle::bold()),
                UiNode::styled_text(
                    format!(" ({} issues)", file.total_count()),
                    TextStyle::dim(),
                ),
            ]));

            // 展开时显示诊断
            if self.expanded && is_selected_file {
                for (diag_i, diag) in file.diagnostics.iter().enumerate() {
                    let is_selected = diag_i == self.selected_diagnostic;
                    let prefix = if is_selected { "> " } else { "  " };

                    let mut parts = vec![
                        UiNode::styled_text(format!("  {} ", prefix), TextStyle::dim()),
                        UiNode::styled_text(format!("{} ", diag.level.icon()), diag.level.style()),
                        UiNode::styled_text(&diag.message, diag.level.style()),
                    ];

                    // 位置
                    let loc = diag.format_location();
                    if !loc.is_empty() {
                        parts.push(UiNode::styled_text(loc, TextStyle::dim()));
                    }

                    // 来源
                    if let Some(source) = &diag.source {
                        parts.push(UiNode::styled_text(
                            format!(" [{}]", source),
                            TextStyle::dim(),
                        ));
                    }

                    rows.push(UiNode::row(parts));
                }
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.d0f82d33de69"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_diagnostics() -> Vec<FileDiagnostics> {
        let mut file1 = FileDiagnostics::new("src/main.rs");
        file1.push(
            Diagnostic::new("src/main.rs", DiagnosticLevel::Error, "unused variable")
                .with_line(10)
                .with_column(5)
                .with_source("rustc"),
        );
        file1.push(
            Diagnostic::new("src/main.rs", DiagnosticLevel::Warning, "dead code")
                .with_line(20)
                .with_source("rustc"),
        );

        let mut file2 = FileDiagnostics::new("src/lib.rs");
        file2.push(
            Diagnostic::new(
                "src/lib.rs",
                DiagnosticLevel::Info,
                "consider using `let else`",
            )
            .with_line(5)
            .with_source("clippy"),
        );

        vec![file1, file2]
    }

    #[test]
    fn diagnostic_level_display() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(DiagnosticLevel::Error.icon(), "✗");
        assert_eq!(DiagnosticLevel::Warning.icon(), "⚠");
        assert_eq!(DiagnosticLevel::Error.label(), "error");
    }

    #[test]
    fn diagnostic_builder() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let diag = Diagnostic::new("test.rs", DiagnosticLevel::Error, "test error")
            .with_line(10)
            .with_column(5)
            .with_source("test");
        assert_eq!(diag.file, "test.rs");
        assert_eq!(diag.line, Some(10));
        assert_eq!(diag.column, Some(5));
        assert_eq!(diag.format_location(), ":10:5");
    }

    #[test]
    fn file_diagnostics_counts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let files = sample_diagnostics();
        assert_eq!(files[0].error_count(), 1);
        assert_eq!(files[0].warning_count(), 1);
        assert_eq!(files[0].total_count(), 2);
        assert_eq!(files[1].total_count(), 1);
    }

    #[test]
    fn diagnostics_state_counts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = DiagnosticsState::new(sample_diagnostics());
        assert_eq!(state.total_errors(), 1);
        assert_eq!(state.total_warnings(), 1);
        assert_eq!(state.total_diagnostics(), 3);
        assert!(state.has_issues());
    }

    #[test]
    fn diagnostics_state_toggle() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = DiagnosticsState::new(sample_diagnostics());
        assert!(!state.expanded);
        state.toggle();
        assert!(state.expanded);
        state.toggle();
        assert!(!state.expanded);
    }

    #[test]
    fn diagnostics_render_summary_no_issues() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = DiagnosticsState::new(vec![]);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_summary());
        assert!(output.contains("No diagnostics"));
    }

    #[test]
    fn diagnostics_render_summary_with_issues() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = DiagnosticsState::new(sample_diagnostics());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_summary());
        assert!(output.contains("1 errors"));
        assert!(output.contains("1 warnings"));
    }

    #[test]
    fn diagnostics_render_detail() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = DiagnosticsState::new(sample_diagnostics());
        state.expanded = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_detail());
        assert!(output.contains("Diagnostics"));
        assert!(output.contains("src/main.rs"));
        assert!(output.contains("unused variable"));
    }
}
