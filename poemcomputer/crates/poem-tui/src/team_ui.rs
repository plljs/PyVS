use crate::{TextStyle, TuiColor, TuiError, UiNode};
use poem_i18n::{I18nCatalog, get_language, t};

/// 任务 UI 状态。
///
/// 状态覆盖后台任务列表中的常见状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskUiStatus {
    /// 等待中。
    Pending,
    /// 运行中。
    Running,
    /// 已完成。
    Done,
    /// 失败。
    Failed,
}

impl TaskUiStatus {
    /// 返回状态文本。
    pub fn as_str(self) -> &'static str {
        match self {
            TaskUiStatus::Pending => "pending",
            TaskUiStatus::Running => "running",
            TaskUiStatus::Done => "done",
            TaskUiStatus::Failed => "failed",
        }
    }

    fn translation_key(self) -> &'static str {
        match self {
            Self::Pending => "tui.team.status.pending",
            Self::Running => "tui.team.status.running",
            Self::Done => "tui.team.status.done",
            Self::Failed => "tui.team.status.failed",
        }
    }
}

/// 任务列表项。
///
/// 项保存任务 ID、标题、状态和摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskListItem {
    /// 任务 ID。
    pub id: String,
    /// 标题。
    pub title: String,
    /// 状态。
    pub status: TaskUiStatus,
    /// 摘要。
    pub summary: String,
}

impl TaskListItem {
    /// 创建任务列表项。
    ///
    /// `id` 是任务 ID；`title` 是标题；`status` 是状态。
    pub fn new(id: impl Into<String>, title: impl Into<String>, status: TaskUiStatus) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            status,
            summary: String::new(),
        }
    }
}

/// 队友视图项。
///
/// 项保存 agent 名称、角色和当前活动。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeammateView {
    /// 名称。
    pub name: String,
    /// 角色。
    pub role: String,
    /// 当前活动。
    pub activity: String,
}

impl TeammateView {
    /// 创建队友视图项。
    ///
    /// `name` 是名称；`role` 是角色；`activity` 是活动。
    pub fn new(
        name: impl Into<String>,
        role: impl Into<String>,
        activity: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            role: role.into(),
            activity: activity.into(),
        }
    }
}

/// 后台导航状态。
///
/// 状态保存当前焦点和任务/队友集合。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundNavigationState {
    /// 任务集合。
    pub tasks: Vec<TaskListItem>,
    /// 队友集合。
    pub teammates: Vec<TeammateView>,
    /// 选中任务索引。
    pub selected_task: usize,
}

impl BackgroundNavigationState {
    /// 创建后台导航状态。
    ///
    /// `tasks` 是任务集合；`teammates` 是队友集合。
    pub fn new(tasks: Vec<TaskListItem>, teammates: Vec<TeammateView>) -> Result<Self, TuiError> {
        if tasks.is_empty() {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.taskListEmpty"),
            });
        }
        Ok(Self {
            tasks,
            teammates,
            selected_task: 0,
        })
    }

    /// 向下移动焦点。
    ///
    /// 返回值是新的任务索引。
    pub fn move_down(&mut self) -> usize {
        self.selected_task = (self.selected_task + 1).min(self.tasks.len() - 1);
        self.selected_task
    }

    /// 渲染后台导航视图。
    ///
    /// 返回值包含任务列表和队友视图。
    pub fn render(&self) -> UiNode {
        UiNode::column(vec![
            render_task_list(self),
            render_teammates(&self.teammates),
        ])
    }
}

/// 渲染任务列表。
///
/// `state` 是后台导航状态；返回值是任务列表节点。
pub fn render_task_list(state: &BackgroundNavigationState) -> UiNode {
    let catalog = I18nCatalog::builtin();
    let locale = get_language();
    let mut rows = vec![UiNode::styled_text(
        catalog.t(locale, "tui.team.tasks"),
        TextStyle::bold(),
    )];
    rows.extend(state.tasks.iter().enumerate().map(|(index, task)| {
        let pointer = if index == state.selected_task {
            "> "
        } else {
            "  "
        };
        let style = match task.status {
            TaskUiStatus::Failed => TextStyle::color(TuiColor::Error),
            TaskUiStatus::Done => TextStyle::color(TuiColor::Success),
            _ => TextStyle::default(),
        };
        let status = catalog.t(locale, task.status.translation_key());
        UiNode::styled_text(
            format!("{pointer}{} [{status}] {}", task.id, task.title),
            style,
        )
    }));
    UiNode::column(rows)
}

/// 渲染队友视图。
///
/// `teammates` 是队友集合；返回值是队友节点。
pub fn render_teammates(teammates: &[TeammateView]) -> UiNode {
    let catalog = I18nCatalog::builtin();
    let locale = get_language();
    let mut rows = vec![UiNode::styled_text(
        catalog.t(locale, "tui.team.title"),
        TextStyle::bold(),
    )];
    if teammates.is_empty() {
        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.team.empty"),
            TextStyle::dim(),
        ));
    } else {
        rows.extend(teammates.iter().map(|mate| {
            UiNode::text(format!("{} ({}) - {}", mate.name, mate.role, mate.activity))
        }));
    }
    UiNode::column(rows)
}
