//! 工具加载器组件。
//!
//! 提供工具调用过程中的加载指示。

use crate::{TextStyle, TuiColor, UiNode};

/// 工具加载状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolLoaderState {
    /// 工具名称。
    pub tool_name: String,
    /// 当前状态消息。
    pub status_message: String,
    /// 已用时间（毫秒）。
    pub elapsed_ms: u64,
    /// 是否活跃。
    pub active: bool,
    /// 动画帧索引。
    pub frame: usize,
}

/// 加载动画帧。
const LOADER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

impl ToolLoaderState {
    /// 创建加载器。
    pub fn new(tool_name: impl Into<String>) -> Self {
        Self {
            tool_name: tool_name.into(),
            status_message: "Running...".to_string(),
            elapsed_ms: 0,
            active: true,
            frame: 0,
        }
    }

    /// 更新状态。
    pub fn update(&mut self, message: impl Into<String>, elapsed_ms: u64) {
        self.status_message = message.into();
        self.elapsed_ms = elapsed_ms;
    }

    /// 推进动画帧。
    pub fn tick(&mut self) {
        self.frame = (self.frame + 1) % LOADER_FRAMES.len();
    }

    /// 完成。
    pub fn finish(&mut self) {
        self.active = false;
    }

    /// 格式化时间。
    fn format_elapsed(ms: u64) -> String {
        if ms < 1000 {
            format!("{}ms", ms)
        } else {
            format!("{:.1}s", ms as f64 / 1000.0)
        }
    }

    /// 渲染加载器。
    pub fn render(&self) -> UiNode {
        let spinner = if self.active {
            LOADER_FRAMES[self.frame]
        } else {
            "✓"
        };

        let style = if self.active {
            TextStyle::color(TuiColor::Suggestion)
        } else {
            TextStyle::color(TuiColor::Success)
        };

        UiNode::row(vec![
            UiNode::styled_text(format!("{} ", spinner), style),
            UiNode::styled_text(&self.tool_name, TextStyle::default()),
            UiNode::styled_text(" ", TextStyle::default()),
            UiNode::styled_text(&self.status_message, TextStyle::dim()),
            UiNode::styled_text(
                format!(" ({})", Self::format_elapsed(self.elapsed_ms)),
                TextStyle::dim(),
            ),
        ])
    }
}

/// 工具进度指示器。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolProgressState {
    /// 工具名称。
    pub tool_name: String,
    /// 当前步骤。
    pub current_step: usize,
    /// 总步骤数。
    pub total_steps: usize,
    /// 步骤描述。
    pub step_description: String,
}

impl ToolProgressState {
    /// 创建进度。
    pub fn new(tool_name: impl Into<String>, total_steps: usize) -> Self {
        Self {
            tool_name: tool_name.into(),
            current_step: 0,
            total_steps,
            step_description: String::new(),
        }
    }

    /// 更新步骤。
    pub fn update_step(&mut self, step: usize, description: impl Into<String>) {
        self.current_step = step;
        self.step_description = description.into();
    }

    /// 下一步。
    pub fn next_step(&mut self, description: impl Into<String>) {
        self.current_step += 1;
        self.step_description = description.into();
    }

    /// 是否完成。
    pub fn is_complete(&self) -> bool {
        self.current_step >= self.total_steps
    }

    /// 百分比。
    pub fn percentage(&self) -> f64 {
        if self.total_steps == 0 {
            100.0
        } else {
            (self.current_step as f64 / self.total_steps as f64) * 100.0
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let bar_width = 20;
        let filled = ((self.percentage() / 100.0) * bar_width as f64) as usize;
        let empty = bar_width - filled;
        let bar = format!("{}{}", "█".repeat(filled), "░".repeat(empty));

        UiNode::row(vec![
            UiNode::styled_text(&self.tool_name, TextStyle::default()),
            UiNode::styled_text(" ", TextStyle::default()),
            UiNode::styled_text(bar, TextStyle::color(TuiColor::Suggestion)),
            UiNode::styled_text(
                format!(" {}/{}", self.current_step, self.total_steps),
                TextStyle::dim(),
            ),
            if !self.step_description.is_empty() {
                UiNode::styled_text(format!(" {}", self.step_description), TextStyle::dim())
            } else {
                UiNode::text("")
            },
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_loader_new() {
        let loader = ToolLoaderState::new("read_file");
        assert_eq!(loader.tool_name, "read_file");
        assert!(loader.active);
    }

    #[test]
    fn tool_loader_tick() {
        let mut loader = ToolLoaderState::new("test");
        let frame0 = loader.frame;
        loader.tick();
        assert_ne!(loader.frame, frame0);
    }

    #[test]
    fn tool_loader_finish() {
        let mut loader = ToolLoaderState::new("test");
        loader.finish();
        assert!(!loader.active);
    }

    #[test]
    fn tool_loader_render() {
        let loader = ToolLoaderState::new("grep");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&loader.render());
        assert!(output.contains("grep"));
        assert!(output.contains("Running"));
    }

    #[test]
    fn tool_progress_new() {
        let progress = ToolProgressState::new("compile", 5);
        assert_eq!(progress.total_steps, 5);
        assert_eq!(progress.current_step, 0);
    }

    #[test]
    fn tool_progress_steps() {
        let mut progress = ToolProgressState::new("build", 3);
        progress.next_step("Compiling");
        assert_eq!(progress.current_step, 1);
        progress.next_step("Linking");
        assert_eq!(progress.current_step, 2);
        progress.next_step("Done");
        assert!(progress.is_complete());
    }

    #[test]
    fn tool_progress_render() {
        let mut progress = ToolProgressState::new("test", 4);
        progress.update_step(2, "Processing");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&progress.render());
        assert!(output.contains("test"));
        assert!(output.contains("2/4"));
        assert!(output.contains("Processing"));
    }
}
