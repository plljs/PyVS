//! 任务列表组件。
//!
//! 渲染后台任务列表，显示任务状态和进度。

use poem_i18n::{t, t_with_params};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::state::{TaskInfo, TaskStatus};
use crate::theme::Theme;

/// 任务列表组件。
///
/// 纯渲染组件，不持有状态。
pub struct TaskList;

impl TaskList {
    /// 渲染任务列表。
    ///
    /// `area` 是渲染区域；`tasks` 是任务列表；`theme` 是主题。
    pub fn render(area: Rect, buf: &mut Buffer, tasks: &[TaskInfo], theme: &Theme) {
        let block = theme.block("任务");
        let inner = block.inner(area);
        Widget::render(block, area, buf);

        if tasks.is_empty() {
            let empty_line = Line::from(Span::styled(t("tui.noTasks"), theme.dim));
            let paragraph = Paragraph::new(empty_line);
            Widget::render(paragraph, inner, buf);
            return;
        }

        let lines: Vec<Line> = tasks
            .iter()
            .map(|task| {
                let (status_icon, status_style) = match task.status {
                    TaskStatus::Pending => ("○", theme.dim),
                    TaskStatus::Running => ("⟳", theme.warning),
                    TaskStatus::Completed => ("✓", theme.success),
                    TaskStatus::Failed => ("✗", theme.error),
                };

                let mut spans = vec![
                    Span::styled(format!(" {status_icon} "), status_style),
                    Span::styled(
                        &task.title,
                        ratatui::style::Style::default().fg(theme.foreground),
                    ),
                ];

                // 显示进度
                if let Some(progress) = task.progress {
                    spans.push(Span::styled(format!(" [{progress}%]"), theme.dim));
                }

                Line::from(spans)
            })
            .collect();

        let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
        Widget::render(paragraph, inner, buf);
    }

    /// 渲染任务列表（带标题计数）。
    ///
    /// `area` 是渲染区域；`tasks` 是任务列表；`theme` 是主题。
    pub fn render_with_count(area: Rect, buf: &mut Buffer, tasks: &[TaskInfo], theme: &Theme) {
        let running = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Running)
            .count();
        let title = if running > 0 {
            t_with_params("tui.tasksRunning", &[("count", &running.to_string())])
        } else {
            t_with_params("tui.tasksTotal", &[("count", &tasks.len().to_string())])
        };
        let block = theme.block(&title);
        let inner = block.inner(area);
        Widget::render(block, area, buf);

        if tasks.is_empty() {
            let empty_line = Line::from(Span::styled(t("tui.noTasks"), theme.dim));
            let paragraph = Paragraph::new(empty_line);
            Widget::render(paragraph, inner, buf);
            return;
        }

        let lines: Vec<Line> = tasks
            .iter()
            .map(|task| {
                let (status_icon, status_style) = match task.status {
                    TaskStatus::Pending => ("○", theme.dim),
                    TaskStatus::Running => ("⟳", theme.warning),
                    TaskStatus::Completed => ("✓", theme.success),
                    TaskStatus::Failed => ("✗", theme.error),
                };

                let mut spans = vec![
                    Span::styled(format!(" {status_icon} "), status_style),
                    Span::styled(
                        &task.title,
                        ratatui::style::Style::default().fg(theme.foreground),
                    ),
                ];

                if let Some(progress) = task.progress {
                    spans.push(Span::styled(format!(" [{progress}%]"), theme.dim));
                }

                Line::from(spans)
            })
            .collect();

        let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
        Widget::render(paragraph, inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tasks() -> Vec<TaskInfo> {
        vec![
            TaskInfo {
                id: "task-1".to_string(),
                title: "编译项目".to_string(),
                status: TaskStatus::Running,
                progress: Some(50),
            },
            TaskInfo {
                id: "task-2".to_string(),
                title: "运行测试".to_string(),
                status: TaskStatus::Pending,
                progress: None,
            },
            TaskInfo {
                id: "task-3".to_string(),
                title: "代码审查".to_string(),
                status: TaskStatus::Completed,
                progress: Some(100),
            },
        ]
    }

    /// 校验任务列表渲染不崩溃。
    #[test]
    fn task_list_renders() {
        let tasks = sample_tasks();
        let theme = Theme::default();
        let area = Rect::new(0, 0, 60, 8);
        let mut buf = Buffer::empty(area);
        TaskList::render(area, &mut buf, &tasks, &theme);
    }

    /// 校验空任务列表渲染不崩溃。
    #[test]
    fn task_list_renders_empty() {
        let tasks = vec![];
        let theme = Theme::default();
        let area = Rect::new(0, 0, 60, 5);
        let mut buf = Buffer::empty(area);
        TaskList::render(area, &mut buf, &tasks, &theme);
    }

    /// 校验带计数的任务列表渲染不崩溃。
    #[test]
    fn task_list_renders_with_count() {
        let tasks = sample_tasks();
        let theme = Theme::default();
        let area = Rect::new(0, 0, 60, 8);
        let mut buf = Buffer::empty(area);
        TaskList::render_with_count(area, &mut buf, &tasks, &theme);
    }

    /// 校验所有任务状态渲染不崩溃。
    #[test]
    fn task_status_all_variants() {
        let tasks = vec![
            TaskInfo {
                id: "1".to_string(),
                title: "pending".to_string(),
                status: TaskStatus::Pending,
                progress: None,
            },
            TaskInfo {
                id: "2".to_string(),
                title: "running".to_string(),
                status: TaskStatus::Running,
                progress: None,
            },
            TaskInfo {
                id: "3".to_string(),
                title: "completed".to_string(),
                status: TaskStatus::Completed,
                progress: Some(100),
            },
            TaskInfo {
                id: "4".to_string(),
                title: "failed".to_string(),
                status: TaskStatus::Failed,
                progress: None,
            },
        ];
        let theme = Theme::default();
        let area = Rect::new(0, 0, 60, 10);
        let mut buf = Buffer::empty(area);
        TaskList::render(area, &mut buf, &tasks, &theme);
    }

    /// 校验带计数的空列表渲染不崩溃。
    #[test]
    fn task_list_with_count_empty() {
        let tasks = vec![];
        let theme = Theme::default();
        let area = Rect::new(0, 0, 40, 5);
        let mut buf = Buffer::empty(area);
        TaskList::render_with_count(area, &mut buf, &tasks, &theme);
    }
}
