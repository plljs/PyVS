//! 会话管理。
//!
//! 提供会话后台化、恢复、预览和切换功能。

use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// 会话状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    /// 活跃。
    Active,
    /// 后台运行。
    Background,
    /// 已暂停。
    Paused,
    /// 已完成。
    Completed,
    /// 已断开。
    Disconnected,
}

impl SessionStatus {
    pub fn icon(self) -> &'static str {
        match self {
            SessionStatus::Active => "●",
            SessionStatus::Background => "◐",
            SessionStatus::Paused => "⏸",
            SessionStatus::Completed => "✓",
            SessionStatus::Disconnected => "⊘",
        }
    }

    pub fn style(self) -> TextStyle {
        match self {
            SessionStatus::Active => TextStyle::color(TuiColor::Success),
            SessionStatus::Background => TextStyle::color(TuiColor::Suggestion),
            SessionStatus::Paused => TextStyle::color(TuiColor::Warning),
            SessionStatus::Completed => TextStyle::color(TuiColor::Dim),
            SessionStatus::Disconnected => TextStyle::color(TuiColor::Error),
        }
    }

    pub fn label(self) -> String {
        self.label_for_locale(get_language())
    }

    /// 指定语言的状态标签。
    pub fn label_for_locale(self, locale: Locale) -> String {
        let catalog = I18nCatalog::builtin();
        match self {
            SessionStatus::Active => catalog.t(locale, "sessionManager.status.active"),
            SessionStatus::Background => catalog.t(locale, "sessionManager.status.background"),
            SessionStatus::Paused => catalog.t(locale, "sessionManager.status.paused"),
            SessionStatus::Completed => catalog.t(locale, "sessionManager.status.completed"),
            SessionStatus::Disconnected => catalog.t(locale, "sessionManager.status.disconnected"),
        }
    }
}

/// 会话信息。
#[derive(Debug, Clone, PartialEq)]
pub struct SessionInfo {
    /// 会话 ID。
    pub id: String,
    /// 会话名称。
    pub name: String,
    /// 状态。
    pub status: SessionStatus,
    /// 消息数。
    pub message_count: usize,
    /// 模型。
    pub model: String,
    /// 工作目录。
    pub cwd: String,
    /// 创建时间（秒）。
    pub created_at_secs: u64,
    /// 最后活动时间（秒）。
    pub last_active_secs: u64,
    /// 摘要。
    pub summary: Option<String>,
    /// 后台任务数。
    pub background_tasks: usize,
}

impl SessionInfo {
    /// 创建会话。
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            status: SessionStatus::Active,
            message_count: 0,
            model: String::new(),
            cwd: String::new(),
            created_at_secs: 0,
            last_active_secs: 0,
            summary: None,
            background_tasks: 0,
        }
    }

    /// 格式化持续时间。
    pub fn format_duration(&self, current_secs: u64) -> String {
        let elapsed = current_secs.saturating_sub(self.created_at_secs);
        if elapsed < 60 {
            format!("{}s", elapsed)
        } else if elapsed < 3600 {
            format!("{}m", elapsed / 60)
        } else {
            format!("{}h{}m", elapsed / 3600, (elapsed % 3600) / 60)
        }
    }

    /// 格式化最后活动时间。
    pub fn format_last_active(&self, current_secs: u64) -> String {
        self.format_last_active_for_locale(current_secs, get_language())
    }

    /// 按指定语言格式化最后活动时间。
    pub fn format_last_active_for_locale(&self, current_secs: u64, locale: Locale) -> String {
        let catalog = I18nCatalog::builtin();
        let elapsed = current_secs.saturating_sub(self.last_active_secs);
        if elapsed < 60 {
            catalog.t(locale, "sessionManager.time.justNow")
        } else if elapsed < 3600 {
            catalog.t_with_params(
                locale,
                "sessionManager.time.minutesAgo",
                &[("minutes", &(elapsed / 60).to_string())],
            )
        } else {
            catalog.t_with_params(
                locale,
                "sessionManager.time.hoursAgo",
                &[("hours", &(elapsed / 3600).to_string())],
            )
        }
    }

    /// 渲染会话列表项。
    pub fn render_list_item(&self, selected: bool, current_secs: u64) -> UiNode {
        self.render_list_item_for_locale(selected, current_secs, get_language())
    }

    /// 按指定语言渲染会话列表项。
    pub fn render_list_item_for_locale(
        &self,
        selected: bool,
        current_secs: u64,
        locale: Locale,
    ) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let prefix = if selected { "> " } else { "  " };
        let style = if selected {
            TextStyle::color(TuiColor::Suggestion)
        } else {
            TextStyle::default()
        };

        let mut parts = vec![
            UiNode::styled_text(prefix, style.clone()),
            UiNode::styled_text(format!("{} ", self.status.icon()), self.status.style()),
            UiNode::styled_text(&self.name, style),
        ];

        // 消息数
        parts.push(UiNode::styled_text(
            format!(
                " ({})",
                catalog.t_with_params(
                    locale,
                    "sessionManager.messageCount",
                    &[("count", &self.message_count.to_string())],
                )
            ),
            TextStyle::dim(),
        ));

        // 后台任务
        if self.background_tasks > 0 {
            parts.push(UiNode::styled_text(
                format!(" ⚡{}", self.background_tasks),
                TextStyle::color(TuiColor::Suggestion),
            ));
        }

        // 最后活动
        parts.push(UiNode::styled_text(
            format!(
                " {}",
                self.format_last_active_for_locale(current_secs, locale)
            ),
            TextStyle::dim(),
        ));

        UiNode::row(parts)
    }
}

/// 会话管理器状态。
#[derive(Debug, Clone, PartialEq)]
pub struct SessionManagerState {
    /// 会话列表。
    pub sessions: Vec<SessionInfo>,
    /// 当前活跃会话索引。
    pub active_index: usize,
    /// 选中索引（面板中）。
    pub selected: usize,
    /// 是否显示面板。
    pub show_panel: bool,
    /// 当前时间（秒）。
    pub current_secs: u64,
}

impl SessionManagerState {
    /// 创建会话管理器。
    pub fn new() -> Self {
        Self {
            sessions: Vec::new(),
            active_index: 0,
            selected: 0,
            show_panel: false,
            current_secs: 0,
        }
    }

    /// 添加会话。
    pub fn add_session(&mut self, session: SessionInfo) {
        self.sessions.push(session);
    }

    /// 获取当前活跃会话。
    pub fn active_session(&self) -> Option<&SessionInfo> {
        self.sessions.get(self.active_index)
    }

    /// 切换到后台。
    pub fn background_current(&mut self) {
        if let Some(session) = self.sessions.get_mut(self.active_index) {
            session.status = SessionStatus::Background;
        }
    }

    /// 恢复会话。
    pub fn resume(&mut self, index: usize) {
        if let Some(session) = self.sessions.get(index)
            && (session.status == SessionStatus::Background
                || session.status == SessionStatus::Paused)
        {
            // 先把当前活跃的放到后台
            if let Some(current) = self.sessions.get_mut(self.active_index)
                && current.status == SessionStatus::Active
            {
                current.status = SessionStatus::Background;
            }
            // 恢复目标会话
            self.sessions[index].status = SessionStatus::Active;
            self.active_index = index;
        }
    }

    /// 切换面板。
    pub fn toggle_panel(&mut self) {
        self.show_panel = !self.show_panel;
        if self.show_panel {
            self.selected = self.active_index;
        }
    }

    /// 向上选择。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 向下选择。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.sessions.len() {
            self.selected += 1;
        }
    }

    /// 恢复选中的会话。
    pub fn resume_selected(&mut self) {
        self.resume(self.selected);
        self.show_panel = false;
    }

    /// 设置当前时间。
    pub fn set_time(&mut self, secs: u64) {
        self.current_secs = secs;
    }

    /// 后台会话数。
    pub fn background_count(&self) -> usize {
        self.sessions
            .iter()
            .filter(|s| s.status == SessionStatus::Background)
            .count()
    }

    /// 渲染会话列表面板。
    pub fn render_panel(&self) -> UiNode {
        self.render_panel_for_locale(get_language())
    }

    /// 按指定语言渲染会话列表面板。
    pub fn render_panel_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![UiNode::row(vec![
            UiNode::styled_text(catalog.t(locale, "sessionManager.title"), TextStyle::bold()),
            UiNode::text("  "),
            UiNode::styled_text(
                format!(
                    "({})",
                    catalog.t_with_params(
                        locale,
                        "sessionManager.backgroundCount",
                        &[("count", &self.background_count().to_string())],
                    )
                ),
                TextStyle::dim(),
            ),
        ])];
        rows.push(UiNode::EmptyLine);

        if self.sessions.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "sessionManager.empty"),
                TextStyle::dim(),
            ));
        } else {
            for (i, session) in self.sessions.iter().enumerate() {
                rows.push(session.render_list_item_for_locale(
                    i == self.selected,
                    self.current_secs,
                    locale,
                ));

                // 选中时显示详情
                if i == self.selected {
                    rows.push(UiNode::styled_text(
                        format!(
                            "    {}  {}",
                            catalog.t_with_params(
                                locale,
                                "sessionManager.detail.model",
                                &[("model", &session.model)],
                            ),
                            catalog.t_with_params(
                                locale,
                                "sessionManager.detail.cwd",
                                &[("cwd", &session.cwd)],
                            ),
                        ),
                        TextStyle::dim(),
                    ));
                    if let Some(summary) = &session.summary {
                        rows.push(UiNode::styled_text(
                            format!("    {}", summary),
                            TextStyle::dim(),
                        ));
                    }
                }
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            catalog.t(locale, "sessionManager.footer"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }

    /// 渲染状态栏提示（后台会话指示）。
    pub fn render_status_hint(&self) -> Option<UiNode> {
        self.render_status_hint_for_locale(get_language())
    }

    /// 按指定语言渲染状态栏提示。
    pub fn render_status_hint_for_locale(&self, locale: Locale) -> Option<UiNode> {
        let bg = self.background_count();
        if bg == 0 {
            return None;
        }
        Some(UiNode::styled_text(
            format!(
                " ⚡{}",
                I18nCatalog::builtin().t_with_params(
                    locale,
                    "sessionManager.statusHint",
                    &[("count", &bg.to_string())],
                )
            ),
            TextStyle::color(TuiColor::Suggestion),
        ))
    }
}

impl Default for SessionManagerState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_status_display() {
        assert_eq!(SessionStatus::Active.icon(), "●");
        assert_eq!(SessionStatus::Background.icon(), "◐");
        assert_eq!(SessionStatus::Active.label_for_locale(Locale::En), "active");
        assert_eq!(
            SessionStatus::Background.label_for_locale(Locale::Zh),
            "后台"
        );
    }

    #[test]
    fn session_info_builder() {
        let session = SessionInfo::new("s1", "Main Session")
            .with_model("claude-sonnet-4-20250514")
            .with_cwd("/home/user/project");
        assert_eq!(session.id, "s1");
        assert_eq!(session.name, "Main Session");
        assert_eq!(session.model, "claude-sonnet-4-20250514");
    }

    #[test]
    fn session_info_format_duration() {
        let mut session = SessionInfo::new("s1", "Test");
        session.created_at_secs = 100;
        assert_eq!(session.format_duration(130), "30s");
        assert_eq!(session.format_duration(160), "1m");
        assert_eq!(session.format_duration(3700), "1h0m");
    }

    #[test]
    fn session_info_format_last_active() {
        let mut session = SessionInfo::new("s1", "Test");
        session.last_active_secs = 100;
        assert_eq!(
            session.format_last_active_for_locale(110, Locale::En),
            "just now"
        );
        assert_eq!(
            session.format_last_active_for_locale(160, Locale::En),
            "1m ago"
        );
        assert_eq!(
            session.format_last_active_for_locale(3700, Locale::En),
            "1h ago"
        );
        assert_eq!(
            session.format_last_active_for_locale(110, Locale::Zh),
            "刚刚"
        );
    }

    #[test]
    fn session_manager_add() {
        let mut mgr = SessionManagerState::new();
        mgr.add_session(SessionInfo::new("s1", "First"));
        mgr.add_session(SessionInfo::new("s2", "Second"));
        assert_eq!(mgr.sessions.len(), 2);
    }

    #[test]
    fn session_manager_background() {
        let mut mgr = SessionManagerState::new();
        mgr.add_session(SessionInfo::new("s1", "Main"));
        mgr.background_current();
        assert_eq!(mgr.sessions[0].status, SessionStatus::Background);
        assert_eq!(mgr.background_count(), 1);
    }

    #[test]
    fn session_manager_resume() {
        let mut mgr = SessionManagerState::new();
        mgr.add_session(SessionInfo::new("s1", "First"));
        mgr.add_session(SessionInfo::new("s2", "Second"));
        mgr.active_index = 0;
        mgr.sessions[0].status = SessionStatus::Active;

        mgr.background_current();
        mgr.sessions[1].status = SessionStatus::Background;
        mgr.resume(1);

        assert_eq!(mgr.sessions[0].status, SessionStatus::Background);
        assert_eq!(mgr.sessions[1].status, SessionStatus::Active);
        assert_eq!(mgr.active_index, 1);
    }

    #[test]
    fn session_manager_panel() {
        let mut mgr = SessionManagerState::new();
        mgr.add_session(SessionInfo::new("s1", "Test"));
        assert!(!mgr.show_panel);
        mgr.toggle_panel();
        assert!(mgr.show_panel);
        mgr.toggle_panel();
        assert!(!mgr.show_panel);
    }

    #[test]
    fn session_manager_navigation() {
        let mut mgr = SessionManagerState::new();
        mgr.add_session(SessionInfo::new("s1", "A"));
        mgr.add_session(SessionInfo::new("s2", "B"));
        mgr.show_panel = true;
        assert_eq!(mgr.selected, 0);
        mgr.move_down();
        assert_eq!(mgr.selected, 1);
        mgr.move_up();
        assert_eq!(mgr.selected, 0);
    }

    #[test]
    fn session_manager_render_panel() {
        let mut mgr = SessionManagerState::new();
        mgr.current_secs = 1000;
        let mut s = SessionInfo::new("s1", "Main Session");
        s.model = "claude-sonnet-4-20250514".to_string();
        s.cwd = "/home".to_string();
        s.message_count = 42;
        s.last_active_secs = 900;
        mgr.add_session(s);

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&mgr.render_panel_for_locale(Locale::En));
        assert!(output.contains("Sessions"));
        assert!(output.contains("Main Session"));
        assert!(output.contains("42 msgs"));
    }

    #[test]
    fn session_manager_render_panel_uses_chinese_locale() {
        let mut mgr = SessionManagerState::new();
        mgr.current_secs = 1000;
        let mut s = SessionInfo::new("s1", "Main Session");
        s.model = "poem-model".to_string();
        s.cwd = "/home".to_string();
        s.message_count = 42;
        s.last_active_secs = 990;
        s.status = SessionStatus::Background;
        mgr.add_session(s);

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&mgr.render_panel_for_locale(Locale::Zh));
        assert!(output.contains("会话"));
        assert!(output.contains("1 个后台"));
        assert!(output.contains("42 条消息"));
        assert!(output.contains("刚刚"));
        assert!(output.contains("模型：poem-model"));
        assert!(output.contains("目录：/home"));
        assert!(output.contains("Enter 恢复"));
    }

    #[test]
    fn session_manager_render_status_hint() {
        let mut mgr = SessionManagerState::new();
        assert!(mgr.render_status_hint().is_none());

        mgr.add_session(SessionInfo::new("s1", "BG").with_status(SessionStatus::Background));
        let hint = mgr.render_status_hint();
        assert!(hint.is_some());
    }

    #[test]
    fn session_manager_resume_selected() {
        let mut mgr = SessionManagerState::new();
        mgr.add_session(SessionInfo::new("s1", "First").with_status(SessionStatus::Active));
        mgr.add_session(SessionInfo::new("s2", "Second").with_status(SessionStatus::Background));
        mgr.selected = 1;
        mgr.show_panel = true;

        mgr.resume_selected();
        assert_eq!(mgr.sessions[1].status, SessionStatus::Active);
        assert_eq!(mgr.sessions[0].status, SessionStatus::Background);
        assert!(!mgr.show_panel);
    }

    // 用于测试的辅助 trait 扩展
    trait SessionInfoExt {
        fn with_model(self, model: &str) -> Self;
        fn with_cwd(self, cwd: &str) -> Self;
        fn with_status(self, status: SessionStatus) -> Self;
    }

    impl SessionInfoExt for SessionInfo {
        fn with_model(mut self, model: &str) -> Self {
            self.model = model.to_string();
            self
        }
        fn with_cwd(mut self, cwd: &str) -> Self {
            self.cwd = cwd.to_string();
            self
        }
        fn with_status(mut self, status: SessionStatus) -> Self {
            self.status = status;
            self
        }
    }
}
