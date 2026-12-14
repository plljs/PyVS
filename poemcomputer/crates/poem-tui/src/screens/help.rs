//! 帮助屏幕。
//!
//! 本模块对齐 TS 帮助页面，显示可用命令和快捷键说明。

use crate::{KeyCode, KeyEvent, TextStyle, TuiColor, UiNode, pane};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// 帮助条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpEntry {
    /// 命令或快捷键。
    pub key: String,
    /// 说明。
    pub description: String,
}

impl HelpEntry {
    /// 创建帮助条目。
    pub fn new(key: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            description: description.into(),
        }
    }
}

/// 帮助分组。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpSection {
    /// 分组标题。
    pub title: String,
    /// 条目列表。
    pub entries: Vec<HelpEntry>,
}

impl HelpSection {
    /// 创建帮助分组。
    pub fn new(title: impl Into<String>, entries: Vec<HelpEntry>) -> Self {
        Self {
            title: title.into(),
            entries,
        }
    }
}

/// 帮助屏幕状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpScreenState {
    /// 帮助分组。
    pub sections: Vec<HelpSection>,
    /// 选中的分组索引。
    pub selected_section: usize,
    /// 选中的条目索引。
    pub selected_entry: usize,
    /// 是否已取消。
    pub cancelled: bool,
}

impl HelpScreenState {
    /// 创建帮助屏幕。
    pub fn new(sections: Vec<HelpSection>) -> Self {
        Self {
            sections,
            selected_section: 0,
            selected_entry: 0,
            cancelled: false,
        }
    }

    /// 默认帮助内容。
    pub fn default_help() -> Self {
        Self::default_help_for_locale(get_language())
    }

    /// 指定语言的默认帮助内容。
    pub fn default_help_for_locale(locale: Locale) -> Self {
        let catalog = I18nCatalog::builtin();
        Self::new(vec![
            HelpSection::new(
                catalog.t(locale, "helpScreen.general"),
                vec![
                    HelpEntry::new("/help", catalog.t(locale, "helpScreen.showThisHelp")),
                    HelpEntry::new("/settings", catalog.t(locale, "helpScreen.openSettings")),
                    HelpEntry::new("/doctor", catalog.t(locale, "helpScreen.runDiagnostics")),
                    HelpEntry::new("/clear", catalog.t(locale, "helpScreen.clearConversation")),
                    HelpEntry::new("/exit", catalog.t(locale, "helpScreen.exitApplication")),
                ],
            ),
            HelpSection::new(
                catalog.t(locale, "helpScreen.navigation"),
                vec![
                    HelpEntry::new(
                        "Ctrl+C",
                        catalog.t(locale, "helpScreen.cancelCurrentOperation"),
                    ),
                    HelpEntry::new("Ctrl+L", catalog.t(locale, "helpScreen.clearScreen")),
                    HelpEntry::new("Ctrl+K", catalog.t(locale, "helpScreen.searchHistory")),
                    HelpEntry::new("Ctrl+G", catalog.t(locale, "helpScreen.globalSearch")),
                    HelpEntry::new("Tab", catalog.t(locale, "helpScreen.autocomplete")),
                ],
            ),
            HelpSection::new(
                catalog.t(locale, "helpScreen.mcp"),
                vec![
                    HelpEntry::new("/mcp", catalog.t(locale, "helpScreen.showMcpServerStatus")),
                    HelpEntry::new(
                        "/mcp restart",
                        catalog.t(locale, "helpScreen.restartMcpServers"),
                    ),
                ],
            ),
            HelpSection::new(
                catalog.t(locale, "helpScreen.agents"),
                vec![
                    HelpEntry::new("/agents", catalog.t(locale, "helpScreen.listAgents")),
                    HelpEntry::new(
                        "/agent <name>",
                        catalog.t(locale, "helpScreen.switchToAgent"),
                    ),
                ],
            ),
        ])
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        let section = &self.sections[self.selected_section];
        if self.selected_entry + 1 < section.entries.len() {
            self.selected_entry += 1;
        } else if self.selected_section + 1 < self.sections.len() {
            self.selected_section += 1;
            self.selected_entry = 0;
        }
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        if self.selected_entry > 0 {
            self.selected_entry -= 1;
        } else if self.selected_section > 0 {
            self.selected_section -= 1;
            self.selected_entry = self.sections[self.selected_section].entries.len() - 1;
        }
    }

    /// 应用按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        match event.code {
            KeyCode::Escape => self.cancelled = true,
            KeyCode::Up => self.move_up(),
            KeyCode::Down => self.move_down(),
            _ => {}
        }
    }

    /// 渲染帮助屏幕。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染帮助屏幕。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![UiNode::styled_text(
            catalog.t(locale, "help.title"),
            TextStyle::bold(),
        )];
        rows.push(UiNode::EmptyLine);

        for (si, section) in self.sections.iter().enumerate() {
            rows.push(UiNode::styled_text(&section.title, TextStyle::bold()));
            for (ei, entry) in section.entries.iter().enumerate() {
                let selected = si == self.selected_section && ei == self.selected_entry;
                let pointer = if selected { "> " } else { "  " };
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };
                rows.push(UiNode::styled_text(
                    format!("{pointer}{:<16} {}", entry.key, entry.description),
                    style,
                ));
            }
            rows.push(UiNode::EmptyLine);
        }

        rows.push(UiNode::styled_text(
            catalog.t(locale, "helpScreen.footer"),
            TextStyle::dim(),
        ));
        pane(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_screen_render() {
        let state = HelpScreenState::default_help_for_locale(Locale::En);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 30).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Help"));
        assert!(output.contains("/help"));
        assert!(output.contains("/settings"));
        assert!(output.contains("General"));
        assert!(output.contains("Navigation"));
    }

    #[test]
    fn help_screen_render_uses_chinese_locale() {
        let state = HelpScreenState::default_help_for_locale(Locale::Zh);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 30).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::Zh));
        assert!(output.contains("帮助"));
        assert!(output.contains("通用"));
        assert!(output.contains("导航"));
        assert!(output.contains("显示此帮助"));
        assert!(output.contains("↑↓ 导航  Esc 返回"));
    }

    #[test]
    fn help_screen_navigation() {
        let mut state = HelpScreenState::default_help_for_locale(Locale::En);
        assert_eq!(state.selected_section, 0);
        assert_eq!(state.selected_entry, 0);

        state.move_down();
        assert_eq!(state.selected_entry, 1);

        // Navigate past all 5 entries in first section (indices 0-4)
        for _ in 0..4 {
            state.move_down();
        }
        assert_eq!(state.selected_section, 1);
        assert_eq!(state.selected_entry, 0);
    }

    #[test]
    fn help_screen_up_navigation() {
        let mut state = HelpScreenState::default_help_for_locale(Locale::En);
        state.selected_section = 1;
        state.selected_entry = 0;

        state.move_up();
        // 应换行到上一部分的最后一个条目
        assert_eq!(state.selected_section, 0);
    }

    #[test]
    fn help_screen_cancel() {
        let mut state = HelpScreenState::default_help_for_locale(Locale::En);
        assert!(!state.cancelled);
        state.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert!(state.cancelled);
    }
}
