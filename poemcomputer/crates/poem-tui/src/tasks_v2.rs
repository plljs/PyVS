use crate::{TextStyle, TuiColor, TuiError, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language, t};

/// 任务状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    /// 等待中。
    Pending,
    /// 运行中。
    Running,
    /// 已完成。
    Done,
    /// 失败。
    Failed,
    /// 已取消。
    Cancelled,
}

impl TaskStatus {
    /// 返回状态文本。
    pub fn as_str(self) -> &'static str {
        match self {
            TaskStatus::Pending => "pending",
            TaskStatus::Running => "running",
            TaskStatus::Done => "done",
            TaskStatus::Failed => "failed",
            TaskStatus::Cancelled => "cancelled",
        }
    }

    /// 返回指定语言的界面标签。
    pub fn label_for_locale(self, locale: Locale) -> String {
        let key = match self {
            TaskStatus::Pending => "tui.tasks.status.pending",
            TaskStatus::Running => "tui.tasks.status.running",
            TaskStatus::Done => "tui.tasks.status.done",
            TaskStatus::Failed => "tui.tasks.status.failed",
            TaskStatus::Cancelled => "tui.tasks.status.cancelled",
        };
        I18nCatalog::builtin().t(locale, key)
    }

    /// 返回状态颜色。
    pub fn color(self) -> TuiColor {
        match self {
            TaskStatus::Pending => TuiColor::Dim,
            TaskStatus::Running => TuiColor::Suggestion,
            TaskStatus::Done => TuiColor::Success,
            TaskStatus::Failed => TuiColor::Error,
            TaskStatus::Cancelled => TuiColor::Warning,
        }
    }

    /// 返回状态图标。
    pub fn icon(self) -> &'static str {
        match self {
            TaskStatus::Pending => "○",
            TaskStatus::Running => "●",
            TaskStatus::Done => "✓",
            TaskStatus::Failed => "✗",
            TaskStatus::Cancelled => "◌",
        }
    }

    /// 是否为终态。
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled
        )
    }
}

/// 任务日志条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskLogEntry {
    /// 时间戳文本。
    pub timestamp: String,
    /// 日志内容。
    pub message: String,
    /// 日志级别。
    pub level: LogLevel,
}

/// 日志级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
    Debug,
}

impl LogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERR",
            LogLevel::Debug => "DBG",
        }
    }

    pub fn color(self) -> TuiColor {
        match self {
            LogLevel::Info => TuiColor::Text,
            LogLevel::Warn => TuiColor::Warning,
            LogLevel::Error => TuiColor::Error,
            LogLevel::Debug => TuiColor::Dim,
        }
    }
}

/// 任务详情。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskDetail {
    /// 任务 ID。
    pub id: String,
    /// 标题。
    pub title: String,
    /// 状态。
    pub status: TaskStatus,
    /// 摘要。
    pub summary: String,
    /// 进度（0-100）。
    pub progress: Option<u8>,
    /// 日志。
    pub logs: Vec<TaskLogEntry>,
    /// 输出内容。
    pub output: Option<String>,
    /// 错误信息。
    pub error: Option<String>,
    /// 开始时间（秒）。
    pub started_at_secs: Option<u64>,
    /// 结束时间（秒）。
    pub finished_at_secs: Option<u64>,
    /// 开始时间（显示用）。
    pub started_at: Option<String>,
    /// 结束时间（显示用）。
    pub finished_at: Option<String>,
    /// 父任务 ID（用于依赖追踪）。
    pub parent_id: Option<String>,
    /// 子任务 ID 列表。
    pub child_ids: Vec<String>,
    /// 任务标签。
    pub tags: Vec<String>,
    /// 后台运行标志。
    pub background: bool,
}

impl TaskDetail {
    /// 创建任务详情。
    pub fn new(id: impl Into<String>, title: impl Into<String>, status: TaskStatus) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            status,
            summary: String::new(),
            progress: None,
            logs: Vec::new(),
            output: None,
            error: None,
            started_at_secs: None,
            finished_at_secs: None,
            started_at: None,
            finished_at: None,
            parent_id: None,
            child_ids: Vec::new(),
            tags: Vec::new(),
            background: false,
        }
    }

    /// 标记为后台任务。
    pub fn as_background(mut self) -> Self {
        self.background = true;
        self
    }

    /// 设置父任务。
    pub fn with_parent(mut self, parent_id: impl Into<String>) -> Self {
        self.parent_id = Some(parent_id.into());
        self
    }

    /// 添加标签。
    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.push(tag.into());
        self
    }

    /// 添加子任务 ID。
    pub fn add_child(&mut self, child_id: impl Into<String>) {
        self.child_ids.push(child_id.into());
    }

    /// 标记为开始。
    pub fn start(&mut self, time_secs: u64) {
        self.status = TaskStatus::Running;
        self.started_at_secs = Some(time_secs);
    }

    /// 标记为完成。
    pub fn finish(&mut self, time_secs: u64, status: TaskStatus) {
        self.status = status;
        self.finished_at_secs = Some(time_secs);
    }

    /// 计算持续时间（秒）。
    pub fn duration_secs(&self) -> Option<u64> {
        match (self.started_at_secs, self.finished_at_secs) {
            (Some(start), Some(end)) => Some(end.saturating_sub(start)),
            (Some(start), None) => Some(start), // 未完成，返回已运行时间
            _ => None,
        }
    }

    /// 格式化持续时间。
    pub fn format_duration(&self) -> String {
        match self.duration_secs() {
            Some(secs) if secs < 60 => format!("{}s", secs),
            Some(secs) if secs < 3600 => format!("{}m{}s", secs / 60, secs % 60),
            Some(secs) => format!("{}h{}m", secs / 3600, (secs % 3600) / 60),
            None => "-".to_string(),
        }
    }

    /// 添加日志。
    pub fn add_log(&mut self, level: LogLevel, message: impl Into<String>) {
        self.logs.push(TaskLogEntry {
            timestamp: String::new(),
            message: message.into(),
            level,
        });
    }

    pub fn render_list_item(&self, selected: bool) -> UiNode {
        self.render_list_item_for_locale(selected, get_language())
    }

    /// 按指定语言渲染任务列表项。
    pub fn render_list_item_for_locale(&self, selected: bool, locale: Locale) -> UiNode {
        let pointer = if selected { "> " } else { "  " };
        let style = TextStyle::color(self.status.color());
        let progress = self.progress.map(|p| format!(" {p}%")).unwrap_or_default();
        UiNode::styled_text(
            format!(
                "{pointer}{} [{}] {}{} {}",
                self.id,
                self.status.label_for_locale(locale),
                self.title,
                progress,
                self.status.icon(),
            ),
            style,
        )
    }

    /// 渲染任务详情。
    pub fn render_detail(&self) -> UiNode {
        self.render_detail_for_locale(get_language())
    }

    /// 按指定语言渲染任务详情。
    pub fn render_detail_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();

        // 标题
        rows.push(UiNode::row(vec![
            UiNode::styled_text(&self.title, TextStyle::bold()),
            UiNode::text("  "),
            UiNode::styled_text(
                format!("[{}]", self.status.label_for_locale(locale)),
                TextStyle::color(self.status.color()),
            ),
        ]));

        // ID
        rows.push(UiNode::styled_text(
            format!("{} {}", catalog.t(locale, "tui.tasks.detail.id"), self.id),
            TextStyle::dim(),
        ));

        // 时间
        if let Some(started) = &self.started_at {
            rows.push(UiNode::text(format!(
                "{} {}",
                catalog.t(locale, "tui.tasks.detail.started"),
                started
            )));
        }
        if let Some(finished) = &self.finished_at {
            rows.push(UiNode::text(format!(
                "{} {}",
                catalog.t(locale, "tui.tasks.detail.finished"),
                finished
            )));
        }

        // 进度
        if let Some(progress) = self.progress {
            rows.push(UiNode::text(format!(
                "{} {progress}%",
                catalog.t(locale, "tui.tasks.detail.progress")
            )));
        }

        // 摘要
        if !self.summary.is_empty() {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.tasks.detail.summary"),
                TextStyle::bold(),
            ));
            rows.push(UiNode::text(&self.summary));
        }

        // 输出
        if let Some(output) = &self.output {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.tasks.detail.output"),
                TextStyle::bold(),
            ));
            for line in output.lines().take(20) {
                rows.push(UiNode::text(line));
            }
        }

        // 错误
        if let Some(error) = &self.error {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.tasks.detail.error"),
                TextStyle::color(TuiColor::Error),
            ));
            rows.push(UiNode::styled_text(
                error,
                TextStyle::color(TuiColor::Error),
            ));
        }

        // 日志
        if !self.logs.is_empty() {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.tasks.detail.logs"),
                TextStyle::bold(),
            ));
            for log in self.logs.iter().take(30) {
                rows.push(UiNode::styled_text(
                    format!("[{}] {}", log.level.as_str(), log.message),
                    TextStyle::color(log.level.color()),
                ));
            }
        }

        UiNode::column(rows)
    }
}

/// 任务统计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskStats {
    /// 总任务数。
    pub total: usize,
    /// 运行中数量。
    pub running: usize,
    /// 已完成数量。
    pub done: usize,
    /// 失败数量。
    pub failed: usize,
    /// 待处理数量。
    pub pending: usize,
    /// 后台任务数量。
    pub background: usize,
}

impl TaskStats {
    /// 从任务列表计算统计。
    pub fn from_tasks(tasks: &[TaskDetail]) -> Self {
        Self {
            total: tasks.len(),
            running: tasks
                .iter()
                .filter(|t| t.status == TaskStatus::Running)
                .count(),
            done: tasks
                .iter()
                .filter(|t| t.status == TaskStatus::Done)
                .count(),
            failed: tasks
                .iter()
                .filter(|t| t.status == TaskStatus::Failed)
                .count(),
            pending: tasks
                .iter()
                .filter(|t| t.status == TaskStatus::Pending)
                .count(),
            background: tasks.iter().filter(|t| t.background).count(),
        }
    }

    /// 渲染统计摘要。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染统计摘要。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let total = self.total.to_string();
        let background = self.background.to_string();
        UiNode::row(vec![
            UiNode::styled_text(
                catalog.t_with_params(
                    locale,
                    "tui.tasks.stats.total",
                    &[("count", total.as_str())],
                ),
                TextStyle::dim(),
            ),
            UiNode::text("  "),
            UiNode::styled_text(
                format!("● {}", self.running),
                TextStyle::color(TuiColor::Suggestion),
            ),
            UiNode::text("  "),
            UiNode::styled_text(
                format!("✓ {}", self.done),
                TextStyle::color(TuiColor::Success),
            ),
            UiNode::text("  "),
            UiNode::styled_text(
                format!("✗ {}", self.failed),
                TextStyle::color(TuiColor::Error),
            ),
            if self.background > 0 {
                UiNode::styled_text(
                    format!(
                        "  ⚡ {}",
                        catalog.t_with_params(
                            locale,
                            "tui.tasks.stats.background",
                            &[("count", background.as_str())],
                        )
                    ),
                    TextStyle::dim(),
                )
            } else {
                UiNode::text("")
            },
        ])
    }
}

/// 任务过滤器。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskFilter {
    /// 全部。
    All,
    /// 仅运行中。
    Running,
    /// 仅后台。
    Background,
    /// 仅失败。
    Failed,
}

impl TaskFilter {
    /// 过滤任务。
    pub fn matches(&self, task: &TaskDetail) -> bool {
        match self {
            TaskFilter::All => true,
            TaskFilter::Running => task.status == TaskStatus::Running,
            TaskFilter::Background => task.background,
            TaskFilter::Failed => task.status == TaskStatus::Failed,
        }
    }

    /// 显示名称。
    pub fn display_name(self) -> &'static str {
        match self {
            TaskFilter::All => "All",
            TaskFilter::Running => "Running",
            TaskFilter::Background => "Background",
            TaskFilter::Failed => "Failed",
        }
    }

    /// 返回指定语言的界面标签。
    pub fn label_for_locale(self, locale: Locale) -> String {
        let key = match self {
            TaskFilter::All => "tui.tasks.filter.all",
            TaskFilter::Running => "tui.tasks.filter.running",
            TaskFilter::Background => "tui.tasks.filter.background",
            TaskFilter::Failed => "tui.tasks.filter.failed",
        };
        I18nCatalog::builtin().t(locale, key)
    }
}

/// 任务列表状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskListState {
    /// 任务列表。
    pub tasks: Vec<TaskDetail>,
    /// 选中索引。
    pub selected: usize,
    /// 是否显示详情。
    pub show_detail: bool,
    /// 过滤器。
    pub filter: TaskFilter,
    /// 过滤后的索引。
    filtered_indices: Vec<usize>,
}

impl TaskListState {
    /// 创建任务列表。
    pub fn new(tasks: Vec<TaskDetail>) -> Result<Self, TuiError> {
        if tasks.is_empty() {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.taskListEmpty"),
            });
        }
        let indices: Vec<usize> = (0..tasks.len()).collect();
        Ok(Self {
            tasks,
            selected: 0,
            show_detail: false,
            filter: TaskFilter::All,
            filtered_indices: indices,
        })
    }

    /// 创建允许空的任务列表。
    pub fn new_empty() -> Self {
        Self {
            tasks: Vec::new(),
            selected: 0,
            show_detail: false,
            filter: TaskFilter::All,
            filtered_indices: Vec::new(),
        }
    }

    /// 添加任务。
    pub fn add_task(&mut self, task: TaskDetail) {
        let idx = self.tasks.len();
        self.tasks.push(task);
        if self.filter.matches(&self.tasks[idx]) {
            self.filtered_indices.push(idx);
        }
    }

    /// 更新过滤器。
    pub fn set_filter(&mut self, filter: TaskFilter) {
        self.filter = filter;
        self.refilter();
    }

    /// 切换过滤器。
    pub fn cycle_filter(&mut self) {
        self.filter = match self.filter {
            TaskFilter::All => TaskFilter::Running,
            TaskFilter::Running => TaskFilter::Background,
            TaskFilter::Background => TaskFilter::Failed,
            TaskFilter::Failed => TaskFilter::All,
        };
        self.refilter();
    }

    fn refilter(&mut self) {
        self.filtered_indices = self
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| self.filter.matches(t))
            .map(|(i, _)| i)
            .collect();
        self.selected = self
            .selected
            .min(self.filtered_indices.len().saturating_sub(1));
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.filtered_indices.len() {
            self.selected += 1;
        }
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 切换详情视图。
    pub fn toggle_detail(&mut self) {
        self.show_detail = !self.show_detail;
    }

    /// 返回当前任务。
    pub fn current(&self) -> Option<&TaskDetail> {
        self.filtered_indices
            .get(self.selected)
            .and_then(|&i| self.tasks.get(i))
    }

    /// 获取统计信息。
    pub fn stats(&self) -> TaskStats {
        TaskStats::from_tasks(&self.tasks)
    }

    /// 获取运行中的后台任务。
    pub fn running_background(&self) -> Vec<&TaskDetail> {
        self.tasks
            .iter()
            .filter(|t| t.background && t.status == TaskStatus::Running)
            .collect()
    }

    /// 渲染任务列表。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染任务列表。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![UiNode::row(vec![
            UiNode::styled_text(catalog.t(locale, "tui.tasks.title"), TextStyle::bold()),
            UiNode::text("  "),
            UiNode::styled_text(
                format!("[{}]", self.filter.label_for_locale(locale)),
                TextStyle::dim(),
            ),
        ])];
        rows.push(UiNode::EmptyLine);

        rows.push(self.stats().render_for_locale(locale));
        rows.push(UiNode::EmptyLine);

        if self.filtered_indices.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.tasks.empty.filter"),
                TextStyle::dim(),
            ));
        } else {
            for (display_i, &task_i) in self.filtered_indices.iter().enumerate() {
                rows.push(
                    self.tasks[task_i]
                        .render_list_item_for_locale(display_i == self.selected, locale),
                );
            }
        }

        if self.show_detail {
            rows.push(UiNode::EmptyLine);
            if let Some(task) = self.current() {
                rows.push(task.render_detail_for_locale(locale));
            }
        }

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_status_display() {
        assert_eq!(TaskStatus::Running.as_str(), "running");
        assert_eq!(TaskStatus::Done.icon(), "✓");
        assert_eq!(TaskStatus::Failed.icon(), "✗");
    }

    #[test]
    fn task_status_is_terminal() {
        assert!(!TaskStatus::Pending.is_terminal());
        assert!(!TaskStatus::Running.is_terminal());
        assert!(TaskStatus::Done.is_terminal());
        assert!(TaskStatus::Failed.is_terminal());
        assert!(TaskStatus::Cancelled.is_terminal());
    }

    #[test]
    fn task_detail_render_list_item() {
        let task = TaskDetail::new("task-1", "Run tests", TaskStatus::Running);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&task.render_list_item_for_locale(false, Locale::En));
        assert!(output.contains("task-1"));
        assert!(output.contains("Run tests"));
        assert!(output.contains("[running]"));
    }

    #[test]
    fn task_detail_with_progress() {
        let mut task = TaskDetail::new("t1", "Upload", TaskStatus::Running);
        task.progress = Some(75);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&task.render_list_item_for_locale(false, Locale::En));
        assert!(output.contains("75%"));
    }

    #[test]
    fn task_detail_render_detail() {
        let mut task = TaskDetail::new("t1", "Test", TaskStatus::Done);
        task.summary = "All tests passed".to_string();
        task.add_log(LogLevel::Info, "Starting tests");
        task.add_log(LogLevel::Info, "All passed");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&task.render_detail_for_locale(Locale::En));
        assert!(output.contains("Test"));
        assert!(output.contains("[done]"));
        assert!(output.contains("All tests passed"));
        assert!(output.contains("Starting tests"));
    }

    #[test]
    fn task_detail_with_error() {
        let mut task = TaskDetail::new("t1", "Deploy", TaskStatus::Failed);
        task.error = Some("Connection refused".to_string());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&task.render_detail_for_locale(Locale::En));
        assert!(output.contains("Connection refused"));
    }

    #[test]
    fn task_list_navigation() {
        let tasks = vec![
            TaskDetail::new("t1", "First", TaskStatus::Done),
            TaskDetail::new("t2", "Second", TaskStatus::Running),
            TaskDetail::new("t3", "Third", TaskStatus::Pending),
        ];
        let mut state = TaskListState::new(tasks).unwrap();
        assert_eq!(state.selected, 0);
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn task_list_render_snapshot() {
        let tasks = vec![
            TaskDetail::new("t1", "Build", TaskStatus::Done),
            TaskDetail::new("t2", "Test", TaskStatus::Running),
        ];
        let state = TaskListState::new(tasks).unwrap();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Tasks"));
        assert!(output.contains("Build"));
        assert!(output.contains("Test"));
    }

    #[test]
    fn task_list_with_detail() {
        let tasks = vec![TaskDetail::new("t1", "Build", TaskStatus::Done)];
        let mut state = TaskListState::new(tasks).unwrap();
        state.toggle_detail();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Tasks"));
    }

    #[test]
    fn task_list_rejects_empty() {
        assert!(TaskListState::new(vec![]).is_err());
    }

    #[test]
    fn log_level_display() {
        assert_eq!(LogLevel::Info.as_str(), "INFO");
        assert_eq!(LogLevel::Error.as_str(), "ERR");
    }

    // ── Background Task Tracking Tests ──

    #[test]
    fn task_detail_background_flag() {
        let task = TaskDetail::new("bg-1", "Background work", TaskStatus::Running).as_background();
        assert!(task.background);
    }

    #[test]
    fn task_detail_parent_child() {
        let mut parent = TaskDetail::new("p1", "Parent", TaskStatus::Running);
        parent.add_child("c1");
        parent.add_child("c2");
        assert_eq!(parent.child_ids.len(), 2);

        let child = TaskDetail::new("c1", "Child", TaskStatus::Running).with_parent("p1");
        assert_eq!(child.parent_id.as_deref(), Some("p1"));
    }

    #[test]
    fn task_detail_tags() {
        let task = TaskDetail::new("t1", "Tagged", TaskStatus::Pending)
            .with_tag("build")
            .with_tag("ci");
        assert_eq!(task.tags, vec!["build", "ci"]);
    }

    #[test]
    fn task_detail_duration() {
        let mut task = TaskDetail::new("t1", "Timed", TaskStatus::Running);
        task.start(100);
        assert_eq!(task.duration_secs(), Some(100));

        task.finish(150, TaskStatus::Done);
        assert_eq!(task.duration_secs(), Some(50));
        assert_eq!(task.format_duration(), "50s");
    }

    #[test]
    fn task_detail_format_duration_minutes() {
        let mut task = TaskDetail::new("t1", "Long", TaskStatus::Done);
        task.start(0);
        task.finish(125, TaskStatus::Done);
        assert_eq!(task.format_duration(), "2m5s");
    }

    #[test]
    fn task_stats_from_tasks() {
        let tasks = vec![
            TaskDetail::new("t1", "A", TaskStatus::Done),
            TaskDetail::new("t2", "B", TaskStatus::Running),
            TaskDetail::new("t3", "C", TaskStatus::Failed),
            TaskDetail::new("t4", "D", TaskStatus::Pending),
            TaskDetail::new("t5", "E", TaskStatus::Running).as_background(),
        ];
        let stats = TaskStats::from_tasks(&tasks);
        assert_eq!(stats.total, 5);
        assert_eq!(stats.running, 2);
        assert_eq!(stats.done, 1);
        assert_eq!(stats.failed, 1);
        assert_eq!(stats.pending, 1);
        assert_eq!(stats.background, 1);
    }

    #[test]
    fn task_stats_render() {
        let tasks = vec![
            TaskDetail::new("t1", "A", TaskStatus::Done),
            TaskDetail::new("t2", "B", TaskStatus::Running),
        ];
        let stats = TaskStats::from_tasks(&tasks);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 3).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&stats.render_for_locale(Locale::En));
        assert!(output.contains("2 total"));
        assert!(output.contains("1"));
    }

    #[test]
    fn task_filter_all() {
        let task = TaskDetail::new("t1", "A", TaskStatus::Running);
        assert!(TaskFilter::All.matches(&task));
    }

    #[test]
    fn task_filter_running() {
        let running = TaskDetail::new("t1", "A", TaskStatus::Running);
        let done = TaskDetail::new("t2", "B", TaskStatus::Done);
        assert!(TaskFilter::Running.matches(&running));
        assert!(!TaskFilter::Running.matches(&done));
    }

    #[test]
    fn task_filter_background() {
        let bg = TaskDetail::new("t1", "A", TaskStatus::Running).as_background();
        let fg = TaskDetail::new("t2", "B", TaskStatus::Running);
        assert!(TaskFilter::Background.matches(&bg));
        assert!(!TaskFilter::Background.matches(&fg));
    }

    #[test]
    fn task_filter_failed() {
        let failed = TaskDetail::new("t1", "A", TaskStatus::Failed);
        let done = TaskDetail::new("t2", "B", TaskStatus::Done);
        assert!(TaskFilter::Failed.matches(&failed));
        assert!(!TaskFilter::Failed.matches(&done));
    }

    #[test]
    fn task_list_state_filter() {
        let tasks = vec![
            TaskDetail::new("t1", "Running", TaskStatus::Running),
            TaskDetail::new("t2", "Done", TaskStatus::Done),
            TaskDetail::new("t3", "BG", TaskStatus::Running).as_background(),
        ];
        let mut state = TaskListState::new(tasks).unwrap();
        assert_eq!(state.stats().total, 3);

        state.set_filter(TaskFilter::Running);
        // 2 running tasks (t1 and t3)
        assert_eq!(state.filtered_indices.len(), 2);

        state.set_filter(TaskFilter::Background);
        assert_eq!(state.filtered_indices.len(), 1);

        state.set_filter(TaskFilter::All);
        assert_eq!(state.filtered_indices.len(), 3);
    }

    #[test]
    fn task_list_cycle_filter() {
        let tasks = vec![TaskDetail::new("t1", "A", TaskStatus::Running)];
        let mut state = TaskListState::new(tasks).unwrap();
        assert_eq!(state.filter, TaskFilter::All);

        state.cycle_filter();
        assert_eq!(state.filter, TaskFilter::Running);

        state.cycle_filter();
        assert_eq!(state.filter, TaskFilter::Background);

        state.cycle_filter();
        assert_eq!(state.filter, TaskFilter::Failed);

        state.cycle_filter();
        assert_eq!(state.filter, TaskFilter::All);
    }

    #[test]
    fn task_list_new_empty() {
        let mut state = TaskListState::new_empty();
        assert!(state.tasks.is_empty());

        state.add_task(TaskDetail::new("t1", "New", TaskStatus::Pending));
        assert_eq!(state.tasks.len(), 1);
    }

    #[test]
    fn task_list_running_background() {
        let tasks = vec![
            TaskDetail::new("t1", "FG", TaskStatus::Running),
            TaskDetail::new("t2", "BG1", TaskStatus::Running).as_background(),
            TaskDetail::new("t3", "BG2", TaskStatus::Done).as_background(),
            TaskDetail::new("t4", "BG3", TaskStatus::Running).as_background(),
        ];
        let state = TaskListState::new(tasks).unwrap();
        let bg_running = state.running_background();
        assert_eq!(bg_running.len(), 2);
        assert_eq!(bg_running[0].id, "t2");
        assert_eq!(bg_running[1].id, "t4");
    }

    #[test]
    fn task_status_has_locale_specific_labels() {
        assert_eq!(TaskStatus::Running.label_for_locale(Locale::En), "running");
        assert_eq!(TaskStatus::Running.label_for_locale(Locale::Zh), "运行中");
        assert_eq!(TaskStatus::Running.as_str(), "running");
    }

    #[test]
    fn task_panel_localizes_chrome_and_preserves_task_data() {
        let mut task = TaskDetail::new("task-42", "Deploy release", TaskStatus::Running);
        task.summary = "Deploy https://example.test/release".to_string();
        task.started_at = Some("2026-08-06T12:00:00Z".to_string());
        task.add_log(LogLevel::Info, "Uploading artifact");
        let state = TaskListState::new(vec![task]).unwrap();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let english = renderer.render(&state.render_for_locale(Locale::En));
        assert!(english.contains("Tasks"));
        assert!(english.contains("[All]"));
        assert!(english.contains("task-42"));
        assert!(english.contains("Deploy release"));
        assert!(english.contains("[running]"));

        let chinese = renderer.render(&state.render_for_locale(Locale::Zh));
        assert!(chinese.contains("任务"));
        assert!(chinese.contains("[全部]"));
        assert!(chinese.contains("task-42"));
        assert!(chinese.contains("Deploy release"));
        assert!(chinese.contains("[运行中]"));
    }

    #[test]
    fn task_detail_localizes_labels_and_preserves_dynamic_values() {
        let mut task = TaskDetail::new("task-42", "Deploy release", TaskStatus::Failed);
        task.started_at = Some("2026-08-06T12:00:00Z".to_string());
        task.finished_at = Some("2026-08-06T12:01:00Z".to_string());
        task.summary = "Deploy https://example.test/release".to_string();
        task.output = Some("release output".to_string());
        task.error = Some("deployment failed".to_string());
        task.add_log(LogLevel::Error, "Upload failed");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 30).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let english = renderer.render(&task.render_detail_for_locale(Locale::En));
        assert!(english.contains("ID:"));
        assert!(english.contains("Started:"));
        assert!(english.contains("Summary"));
        assert!(english.contains("task-42"));
        assert!(english.contains("https://example.test/release"));
        assert!(english.contains("deployment failed"));

        let chinese = renderer.render(&task.render_detail_for_locale(Locale::Zh));
        assert!(chinese.contains("ID："));
        assert!(chinese.contains("开始时间："));
        assert!(chinese.contains("摘要"));
        assert!(chinese.contains("task-42"));
        assert!(chinese.contains("https://example.test/release"));
        assert!(chinese.contains("deployment failed"));
    }

    #[test]
    fn task_panel_localizes_empty_filter_state() {
        let mut state = TaskListState::new(vec![TaskDetail::new(
            "task-42",
            "Deploy release",
            TaskStatus::Done,
        )])
        .unwrap();
        state.set_filter(TaskFilter::Failed);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        assert!(
            renderer
                .render(&state.render_for_locale(Locale::En))
                .contains("No tasks match the filter")
        );
        assert!(
            renderer
                .render(&state.render_for_locale(Locale::Zh))
                .contains("没有符合筛选条件的任务")
        );
    }

    #[test]
    fn task_filter_display_names() {
        assert_eq!(TaskFilter::All.display_name(), "All");
        assert_eq!(TaskFilter::Running.display_name(), "Running");
        assert_eq!(TaskFilter::Background.display_name(), "Background");
        assert_eq!(TaskFilter::Failed.display_name(), "Failed");
    }
}
