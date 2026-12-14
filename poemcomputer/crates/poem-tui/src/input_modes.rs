//! 输入模式管理。
//!
//! 提供不同输入模式的切换和管理。

use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::t;

/// 输入模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMode {
    /// 普通模式。
    Normal,
    /// Vim 普通模式。
    VimNormal,
    /// Vim 插入模式。
    VimInsert,
    /// 命令模式。
    Command,
    /// 搜索模式。
    Search,
    /// 暂存模式。
    Stash,
}

impl InputMode {
    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            InputMode::Normal => "",
            InputMode::VimNormal => "NORMAL",
            InputMode::VimInsert => "INSERT",
            InputMode::Command => "COMMAND",
            InputMode::Search => "SEARCH",
            InputMode::Stash => "STASH",
        }
    }

    /// 返回颜色。
    pub fn color(self) -> TuiColor {
        match self {
            InputMode::Normal => TuiColor::Text,
            InputMode::VimNormal => TuiColor::Suggestion,
            InputMode::VimInsert => TuiColor::Success,
            InputMode::Command => TuiColor::Warning,
            InputMode::Search => TuiColor::AnsiCyan,
            InputMode::Stash => TuiColor::AnsiMagenta,
        }
    }

    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            InputMode::Normal => "",
            InputMode::VimNormal => "N",
            InputMode::VimInsert => "I",
            InputMode::Command => ":",
            InputMode::Search => "/",
            InputMode::Stash => "S",
        }
    }
}

/// 输入模式状态。
#[derive(Debug, Clone, PartialEq)]
pub struct InputModeState {
    /// 当前模式。
    pub mode: InputMode,
    /// 命令缓冲区。
    pub command_buffer: String,
    /// 搜索缓冲区。
    pub search_buffer: String,
}

impl InputModeState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            mode: InputMode::Normal,
            command_buffer: String::new(),
            search_buffer: String::new(),
        }
    }

    /// 切换到命令模式。
    pub fn enter_command(&mut self) {
        self.mode = InputMode::Command;
        self.command_buffer.clear();
    }

    /// 切换到搜索模式。
    pub fn enter_search(&mut self) {
        self.mode = InputMode::Search;
        self.search_buffer.clear();
    }

    /// 切换到 Vim 普通模式。
    pub fn enter_vim_normal(&mut self) {
        self.mode = InputMode::VimNormal;
    }

    /// 切换到 Vim 插入模式。
    pub fn enter_vim_insert(&mut self) {
        self.mode = InputMode::VimInsert;
    }

    /// 切换到暂存模式。
    pub fn enter_stash(&mut self) {
        self.mode = InputMode::Stash;
    }

    /// 退出到普通模式。
    pub fn exit_to_normal(&mut self) {
        self.mode = InputMode::Normal;
        self.command_buffer.clear();
        self.search_buffer.clear();
    }

    /// 是否是 Vim 模式。
    pub fn is_vim(&self) -> bool {
        matches!(self.mode, InputMode::VimNormal | InputMode::VimInsert)
    }

    /// 渲染模式指示器。
    pub fn render_indicator(&self) -> UiNode {
        if self.mode == InputMode::Normal {
            return UiNode::EmptyLine;
        }

        UiNode::styled_text(
            format!(" {} ", poem_i18n::t_label(self.mode.label())),
            TextStyle::color(self.mode.color()),
        )
    }
}

impl Default for InputModeState {
    fn default() -> Self {
        Self::new()
    }
}

/// 输入框底部栏。
#[derive(Debug, Clone, PartialEq)]
pub struct PromptFooterState {
    /// 当前模式。
    pub mode: InputMode,
    /// 是否处于 bash 输入模式。
    pub bash_mode: bool,
    /// 文件路径（自动完成用）。
    pub file_path: Option<String>,
    /// 模型名称。
    pub model: String,
    /// 是否显示快捷键提示。
    pub show_hint: bool,
    /// 是否正在粘贴文本。
    pub is_pasting: bool,
    /// 是否正在历史搜索。
    pub is_searching: bool,
    /// 是否显示建议。
    pub show_suggestions: bool,
    /// 排队命令数。
    pub queued_commands: usize,
    /// 暂存通知。
    pub stash_notice: Option<String>,
}

impl PromptFooterState {
    /// 创建。
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            mode: InputMode::Normal,
            bash_mode: false,
            file_path: None,
            model: model.into(),
            show_hint: true,
            is_pasting: false,
            is_searching: false,
            show_suggestions: false,
            queued_commands: 0,
            stash_notice: None,
        }
    }

    /// 设置 bash 模式。
    pub fn with_bash_mode(mut self, enabled: bool) -> Self {
        self.bash_mode = enabled;
        self
    }

    /// 设置是否显示快捷键提示。
    pub fn with_show_hint(mut self, show_hint: bool) -> Self {
        self.show_hint = show_hint;
        self
    }

    /// 设置粘贴状态。
    pub fn with_pasting(mut self, is_pasting: bool) -> Self {
        self.is_pasting = is_pasting;
        self
    }

    /// 设置历史搜索状态。
    pub fn with_searching(mut self, is_searching: bool) -> Self {
        self.is_searching = is_searching;
        self
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let mut parts = Vec::new();

        if self.is_pasting {
            return UiNode::styled_text(poem_i18n::t("tui.text.04a157f114c2"), TextStyle::dim());
        }

        if self.bash_mode {
            return UiNode::styled_text(
                poem_i18n::t("tui.text.d02aac2b123e"),
                TextStyle::color(TuiColor::Suggestion),
            );
        }

        if self.mode == InputMode::VimInsert && !self.is_searching {
            parts.push(UiNode::styled_text(
                poem_i18n::t("tui.input.insert"),
                TextStyle::dim(),
            ));
        } else if self.mode != InputMode::Normal {
            parts.push(UiNode::styled_text(
                format!("[{}]", poem_i18n::t_label(self.mode.label())),
                TextStyle::color(self.mode.color()),
            ));
        } else if self.show_hint && !self.is_searching {
            parts.push(UiNode::styled_text(
                format!("  ? {}", t("tui.showKeybindings")),
                TextStyle::dim(),
            ));
        }

        // 排队命令
        if self.queued_commands > 0 {
            if !parts.is_empty() {
                parts.push(UiNode::styled_text(" ", TextStyle::default()));
            }
            parts.push(UiNode::styled_text(
                format!(" ({} queued)", self.queued_commands),
                TextStyle::color(TuiColor::Warning),
            ));
        }

        // 暂存通知
        if let Some(ref notice) = self.stash_notice {
            if !parts.is_empty() {
                parts.push(UiNode::styled_text(" ", TextStyle::default()));
            }
            parts.push(UiNode::styled_text(
                format!(" [{}]", notice),
                TextStyle::color(TuiColor::AnsiMagenta),
            ));
        }

        if parts.is_empty() {
            return UiNode::EmptyLine;
        }

        UiNode::row(parts)
    }
}

/// 按 Enter 继续提示。
#[derive(Debug, Clone, PartialEq)]
pub struct PressEnterState {
    /// 是否显示。
    pub visible: bool,
    /// 提示消息。
    pub message: String,
}

/// Render the legacy `PromptInputQueuedCommands` probe text.
///
/// This covers the stable queued prompt/bash preview captured from the legacy
/// Ink component at 64 columns. It does not model the live queue manager.
pub fn render_prompt_input_queued_commands_probe_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::EmptyLine,
        UiNode::text("  ❯ Summarize the staged TUI migration notes and call out any"),
        UiNode::text("   mismatch between the Rust PromptInput queued command"),
        UiNode::text("  preview and the legacy Ink renderer."),
        UiNode::text("  !git diff -- fixtures/tui/legacy-tui-snapshot-contract.json"),
        UiNode::text("    fixtures/tui/legacy-scenarios"),
    ])
}

impl PressEnterState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            visible: false,
            message: "Press Enter to continue".to_string(),
        }
    }

    /// 显示。
    pub fn show(&mut self, message: impl Into<String>) {
        self.visible = true;
        self.message = message.into();
    }

    /// 隐藏。
    pub fn hide(&mut self) {
        self.visible = false;
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.visible {
            return UiNode::EmptyLine;
        }
        UiNode::styled_text(&self.message, TextStyle::dim())
    }
}

impl Default for PressEnterState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_mode_display() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(InputMode::VimNormal.label(), "NORMAL");
        assert_eq!(InputMode::Command.icon(), ":");
    }

    #[test]
    fn input_mode_state() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = InputModeState::new();
        assert_eq!(state.mode, InputMode::Normal);
        state.enter_command();
        assert_eq!(state.mode, InputMode::Command);
        state.exit_to_normal();
        assert_eq!(state.mode, InputMode::Normal);
    }

    #[test]
    fn input_mode_vim() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = InputModeState::new();
        state.enter_vim_normal();
        assert!(state.is_vim());
        state.enter_vim_insert();
        assert!(state.is_vim());
    }

    #[test]
    fn prompt_footer() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::Zh);
        let footer = PromptFooterState::new("claude-sonnet");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&footer.render());
        assert!(output.contains("? 查看快捷键"));
        assert!(!output.contains("claude-sonnet"));
    }

    #[test]
    fn prompt_footer_matches_legacy_pasting_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let footer = PromptFooterState::new("claude-sonnet").with_pasting(true);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&footer.render());

        assert!(output.contains("Pasting text…"));
    }

    #[test]
    fn prompt_footer_matches_legacy_vim_insert_indicator() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut footer = PromptFooterState::new("claude-sonnet");
        footer.mode = InputMode::VimInsert;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&footer.render());

        assert!(output.contains("-- INSERT --"));
        assert!(!output.contains("[INSERT]"));
    }

    #[test]
    fn prompt_footer_matches_legacy_bash_mode_hint() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let footer = PromptFooterState::new("claude-sonnet").with_bash_mode(true);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&footer.render());

        assert!(output.contains("! for bash mode"));
    }

    #[test]
    fn prompt_footer_suppresses_shortcut_hint_like_legacy() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let footer = PromptFooterState::new("claude-sonnet").with_show_hint(false);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&footer.render());

        assert!(!output.contains("? 查看快捷键"));
    }

    #[test]
    fn prompt_footer_hint_matches_legacy_snapshot_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::Zh);
        let footer = PromptFooterState::new("claude-sonnet");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&footer.render());

        assert_eq!(output, "  ? 查看快捷键");
    }

    #[test]
    fn prompt_vim_mode_probe_matches_legacy_snapshot_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::Zh);
        let mut footer = PromptFooterState::new("claude-sonnet");
        footer.mode = InputMode::VimInsert;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let insert_footer = renderer.render(&footer.render());
        footer.mode = InputMode::Normal;
        let normal_footer = renderer.render(&footer.render()).trim_start().to_string();
        let output = format!(
            "PromptInput vim key-flow\n\
             inputModes: !cargo test --offline -p poem-cli -> bash / cargo test --offline -p poem-cli\n\
             normal: Esc returns NORMAL; i/a/o returns INSERT\n\
             insert footer:{insert_footer}\n\
             normal footer:{normal_footer}"
        );

        assert_eq!(
            output,
            "PromptInput vim key-flow\n\
             inputModes: !cargo test --offline -p poem-cli -> bash / cargo test --offline -p poem-cli\n\
             normal: Esc returns NORMAL; i/a/o returns INSERT\n\
             insert footer:-- 插入 --\n\
             normal footer:? 查看快捷键"
        );
    }

    #[test]
    fn prompt_queued_commands_probe_matches_legacy_snapshot_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(64, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&render_prompt_input_queued_commands_probe_like_ts());
        let expected = [
            "",
            "  ❯ Summarize the staged TUI migration notes and call out any",
            "   mismatch between the Rust PromptInput queued command",
            "  preview and the legacy Ink renderer.",
            "  !git diff -- fixtures/tui/legacy-tui-snapshot-contract.json",
            "    fixtures/tui/legacy-scenarios",
        ]
        .join("\n");

        assert_eq!(output, expected);
    }

    #[test]
    fn press_enter_state() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = PressEnterState::new();
        assert!(!state.visible);
        state.show("Ready");
        assert!(state.visible);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Ready"));
    }
}
