//! 工具调用加载动画组件。
//!
//! 对齐 TypeScript 的 ToolUseLoader，显示工具调用进行中的动画。

use crate::{TextStyle, TuiColor, UiNode};

/// 加载帧。
const LOADER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// 工具调用加载状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolUseLoaderState {
    /// 工具名称。
    pub tool_name: String,
    /// 输入摘要。
    pub input_summary: Option<String>,
    /// 当前动画帧。
    pub frame: usize,
    /// 是否运行中。
    pub running: bool,
    /// 已运行时间（毫秒）。
    pub elapsed_ms: u64,
    /// 进度消息。
    pub progress_message: Option<String>,
    /// 子进度（0-100）。
    pub sub_progress: Option<u8>,
}

impl ToolUseLoaderState {
    /// 创建。
    pub fn new(tool_name: impl Into<String>) -> Self {
        Self {
            tool_name: tool_name.into(),
            input_summary: None,
            frame: 0,
            running: true,
            elapsed_ms: 0,
            progress_message: None,
            sub_progress: None,
        }
    }

    /// 推进动画。
    pub fn tick(&mut self) {
        if self.running {
            self.frame = (self.frame + 1) % LOADER_FRAMES.len();
        }
    }

    /// 格式化时间。
    fn elapsed_display(&self) -> String {
        let secs = self.elapsed_ms / 1000;
        if secs < 60 {
            format!("{secs}s")
        } else {
            let mins = secs / 60;
            let secs = secs % 60;
            format!("{mins}m{secs}s")
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let spinner = if self.running {
            LOADER_FRAMES[self.frame]
        } else {
            " "
        };

        let mut parts = vec![
            UiNode::styled_text(
                format!("{spinner} "),
                TextStyle::color(TuiColor::Suggestion),
            ),
            UiNode::styled_text(&self.tool_name, TextStyle::color(TuiColor::Suggestion)),
        ];

        if let Some(ref summary) = self.input_summary {
            parts.push(UiNode::styled_text(
                format!(" ({summary})"),
                TextStyle::dim(),
            ));
        }

        if self.running {
            parts.push(UiNode::styled_text(
                format!(" {}", self.elapsed_display()),
                TextStyle::dim(),
            ));
        }

        let mut rows = vec![UiNode::row(parts)];

        // 进度消息
        if let Some(ref msg) = self.progress_message {
            rows.push(UiNode::styled_text(format!("    {msg}"), TextStyle::dim()));
        }

        // 子进度条
        if let Some(progress) = self.sub_progress {
            let bar_width = 20;
            let filled = (progress as usize * bar_width) / 100;
            let empty = bar_width - filled;
            let bar = format!("[{}{}]", "█".repeat(filled), "░".repeat(empty));
            rows.push(UiNode::styled_text(
                format!("    {bar} {progress}%"),
                TextStyle::color(TuiColor::Suggestion),
            ));
        }

        UiNode::column(rows)
    }
}

/// 工具活动渲染器。
///
/// 渲染工具调用的活动状态，包含加载动画和结果。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolActivityState {
    /// 工具名称。
    pub tool_name: String,
    /// 状态。
    pub status: ToolActivityStatus,
    /// 输入摘要。
    pub input_summary: Option<String>,
    /// 输出摘要。
    pub output_summary: Option<String>,
    /// 耗时（毫秒）。
    pub elapsed_ms: u64,
    /// 是否折叠。
    pub collapsed: bool,
}

/// 工具活动状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolActivityStatus {
    /// 请求中。
    Requested,
    /// 运行中。
    Running,
    /// 完成。
    Completed,
    /// 失败。
    Failed,
    /// 拒绝。
    Rejected,
}

impl ToolActivityStatus {
    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            ToolActivityStatus::Requested => "○",
            ToolActivityStatus::Running => "⟳",
            ToolActivityStatus::Completed => "✓",
            ToolActivityStatus::Failed => "✗",
            ToolActivityStatus::Rejected => "⊘",
        }
    }

    /// 返回颜色。
    pub fn color(self) -> TuiColor {
        match self {
            ToolActivityStatus::Requested => TuiColor::Dim,
            ToolActivityStatus::Running => TuiColor::Suggestion,
            ToolActivityStatus::Completed => TuiColor::Success,
            ToolActivityStatus::Failed => TuiColor::Error,
            ToolActivityStatus::Rejected => TuiColor::Warning,
        }
    }
}

impl ToolActivityState {
    /// 创建。
    pub fn new(tool_name: impl Into<String>, status: ToolActivityStatus) -> Self {
        Self {
            tool_name: tool_name.into(),
            status,
            input_summary: None,
            output_summary: None,
            elapsed_ms: 0,
            collapsed: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let icon = self.status.icon();
        let color = self.status.color();

        let mut parts = vec![
            UiNode::styled_text(format!("{icon} "), TextStyle::color(color)),
            UiNode::styled_text(&self.tool_name, TextStyle::default()),
        ];

        if let Some(ref input) = self.input_summary {
            parts.push(UiNode::styled_text(format!(" ({input})"), TextStyle::dim()));
        }

        if self.elapsed_ms > 0 {
            let secs = self.elapsed_ms as f64 / 1000.0;
            parts.push(UiNode::styled_text(
                format!(" [{secs:.1}s]"),
                TextStyle::dim(),
            ));
        }

        let mut rows = vec![UiNode::row(parts)];

        if !self.collapsed
            && let Some(ref output) = self.output_summary
        {
            let style = if self.status == ToolActivityStatus::Failed {
                TextStyle::color(TuiColor::Error)
            } else {
                TextStyle::dim()
            };
            rows.push(UiNode::styled_text(format!("    {output}"), style));
        }

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_use_loader() {
        let mut state = ToolUseLoaderState::new("read_file");
        state.input_summary = Some("src/main.rs".to_string());
        state.tick();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("read_file"));
        assert!(output.contains("src/main.rs"));
    }

    #[test]
    fn tool_use_loader_with_progress() {
        let mut state = ToolUseLoaderState::new("bash");
        state.sub_progress = Some(42);
        state.progress_message = Some("Downloading...".to_string());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 3).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("42%"));
        assert!(output.contains("Downloading"));
    }

    #[test]
    fn tool_activity() {
        let mut state = ToolActivityState::new("bash", ToolActivityStatus::Running);
        state.input_summary = Some("ls -la".to_string());
        state.elapsed_ms = 1500;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("bash"));
        assert!(output.contains("1.5s"));
    }

    #[test]
    fn tool_activity_status() {
        assert_eq!(ToolActivityStatus::Completed.icon(), "✓");
        assert_eq!(ToolActivityStatus::Failed.color(), TuiColor::Error);
    }
}
