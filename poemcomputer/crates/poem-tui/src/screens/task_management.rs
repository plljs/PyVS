//! 任务管理屏幕。
//!
//! 本模块对齐 TS 任务管理页面，提供任务列表和详情查看。

use crate::{KeyCode, KeyEvent, TextStyle, TuiColor, UiNode, pane};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// 任务状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    /// 待处理。
    Pending,
    /// 运行中。
    Running,
    /// 已完成。
    Completed,
    /// 失败。
    Failed,
    /// 已取消。
    Cancelled,
}

impl TaskStatus {
    /// 状态图标。
    pub fn icon(self) -> &'static str {
        match self {
            TaskStatus::Pending => "○",
            TaskStatus::Running => "●",
            TaskStatus::Completed => "✓",
            TaskStatus::Failed => "✗",
            TaskStatus::Cancelled => "◌",
        }
    }

    /// 状态颜色。
    pub fn color(self) -> TuiColor {
        match self {
            TaskStatus::Pending => TuiColor::Dim,
            TaskStatus::Running => TuiColor::Suggestion,
            TaskStatus::Completed => TuiColor::Success,
            TaskStatus::Failed => TuiColor::Error,
            TaskStatus::Cancelled => TuiColor::Dim,
        }
    }

    /// 状态标签。
    pub fn label(self) -> String {
        self.label_for_locale(Locale::En)
    }

    /// 指定语言的状态标签。
    pub fn label_for_locale(self, locale: Locale) -> String {
        let catalog = I18nCatalog::builtin();
        match self {
            TaskStatus::Pending => catalog.t(locale, "taskManagement.status.pending"),
            TaskStatus::Running => catalog.t(locale, "taskManagement.status.running"),
            TaskStatus::Completed => catalog.t(locale, "taskManagement.status.completed"),
            TaskStatus::Failed => catalog.t(locale, "taskManagement.status.failed"),
            TaskStatus::Cancelled => catalog.t(locale, "taskManagement.status.cancelled"),
        }
    }
}

/// 任务条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskItem {
    /// 任务 ID。
    pub id: String,
    /// 任务标题。
    pub title: String,
    /// 任务状态。
    pub status: TaskStatus,
    /// 分配给。
    pub assignee: Option<String>,
    /// 进度（0-100）。
    pub progress: Option<u8>,
    /// 创建时间标签。
    pub created_at: String,
}

impl TaskItem {
    /// 创建任务条目。
    pub fn new(id: impl Into<String>, title: impl Into<String>, status: TaskStatus) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            status,
            assignee: None,
            progress: None,
            created_at: String::new(),
        }
    }

    /// 设置分配者。
    pub fn with_assignee(mut self, assignee: impl Into<String>) -> Self {
        self.assignee = Some(assignee.into());
        self
    }

    /// 设置进度。
    pub fn with_progress(mut self, progress: u8) -> Self {
        self.progress = Some(progress.min(100));
        self
    }

    /// 设置创建时间。
    pub fn with_created_at(mut self, time: impl Into<String>) -> Self {
        self.created_at = time.into();
        self
    }
}

/// 任务管理屏幕状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskManagementState {
    /// 任务列表。
    pub tasks: Vec<TaskItem>,
    /// 选中索引。
    pub selected: usize,
    /// 是否显示详情。
    pub show_detail: bool,
    /// 过滤状态。
    pub filter: Option<TaskStatus>,
}

impl TaskManagementState {
    /// 创建任务管理屏幕。
    pub fn new(tasks: Vec<TaskItem>) -> Self {
        Self {
            tasks,
            selected: 0,
            show_detail: false,
            filter: None,
        }
    }

    /// 示例数据。
    pub fn sample() -> Self {
        Self::new(vec![
            TaskItem::new("t1", "Implement screen manager", TaskStatus::Completed)
                .with_assignee("agent-coder")
                .with_progress(100)
                .with_created_at("2 hours ago"),
            TaskItem::new("t2", "Write unit tests", TaskStatus::Running)
                .with_assignee("agent-tester")
                .with_progress(60)
                .with_created_at("1 hour ago"),
            TaskItem::new("t3", "Review PR #42", TaskStatus::Pending)
                .with_assignee("agent-reviewer")
                .with_created_at("30 min ago"),
            TaskItem::new("t4", "Deploy to staging", TaskStatus::Pending)
                .with_created_at("10 min ago"),
            TaskItem::new("t5", "Fix memory leak", TaskStatus::Failed)
                .with_assignee("agent-coder")
                .with_progress(30)
                .with_created_at("3 hours ago"),
        ])
    }

    /// 当前任务。
    pub fn current_task(&self) -> Option<&TaskItem> {
        self.tasks.get(self.selected)
    }

    /// 可见任务（应用过滤后）。
    pub fn visible_tasks(&self) -> Vec<&TaskItem> {
        self.tasks
            .iter()
            .filter(|t| self.filter.is_none_or(|f| t.status == f))
            .collect()
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        let visible_count = self.visible_tasks().len();
        if self.selected + 1 < visible_count {
            self.selected += 1;
        }
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    /// 切换详情显示。
    pub fn toggle_detail(&mut self) {
        self.show_detail = !self.show_detail;
    }

    /// 设置过滤。
    pub fn set_filter(&mut self, filter: Option<TaskStatus>) {
        self.filter = filter;
        self.selected = 0;
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        match event.code {
            KeyCode::Up => self.move_up(),
            KeyCode::Down => self.move_down(),
            KeyCode::Enter | KeyCode::Char('d') => self.toggle_detail(),
            KeyCode::Char('1') => self.set_filter(None),
            KeyCode::Char('2') => self.set_filter(Some(TaskStatus::Running)),
            KeyCode::Char('3') => self.set_filter(Some(TaskStatus::Pending)),
            KeyCode::Char('4') => self.set_filter(Some(TaskStatus::Completed)),
            KeyCode::Char('5') => self.set_filter(Some(TaskStatus::Failed)),
            _ => {}
        }
    }

    /// 渲染任务管理屏幕。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染任务管理屏幕。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![UiNode::styled_text(
            catalog.t(locale, "taskManagement.title"),
            TextStyle::bold(),
        )];
        rows.push(UiNode::EmptyLine);

        // 过滤器标签
        let filter_label = match self.filter {
            None => catalog.t(locale, "taskManagement.filter.all"),
            Some(status) => status.label_for_locale(locale),
        };
        let filter_text = catalog.t_with_params(
            locale,
            "taskManagement.filterLabel",
            &[("filter", &filter_label)],
        );
        rows.push(UiNode::styled_text(filter_text, TextStyle::dim()));
        rows.push(UiNode::EmptyLine);

        let visible = self.visible_tasks();
        if visible.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "taskManagement.empty"),
                TextStyle::dim(),
            ));
        } else {
            for (i, task) in visible.iter().enumerate() {
                let selected = i == self.selected;
                let pointer = if selected { "> " } else { "  " };
                let status_style = TextStyle::color(task.status.color());
                let row_style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };

                let assignee = task
                    .assignee
                    .as_deref()
                    .map(|a| format!(" [{a}]"))
                    .unwrap_or_default();

                let progress = task.progress.map(|p| format!(" {p}%")).unwrap_or_default();

                rows.push(UiNode::row(vec![
                    UiNode::text(pointer),
                    UiNode::styled_text(task.status.icon(), status_style),
                    UiNode::text(" "),
                    UiNode::styled_text(
                        format!("{}{}{}", task.title, assignee, progress),
                        row_style,
                    ),
                ]));
            }
        }

        // 详情面板
        if self.show_detail
            && let Some(task) = self.current_task()
        {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                catalog.t(locale, "taskManagement.detailHeader"),
                TextStyle::dim(),
            ));
            rows.push(UiNode::text(catalog.t_with_params(
                locale,
                "taskManagement.detail.id",
                &[("id", &task.id)],
            )));
            rows.push(UiNode::text(catalog.t_with_params(
                locale,
                "taskManagement.detail.title",
                &[("title", &task.title)],
            )));
            let status_label = task.status.label_for_locale(locale);
            rows.push(UiNode::text(catalog.t_with_params(
                locale,
                "taskManagement.detail.status",
                &[("status", &status_label)],
            )));
            if let Some(assignee) = &task.assignee {
                rows.push(UiNode::text(catalog.t_with_params(
                    locale,
                    "taskManagement.detail.assignee",
                    &[("assignee", assignee)],
                )));
            }
            if let Some(progress) = task.progress {
                let progress_text = progress.to_string();
                rows.push(UiNode::text(catalog.t_with_params(
                    locale,
                    "taskManagement.detail.progress",
                    &[("progress", &progress_text)],
                )));
            }
            if !task.created_at.is_empty() {
                rows.push(UiNode::text(catalog.t_with_params(
                    locale,
                    "taskManagement.detail.created",
                    &[("created", &task.created_at)],
                )));
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            catalog.t(locale, "taskManagement.footer"),
            TextStyle::dim(),
        ));

        pane(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_management_render() {
        let state = TaskManagementState::sample();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 24).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Tasks"));
        assert!(output.contains("Implement screen manager"));
        assert!(output.contains("Write unit tests"));
    }

    #[test]
    fn task_management_render_uses_chinese_locale() {
        let mut state = TaskManagementState::sample();
        state.toggle_detail();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 24).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::Zh));
        assert!(output.contains("任务"));
        assert!(output.contains("筛选"));
        assert!(output.contains("详情"));
        assert!(output.contains("状态"));
    }

    #[test]
    fn task_management_navigation() {
        let mut state = TaskManagementState::sample();
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn task_management_detail() {
        let mut state = TaskManagementState::sample();
        assert!(!state.show_detail);
        state.toggle_detail();
        assert!(state.show_detail);

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 24).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Detail"));
        assert!(output.contains("agent-coder"));
    }

    #[test]
    fn task_management_filter() {
        let mut state = TaskManagementState::sample();
        assert_eq!(state.visible_tasks().len(), 5);

        state.set_filter(Some(TaskStatus::Running));
        assert_eq!(state.visible_tasks().len(), 1);

        state.set_filter(Some(TaskStatus::Completed));
        assert_eq!(state.visible_tasks().len(), 1);

        state.set_filter(None);
        assert_eq!(state.visible_tasks().len(), 5);
    }

    #[test]
    fn task_status_display() {
        assert_eq!(TaskStatus::Running.icon(), "●");
        assert_eq!(TaskStatus::Completed.label(), "completed");
        assert_eq!(TaskStatus::Failed.color(), TuiColor::Error);
    }
}
