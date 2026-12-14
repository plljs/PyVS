//! 后台任务管理组件。
//!
//! 提供后台任务对话框和任务状态显示。

use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::t;

/// 后台任务状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundTaskStatus {
    /// 运行中。
    Running,
    /// 完成。
    Completed,
    /// 失败。
    Failed,
    /// 已取消。
    Canceled,
}

impl BackgroundTaskStatus {
    /// 返回颜色。
    pub fn color(self) -> TuiColor {
        match self {
            BackgroundTaskStatus::Running => TuiColor::Suggestion,
            BackgroundTaskStatus::Completed => TuiColor::Success,
            BackgroundTaskStatus::Failed => TuiColor::Error,
            BackgroundTaskStatus::Canceled => TuiColor::Dim,
        }
    }

    /// 返回标签。
    pub fn label(self) -> String {
        match self {
            BackgroundTaskStatus::Running => t("backgroundTasks.running"),
            BackgroundTaskStatus::Completed => t("backgroundTasks.completed"),
            BackgroundTaskStatus::Failed => t("backgroundTasks.failed"),
            BackgroundTaskStatus::Canceled => t("backgroundTasks.canceled"),
        }
    }

    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            BackgroundTaskStatus::Running => "⟳",
            BackgroundTaskStatus::Completed => "✓",
            BackgroundTaskStatus::Failed => "✗",
            BackgroundTaskStatus::Canceled => "⊘",
        }
    }
}

/// 后台任务条目。
#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundTaskEntry {
    /// 任务 ID。
    pub id: String,
    /// 任务名称。
    pub name: String,
    /// 状态。
    pub status: BackgroundTaskStatus,
    /// 进度消息。
    pub progress_message: Option<String>,
    /// 已运行时间（毫秒）。
    pub elapsed_ms: u64,
    /// Agent 名称。
    pub agent_name: Option<String>,
}

impl BackgroundTaskEntry {
    /// 创建。
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            status: BackgroundTaskStatus::Running,
            progress_message: None,
            elapsed_ms: 0,
            agent_name: None,
        }
    }

    /// 格式化已运行时间。
    pub fn elapsed_display(&self) -> String {
        let secs = self.elapsed_ms / 1000;
        let mins = secs / 60;
        let secs = secs % 60;
        if mins > 0 {
            format!("{mins}m{secs}s")
        } else {
            format!("{secs}s")
        }
    }
}

/// 后台任务对话框状态。
#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundTasksDialogState {
    /// 任务列表。
    pub tasks: Vec<BackgroundTaskEntry>,
    /// 当前选中。
    pub cursor: usize,
    /// 是否打开。
    pub open: bool,
}

impl BackgroundTasksDialogState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            tasks: Vec::new(),
            cursor: 0,
            open: false,
        }
    }

    /// 运行中的任务数。
    pub fn running_count(&self) -> usize {
        self.tasks
            .iter()
            .filter(|t| t.status == BackgroundTaskStatus::Running)
            .count()
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::row(vec![
            UiNode::styled_text(t("backgroundTasks.title"), TextStyle::bold()),
            UiNode::styled_text(
                format!(
                    " ({} {})",
                    self.running_count(),
                    t("backgroundTasks.runningSuffix")
                ),
                TextStyle::dim(),
            ),
        ]));
        rows.push(UiNode::EmptyLine);

        if self.tasks.is_empty() {
            rows.push(UiNode::styled_text(
                t("backgroundTasks.empty"),
                TextStyle::dim(),
            ));
        } else {
            for (i, task) in self.tasks.iter().enumerate() {
                let selected = i == self.cursor;
                let prefix = if selected { "> " } else { "  " };
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };

                let mut parts = vec![
                    UiNode::styled_text(prefix, style.clone()),
                    UiNode::styled_text(
                        format!("{} ", task.status.icon()),
                        TextStyle::color(task.status.color()),
                    ),
                    UiNode::styled_text(&task.name, style),
                ];

                if task.status == BackgroundTaskStatus::Running {
                    parts.push(UiNode::styled_text(
                        format!(" ({})", task.elapsed_display()),
                        TextStyle::dim(),
                    ));
                }

                if let Some(ref agent) = task.agent_name {
                    parts.push(UiNode::styled_text(format!(" [{agent}]"), TextStyle::dim()));
                }

                rows.push(UiNode::row(parts));

                if let Some(ref msg) = task.progress_message {
                    rows.push(UiNode::styled_text(format!("    {msg}"), TextStyle::dim()));
                }
            }
        }

        UiNode::column(rows)
    }
}

impl Default for BackgroundTasksDialogState {
    fn default() -> Self {
        Self::new()
    }
}

/// 后台任务状态行显示。
#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundTaskStatusLine {
    /// 运行中的任务数。
    pub running: usize,
    /// 完成的任务数。
    pub completed: usize,
    /// 是否显示。
    pub visible: bool,
}

impl BackgroundTaskStatusLine {
    /// 创建。
    pub fn new() -> Self {
        Self {
            running: 0,
            completed: 0,
            visible: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.visible || (self.running == 0 && self.completed == 0) {
            return UiNode::EmptyLine;
        }

        let mut parts = Vec::new();
        if self.running > 0 {
            parts.push(UiNode::styled_text(
                format!("⟳ {} {}", self.running, t("backgroundTasks.runningSuffix")),
                TextStyle::color(TuiColor::Suggestion),
            ));
        }
        if self.completed > 0 {
            parts.push(UiNode::styled_text(
                format!("✓ {} {}", self.completed, t("backgroundTasks.done")),
                TextStyle::color(TuiColor::Success),
            ));
        }

        UiNode::row(parts)
    }
}

impl Default for BackgroundTaskStatusLine {
    fn default() -> Self {
        Self::new()
    }
}

/// 后台任务导航状态。
#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundNavigationState {
    /// 是否显示导航。
    pub visible: bool,
    /// 当前任务索引。
    pub current_index: usize,
    /// 总任务数。
    pub total: usize,
}

impl BackgroundNavigationState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            visible: false,
            current_index: 0,
            total: 0,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.visible || self.total == 0 {
            return UiNode::EmptyLine;
        }

        UiNode::styled_text(
            format!(
                "{} {}/{}",
                t("backgroundTasks.task"),
                self.current_index + 1,
                self.total
            ),
            TextStyle::dim(),
        )
    }
}

impl Default for BackgroundNavigationState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_task_status() {
        assert!(!BackgroundTaskStatus::Running.label().is_empty());
        assert_eq!(BackgroundTaskStatus::Failed.icon(), "✗");
    }

    #[test]
    fn background_task_entry() {
        let mut task = BackgroundTaskEntry::new("t1", "Build project");
        task.elapsed_ms = 5000;
        assert_eq!(task.elapsed_display(), "5s");
        task.elapsed_ms = 65000;
        assert_eq!(task.elapsed_display(), "1m5s");
    }

    #[test]
    fn background_tasks_dialog() {
        let mut state = BackgroundTasksDialogState::new();
        state.tasks.push(BackgroundTaskEntry::new("t1", "task1"));
        state.tasks.push(BackgroundTaskEntry::new("t2", "task2"));
        state.open = true;
        assert_eq!(state.running_count(), 2);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("task1"));
        assert!(output.contains("running") || output.contains("运行中"));
    }

    #[test]
    fn background_task_status_line() {
        let mut state = BackgroundTaskStatusLine::new();
        state.running = 2;
        state.completed = 3;
        state.visible = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("running") || output.contains("运行中"));
        assert!(
            output.contains("done") || output.contains("已完成"),
            "rendered status line: {output:?}"
        );
    }

    #[test]
    fn background_navigation() {
        let mut state = BackgroundNavigationState::new();
        state.visible = true;
        state.current_index = 2;
        state.total = 5;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(20, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("3/5"), "rendered navigation: {output:?}");
    }
}
