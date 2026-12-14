//! Sidebar widget for ratatui.
//!
//! Renders a toggleable sidebar with session list, file tree, or tool list.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, Widget};

use crate::views::theme::Theme;
use poem_i18n::{I18nCatalog, Locale, get_language};

/// Sidebar content mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarMode {
    /// Session list.
    Sessions,
    /// File tree.
    Files,
    /// Tool list.
    Tools,
}

impl SidebarMode {
    pub fn label(self) -> &'static str {
        match self {
            SidebarMode::Sessions => "Sessions",
            SidebarMode::Files => "Files",
            SidebarMode::Tools => "Tools",
        }
    }

    pub fn label_for_locale(self, locale: Locale) -> String {
        I18nCatalog::builtin().t(locale, self.translation_key())
    }

    fn translation_key(self) -> &'static str {
        match self {
            SidebarMode::Sessions => "tui.sidebar.sessions",
            SidebarMode::Files => "tui.sidebar.files",
            SidebarMode::Tools => "tui.sidebar.tools",
        }
    }
}

/// Sidebar state.
#[derive(Debug, Clone)]
pub struct Sidebar {
    /// Whether sidebar is visible.
    pub visible: bool,
    /// Current content mode.
    pub mode: SidebarMode,
    /// Session names.
    pub sessions: Vec<String>,
    /// Selected session index.
    pub selected_session: usize,
    /// File paths.
    pub files: Vec<String>,
    /// Selected file index.
    pub selected_file: usize,
    /// Tool names.
    pub tools: Vec<String>,
    /// Selected tool index.
    pub selected_tool: usize,
    /// Sidebar width.
    pub width: u16,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            visible: false,
            mode: SidebarMode::Sessions,
            sessions: Vec::new(),
            selected_session: 0,
            files: Vec::new(),
            selected_file: 0,
            tools: Vec::new(),
            selected_tool: 0,
            width: 30,
        }
    }
}

impl Sidebar {
    /// Create a new sidebar.
    pub fn new() -> Self {
        Self::default()
    }

    /// Toggle visibility.
    pub fn toggle(&mut self) {
        self.visible = !self.visible;
    }

    /// Cycle to the next mode.
    pub fn next_mode(&mut self) {
        self.mode = match self.mode {
            SidebarMode::Sessions => SidebarMode::Files,
            SidebarMode::Files => SidebarMode::Tools,
            SidebarMode::Tools => SidebarMode::Sessions,
        };
    }

    /// Move selection up.
    pub fn select_up(&mut self) {
        match self.mode {
            SidebarMode::Sessions => {
                self.selected_session = self.selected_session.saturating_sub(1);
            }
            SidebarMode::Files => {
                self.selected_file = self.selected_file.saturating_sub(1);
            }
            SidebarMode::Tools => {
                self.selected_tool = self.selected_tool.saturating_sub(1);
            }
        }
    }

    /// Move selection down.
    pub fn select_down(&mut self) {
        match self.mode {
            SidebarMode::Sessions => {
                if !self.sessions.is_empty() {
                    self.selected_session =
                        (self.selected_session + 1).min(self.sessions.len() - 1);
                }
            }
            SidebarMode::Files => {
                if !self.files.is_empty() {
                    self.selected_file = (self.selected_file + 1).min(self.files.len() - 1);
                }
            }
            SidebarMode::Tools => {
                if !self.tools.is_empty() {
                    self.selected_tool = (self.selected_tool + 1).min(self.tools.len() - 1);
                }
            }
        }
    }

    /// Render the sidebar.
    pub fn render_widget(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        self.render_widget_for_locale(area, buf, theme, get_language());
    }

    /// Render the sidebar using an explicit locale.
    pub fn render_widget_for_locale(
        &self,
        area: Rect,
        buf: &mut Buffer,
        theme: &Theme,
        locale: Locale,
    ) {
        if !self.visible {
            return;
        }

        let title = self.mode.label_for_locale(locale);
        let block = theme.block(&title);

        let items: Vec<ListItem<'_>> = match self.mode {
            SidebarMode::Sessions => self
                .sessions
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let style = if i == self.selected_session {
                        theme.selection
                    } else {
                        Style::default()
                    };
                    ListItem::new(Line::from(Span::styled(format!("  {s}"), style)))
                })
                .collect(),
            SidebarMode::Files => self
                .files
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    let style = if i == self.selected_file {
                        theme.selection
                    } else {
                        Style::default()
                    };
                    ListItem::new(Line::from(Span::styled(format!("  {f}"), style)))
                })
                .collect(),
            SidebarMode::Tools => self
                .tools
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let style = if i == self.selected_tool {
                        theme.selection
                    } else {
                        Style::default()
                    };
                    ListItem::new(Line::from(Span::styled(format!("  {t}"), style)))
                })
                .collect(),
        };

        let list = List::new(items).block(block);
        Widget::render(list, area, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_toggle() {
        let mut sidebar = Sidebar::new();
        assert!(!sidebar.visible);
        sidebar.toggle();
        assert!(sidebar.visible);
        sidebar.toggle();
        assert!(!sidebar.visible);
    }

    #[test]
    fn sidebar_mode_cycle() {
        let mut sidebar = Sidebar::new();
        assert_eq!(sidebar.mode, SidebarMode::Sessions);
        sidebar.next_mode();
        assert_eq!(sidebar.mode, SidebarMode::Files);
        sidebar.next_mode();
        assert_eq!(sidebar.mode, SidebarMode::Tools);
        sidebar.next_mode();
        assert_eq!(sidebar.mode, SidebarMode::Sessions);
    }

    #[test]
    fn sidebar_selection_navigation() {
        let mut sidebar = Sidebar::new();
        sidebar.sessions = vec![
            "session1".to_string(),
            "session2".to_string(),
            "session3".to_string(),
        ];
        sidebar.visible = true;

        sidebar.select_down();
        assert_eq!(sidebar.selected_session, 1);
        sidebar.select_down();
        assert_eq!(sidebar.selected_session, 2);
        sidebar.select_down();
        assert_eq!(sidebar.selected_session, 2); // clamped
        sidebar.select_up();
        assert_eq!(sidebar.selected_session, 1);
    }

    #[test]
    fn sidebar_files_selection() {
        let mut sidebar = Sidebar::new();
        sidebar.mode = SidebarMode::Files;
        sidebar.files = vec!["file1.rs".to_string(), "file2.rs".to_string()];

        sidebar.select_down();
        assert_eq!(sidebar.selected_file, 1);
        sidebar.select_up();
        assert_eq!(sidebar.selected_file, 0);
        sidebar.select_up();
        assert_eq!(sidebar.selected_file, 0); // clamped at 0
    }
}
