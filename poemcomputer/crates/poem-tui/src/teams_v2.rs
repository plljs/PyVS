use crate::{TextStyle, TuiColor, TuiError, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language, t};

const TEAMMATE_STATUS_IDLE: &str = "idle";
const TEAMMATE_STATUS_WORKING: &str = "working";
const TEAMMATE_STATUS_WAITING: &str = "waiting";
const TEAMMATE_STATUS_OFFLINE: &str = "offline";
const TEAMMATE_STATUS_ERROR: &str = "error";

/// 队友状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeammateStatus {
    /// 空闲。
    Idle,
    /// 工作中。
    Working,
    /// 等待中。
    Waiting,
    /// 离线。
    Offline,
    /// 错误。
    Error,
}

impl TeammateStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            TeammateStatus::Idle => TEAMMATE_STATUS_IDLE,
            TeammateStatus::Working => TEAMMATE_STATUS_WORKING,
            TeammateStatus::Waiting => TEAMMATE_STATUS_WAITING,
            TeammateStatus::Offline => TEAMMATE_STATUS_OFFLINE,
            TeammateStatus::Error => TEAMMATE_STATUS_ERROR,
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            TeammateStatus::Idle => "○",
            TeammateStatus::Working => "●",
            TeammateStatus::Waiting => "◌",
            TeammateStatus::Offline => "○",
            TeammateStatus::Error => "✗",
        }
    }

    pub fn color(self) -> TuiColor {
        match self {
            TeammateStatus::Idle => TuiColor::Dim,
            TeammateStatus::Working => TuiColor::Success,
            TeammateStatus::Waiting => TuiColor::Warning,
            TeammateStatus::Offline => TuiColor::Dim,
            TeammateStatus::Error => TuiColor::Error,
        }
    }
}

/// 队友信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeammateInfo {
    /// 名称。
    pub name: String,
    /// 角色。
    pub role: String,
    /// 状态。
    pub status: TeammateStatus,
    /// 当前活动。
    pub activity: String,
    /// Agent 类型。
    pub agent_type: Option<String>,
    /// 已完成任务数。
    pub completed_tasks: usize,
    /// 错误信息。
    pub error: Option<String>,
}

impl TeammateInfo {
    /// 创建队友信息。
    pub fn new(
        name: impl Into<String>,
        role: impl Into<String>,
        status: TeammateStatus,
        activity: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            role: role.into(),
            status,
            activity: activity.into(),
            agent_type: None,
            completed_tasks: 0,
            error: None,
        }
    }

    /// 渲染队友列表项。
    pub fn render_list_item(&self, selected: bool) -> UiNode {
        self.render_list_item_for_locale(selected, get_language())
    }

    /// 按指定语言渲染队友列表项。
    pub fn render_list_item_for_locale(&self, selected: bool, _locale: Locale) -> UiNode {
        let pointer = if selected { "> " } else { "  " };
        let style = TextStyle::color(self.status.color());
        UiNode::styled_text(
            format!(
                "{pointer}{} ({}) {} {}",
                self.name,
                self.role,
                self.status.icon(),
                self.activity,
            ),
            style,
        )
    }

    /// 渲染队友详情。
    pub fn render_detail(&self) -> UiNode {
        self.render_detail_for_locale(get_language())
    }

    /// 按指定语言渲染队友详情。
    pub fn render_detail_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();
        let status = teammate_status_label_for_locale(self.status, locale);

        rows.push(UiNode::row(vec![
            UiNode::styled_text(&self.name, TextStyle::bold()),
            UiNode::text("  "),
            UiNode::styled_text(format!("[{status}]"), TextStyle::color(self.status.color())),
        ]));

        rows.push(UiNode::text(catalog.t_with_params(
            locale,
            "team.detail.role",
            &[("role", &self.role)],
        )));

        if let Some(agent_type) = &self.agent_type {
            rows.push(UiNode::text(catalog.t_with_params(
                locale,
                "team.detail.type",
                &[("type", agent_type)],
            )));
        }

        rows.push(UiNode::text(catalog.t_with_params(
            locale,
            "team.detail.activity",
            &[("activity", &self.activity)],
        )));
        let completed = self.completed_tasks.to_string();
        rows.push(UiNode::text(catalog.t_with_params(
            locale,
            "team.detail.completed",
            &[("completed", &completed)],
        )));

        if let Some(error) = &self.error {
            rows.push(UiNode::styled_text(
                catalog.t_with_params(locale, "team.detail.error", &[("error", error)]),
                TextStyle::color(TuiColor::Error),
            ));
        }

        UiNode::column(rows)
    }
}

/// 团队配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamConfig {
    /// 团队名称。
    pub name: String,
    /// 成员列表。
    pub members: Vec<TeammateInfo>,
    /// 任务总数。
    pub total_tasks: usize,
    /// 已完成任务数。
    pub completed_tasks: usize,
}

impl TeamConfig {
    /// 创建团队配置。
    pub fn new(name: impl Into<String>, members: Vec<TeammateInfo>) -> Self {
        Self {
            name: name.into(),
            members,
            total_tasks: 0,
            completed_tasks: 0,
        }
    }

    /// 渲染团队概览。
    pub fn render_overview(&self) -> UiNode {
        self.render_overview_for_locale(get_language())
    }

    /// 按指定语言渲染团队概览。
    pub fn render_overview_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();

        rows.push(UiNode::styled_text(
            catalog.t_with_params(locale, "team.overview.title", &[("name", &self.name)]),
            TextStyle::bold(),
        ));
        let members = self.members.len().to_string();
        let completed = self.completed_tasks.to_string();
        let total = self.total_tasks.to_string();
        rows.push(UiNode::text(catalog.t_with_params(
            locale,
            "team.overview.counts",
            &[
                ("members", &members),
                ("completed", &completed),
                ("total", &total),
            ],
        )));
        rows.push(UiNode::EmptyLine);

        // 成员状态摘要
        let working = self
            .members
            .iter()
            .filter(|m| m.status == TeammateStatus::Working)
            .count();
        let idle = self
            .members
            .iter()
            .filter(|m| m.status == TeammateStatus::Idle)
            .count();
        let working = working.to_string();
        let idle = idle.to_string();
        rows.push(UiNode::text(catalog.t_with_params(
            locale,
            "team.overview.statusCounts",
            &[("working", &working), ("idle", &idle)],
        )));

        UiNode::column(rows)
    }
}

/// 团队视图状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamViewState {
    /// 团队配置。
    pub config: TeamConfig,
    /// 选中成员索引。
    pub selected_member: usize,
    /// 是否显示详情。
    pub show_detail: bool,
}

impl TeamViewState {
    /// 创建团队视图。
    pub fn new(config: TeamConfig) -> Result<Self, TuiError> {
        if config.members.is_empty() {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.teamRequiresMember"),
            });
        }
        Ok(Self {
            config,
            selected_member: 0,
            show_detail: false,
        })
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        self.selected_member = (self.selected_member + 1).min(self.config.members.len() - 1);
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        self.selected_member = self.selected_member.saturating_sub(1);
    }

    /// 切换详情。
    pub fn toggle_detail(&mut self) {
        self.show_detail = !self.show_detail;
    }

    /// 返回当前成员。
    pub fn current_member(&self) -> Option<&TeammateInfo> {
        self.config.members.get(self.selected_member)
    }

    /// 渲染团队视图。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染团队视图。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();

        // 概览
        rows.push(self.config.render_overview_for_locale(locale));
        rows.push(UiNode::EmptyLine);

        // 成员列表
        rows.push(UiNode::styled_text(
            catalog.t(locale, "team.members"),
            TextStyle::bold(),
        ));
        for (i, member) in self.config.members.iter().enumerate() {
            rows.push(member.render_list_item_for_locale(i == self.selected_member, locale));
        }

        // 详情
        if self.show_detail {
            rows.push(UiNode::EmptyLine);
            if let Some(member) = self.current_member() {
                rows.push(member.render_detail_for_locale(locale));
            }
        }

        UiNode::column(rows)
    }
}

fn teammate_status_label_for_locale(status: TeammateStatus, locale: Locale) -> String {
    let catalog = I18nCatalog::builtin();
    match status {
        TeammateStatus::Idle => catalog.t(locale, "team.status.idle"),
        TeammateStatus::Working => catalog.t(locale, "team.status.working"),
        TeammateStatus::Waiting => catalog.t(locale, "team.status.waiting"),
        TeammateStatus::Offline => catalog.t(locale, "team.status.offline"),
        TeammateStatus::Error => catalog.t(locale, "team.status.error"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_team() -> TeamConfig {
        let members = vec![
            TeammateInfo::new(
                "Alice",
                "planner",
                TeammateStatus::Working,
                "reviewing plan",
            ),
            TeammateInfo::new("Bob", "coder", TeammateStatus::Idle, "waiting"),
            TeammateInfo::new(
                "Charlie",
                "tester",
                TeammateStatus::Working,
                "running tests",
            ),
        ];
        let mut config = TeamConfig::new("DevTeam", members);
        config.total_tasks = 10;
        config.completed_tasks = 5;
        config
    }

    #[test]
    fn teammate_status_display() {
        assert_eq!(TeammateStatus::Working.as_str(), "working");
        assert_eq!(TeammateStatus::Idle.icon(), "○");
        assert_eq!(TeammateStatus::Working.icon(), "●");
    }

    #[test]
    fn teammate_list_item() {
        let member = TeammateInfo::new("Alice", "planner", TeammateStatus::Working, "reviewing");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&member.render_list_item(false));
        assert!(output.contains("Alice"));
        assert!(output.contains("planner"));
        assert!(output.contains("reviewing"));
    }

    #[test]
    fn teammate_detail() {
        let mut member = TeammateInfo::new("Bob", "coder", TeammateStatus::Idle, "waiting");
        member.agent_type = Some("general".to_string());
        member.completed_tasks = 3;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&member.render_detail_for_locale(Locale::En));
        assert!(output.contains("Bob"));
        assert!(output.contains("coder"));
        assert!(output.contains("general"));
        assert!(output.contains("completed: 3"));
    }

    #[test]
    fn team_config_overview() {
        let config = sample_team();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&config.render_overview_for_locale(Locale::En));
        assert!(output.contains("Team: DevTeam"));
        assert!(output.contains("3"));
        assert!(output.contains("5/10"));
    }

    #[test]
    fn team_view_navigation() {
        let config = sample_team();
        let mut view = TeamViewState::new(config).unwrap();
        assert_eq!(view.selected_member, 0);
        view.move_down();
        assert_eq!(view.selected_member, 1);
        view.move_down();
        assert_eq!(view.selected_member, 2);
        view.move_up();
        assert_eq!(view.selected_member, 1);
    }

    #[test]
    fn team_view_render_snapshot() {
        let config = sample_team();
        let view = TeamViewState::new(config).unwrap();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&view.render_for_locale(Locale::En));
        assert!(output.contains("Team: DevTeam"));
        assert!(output.contains("Members"));
        assert!(output.contains("Alice"));
        assert!(output.contains("Bob"));
    }

    #[test]
    fn team_view_render_uses_chinese_locale() {
        let config = sample_team();
        let mut view = TeamViewState::new(config).unwrap();
        view.toggle_detail();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&view.render_for_locale(Locale::Zh));
        assert!(output.contains("团队：DevTeam"));
        assert!(output.contains("成员"));
        assert!(output.contains("角色"));
        assert!(output.contains("已完成"));
    }

    #[test]
    fn team_view_with_detail() {
        let config = sample_team();
        let mut view = TeamViewState::new(config).unwrap();
        view.toggle_detail();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&view.render());
        assert!(output.contains("Alice"));
    }

    #[test]
    fn team_view_rejects_empty() {
        let config = TeamConfig::new("Empty", vec![]);
        assert!(TeamViewState::new(config).is_err());
    }

    #[test]
    fn teammate_with_error() {
        let mut member = TeammateInfo::new("Err", "worker", TeammateStatus::Error, "crashed");
        member.error = Some("OOM".to_string());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&member.render_detail());
        assert!(output.contains("OOM"));
    }
}
