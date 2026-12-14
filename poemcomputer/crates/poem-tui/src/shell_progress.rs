//! Shell 进度和详情组件。
//!
//! 提供 Shell 命令进度显示、详情视图和时间显示。

use crate::{TextStyle, TuiColor, UiNode};

/// Shell 进度状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ShellProgressState {
    /// 当前命令。
    pub command: String,
    /// 是否运行中。
    pub running: bool,
    /// 已运行时间（毫秒）。
    pub elapsed_ms: u64,
    /// 退出码。
    pub exit_code: Option<i32>,
    /// 输出行数。
    pub output_lines: usize,
}

impl ShellProgressState {
    /// 创建。
    pub fn new(command: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            running: true,
            elapsed_ms: 0,
            exit_code: None,
            output_lines: 0,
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

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let status = if self.running {
            UiNode::styled_text("⟳", TextStyle::color(TuiColor::Suggestion))
        } else if self.exit_code == Some(0) {
            UiNode::styled_text("✓", TextStyle::color(TuiColor::Success))
        } else {
            UiNode::styled_text("✗", TextStyle::color(TuiColor::Error))
        };

        let mut parts = vec![
            status,
            UiNode::styled_text(" ", TextStyle::default()),
            UiNode::styled_text(&self.command, TextStyle::default()),
        ];

        if self.running {
            parts.push(UiNode::styled_text(
                format!(" ({})", self.elapsed_display()),
                TextStyle::dim(),
            ));
        } else if let Some(code) = self.exit_code {
            parts.push(UiNode::styled_text(
                poem_i18n::t_with_params("tui.text.8d869246434d", &[("p0", &format!("{code}"))]),
                if code == 0 {
                    TextStyle::dim()
                } else {
                    TextStyle::color(TuiColor::Warning)
                },
            ));
        }

        if self.output_lines > 0 {
            parts.push(UiNode::styled_text(
                format!(" [{} lines]", self.output_lines),
                TextStyle::dim(),
            ));
        }

        UiNode::row(parts)
    }
}

/// Shell 详情状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ShellDetailState {
    /// 命令。
    pub command: String,
    /// 输出内容。
    pub output: String,
    /// 退出码。
    pub exit_code: Option<i32>,
    /// 已运行时间（毫秒）。
    pub elapsed_ms: u64,
    /// 是否打开。
    pub open: bool,
    /// 滚动位置。
    pub scroll: usize,
}

impl ShellDetailState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            command: String::new(),
            output: String::new(),
            exit_code: None,
            elapsed_ms: 0,
            open: false,
            scroll: 0,
        }
    }

    /// 打开。
    pub fn open(&mut self, command: impl Into<String>, output: impl Into<String>) {
        self.command = command.into();
        self.output = output.into();
        self.open = true;
        self.scroll = 0;
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::row(vec![
            UiNode::styled_text("$ ", TextStyle::color(TuiColor::Suggestion)),
            UiNode::styled_text(&self.command, TextStyle::bold()),
        ]));

        if let Some(code) = self.exit_code {
            let style = if code == 0 {
                TextStyle::color(TuiColor::Success)
            } else {
                TextStyle::color(TuiColor::Error)
            };
            rows.push(UiNode::styled_text(format!("Exit: {code}"), style));
        }

        rows.push(UiNode::styled_text(
            format!("Time: {:.1}s", self.elapsed_ms as f64 / 1000.0),
            TextStyle::dim(),
        ));
        rows.push(UiNode::EmptyLine);

        for line in self.output.lines().skip(self.scroll).take(50) {
            rows.push(UiNode::text(line));
        }

        UiNode::column(rows)
    }
}

impl Default for ShellDetailState {
    fn default() -> Self {
        Self::new()
    }
}

/// Shell 时间显示状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ShellTimeState {
    /// 开始时间（毫秒时间戳）。
    pub start_ms: u64,
    /// 是否显示。
    pub visible: bool,
}

impl ShellTimeState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            start_ms: 0,
            visible: false,
        }
    }

    /// 开始计时。
    pub fn start(&mut self, timestamp_ms: u64) {
        self.start_ms = timestamp_ms;
        self.visible = true;
    }

    /// 停止计时。
    pub fn stop(&mut self) {
        self.visible = false;
    }

    /// 获取已运行时间（毫秒）。
    pub fn elapsed(&self, current_ms: u64) -> u64 {
        if self.visible {
            current_ms.saturating_sub(self.start_ms)
        } else {
            0
        }
    }

    /// 渲染。
    pub fn render(&self, current_ms: u64) -> UiNode {
        if !self.visible {
            return UiNode::EmptyLine;
        }

        let elapsed = self.elapsed(current_ms);
        let secs = elapsed / 1000;
        let mins = secs / 60;
        let secs = secs % 60;

        UiNode::styled_text(format!("⏱ {mins:02}:{secs:02}"), TextStyle::dim())
    }
}

impl Default for ShellTimeState {
    fn default() -> Self {
        Self::new()
    }
}

/// Shell 模式进度状态（BashModeProgress）。
#[derive(Debug, Clone, PartialEq)]
pub struct BashModeProgressState {
    /// 命令。
    pub command: String,
    /// 是否运行中。
    pub running: bool,
    /// 动画帧索引。
    pub frame: usize,
    /// 已运行时间（毫秒）。
    pub elapsed_ms: u64,
    /// 输出行数。
    pub output_lines: usize,
}

/// 动画帧。
const BASH_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

impl BashModeProgressState {
    /// 创建。
    pub fn new(command: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            running: true,
            frame: 0,
            elapsed_ms: 0,
            output_lines: 0,
        }
    }

    /// 推进动画帧。
    pub fn tick(&mut self) {
        self.frame = (self.frame + 1) % BASH_FRAMES.len();
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let spinner = if self.running {
            BASH_FRAMES[self.frame]
        } else {
            " "
        };

        let style = if self.running {
            TextStyle::color(TuiColor::Suggestion)
        } else {
            TextStyle::default()
        };

        let mut parts = vec![
            UiNode::styled_text(format!("{spinner} "), style),
            UiNode::styled_text(&self.command, TextStyle::default()),
        ];

        if self.running {
            let secs = self.elapsed_ms / 1000;
            parts.push(UiNode::styled_text(format!(" ({secs}s)"), TextStyle::dim()));
        }

        if self.output_lines > 0 {
            parts.push(UiNode::styled_text(
                format!(" [{} lines]", self.output_lines),
                TextStyle::dim(),
            ));
        }

        UiNode::row(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_progress_running() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ShellProgressState::new("cargo build");
        state.elapsed_ms = 5000;
        state.output_lines = 42;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("cargo build"));
        assert!(output.contains("5s"));
    }

    #[test]
    fn shell_progress_exited() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ShellProgressState::new("ls");
        state.running = false;
        state.exit_code = Some(0);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("exit 0"));
    }

    #[test]
    fn shell_detail() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ShellDetailState::new();
        state.open("echo hello", "hello\n");
        state.exit_code = Some(0);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("echo hello"));
        assert!(output.contains("hello"));
    }

    #[test]
    fn shell_time() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ShellTimeState::new();
        state.start(1000);
        assert_eq!(state.elapsed(6000), 5000);
        state.stop();
        assert_eq!(state.elapsed(6000), 0);
    }

    #[test]
    fn bash_mode_progress() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = BashModeProgressState::new("npm install");
        state.elapsed_ms = 3000;
        state.tick();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("npm install"));
    }
}
