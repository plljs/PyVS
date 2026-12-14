//! 动画效果组件。
//!
//! 对齐 TypeScript 的 GlimmerMessage、ShimmerChar、FlashingChar 等动画效果。

use crate::{TextStyle, TuiColor, UiNode};

/// 微光（Glimmer）效果状态。
///
/// 文本逐字显示微光效果，用于等待响应时的视觉反馈。
#[derive(Debug, Clone, PartialEq)]
pub struct GlimmerState {
    /// 待显示的文本。
    pub text: String,
    /// 当前高亮位置。
    pub position: usize,
    /// 动画速度（每帧移动的字符数）。
    pub speed: usize,
    /// 是否运行中。
    pub running: bool,
    /// 循环次数。
    pub loop_count: usize,
    /// 最大循环次数（0=无限）。
    pub max_loops: usize,
}

/// 微光帧。
const GLIMMER_FRAMES: &[char] = &['░', '▒', '▓', '█', '▓', '▒'];

impl GlimmerState {
    /// 创建。
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            position: 0,
            speed: 1,
            running: true,
            loop_count: 0,
            max_loops: 0,
        }
    }

    /// 推进动画。
    pub fn tick(&mut self) {
        if !self.running {
            return;
        }
        self.position += self.speed;
        if self.position >= self.text.len() {
            self.position = 0;
            self.loop_count += 1;
            if self.max_loops > 0 && self.loop_count >= self.max_loops {
                self.running = false;
            }
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.running && self.max_loops > 0 {
            return UiNode::styled_text(&self.text, TextStyle::default());
        }

        let mut parts = Vec::new();
        for (i, ch) in self.text.chars().enumerate() {
            let dist = if i <= self.position {
                self.position - i
            } else {
                self.text.len() - i + self.position
            };

            let style = if dist < GLIMMER_FRAMES.len() {
                let brightness = 1.0 - (dist as f64 / GLIMMER_FRAMES.len() as f64);
                if brightness > 0.5 {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::dim()
                }
            } else {
                TextStyle::dim()
            };

            parts.push(UiNode::styled_text(ch.to_string(), style));
        }

        UiNode::row(parts)
    }
}

/// 闪烁（Flash）效果状态。
///
/// 文本周期性闪烁，用于提示用户注意。
#[derive(Debug, Clone, PartialEq)]
pub struct FlashingState {
    /// 文本。
    pub text: String,
    /// 是否可见（闪烁状态）。
    pub visible: bool,
    /// 闪烁间隔（帧数）。
    pub interval: usize,
    /// 帧计数器。
    pub frame: usize,
    /// 是否运行中。
    pub running: bool,
    /// 闪烁次数。
    pub flash_count: usize,
    /// 最大闪烁次数。
    pub max_flashes: usize,
}

impl FlashingState {
    /// 创建。
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            visible: true,
            interval: 10,
            frame: 0,
            running: true,
            flash_count: 0,
            max_flashes: 0,
        }
    }

    /// 推进动画。
    pub fn tick(&mut self) {
        if !self.running {
            return;
        }
        self.frame += 1;
        if self.frame >= self.interval {
            self.frame = 0;
            self.visible = !self.visible;
            if self.visible {
                self.flash_count += 1;
                if self.max_flashes > 0 && self.flash_count >= self.max_flashes {
                    self.running = false;
                }
            }
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.visible {
            return UiNode::text(" ".repeat(self.text.len()));
        }
        UiNode::styled_text(&self.text, TextStyle::color(TuiColor::Warning))
    }
}

/// 逐字符动画状态。
///
/// 字符逐个显示，用于打字机效果。
#[derive(Debug, Clone, PartialEq)]
pub struct TypewriterState {
    /// 完整文本。
    pub text: String,
    /// 当前显示位置。
    pub position: usize,
    /// 每帧显示的字符数。
    pub chars_per_frame: usize,
    /// 是否运行中。
    pub running: bool,
    /// 是否完成。
    pub done: bool,
}

impl TypewriterState {
    /// 创建。
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            position: 0,
            chars_per_frame: 1,
            running: true,
            done: false,
        }
    }

    /// 推进动画。
    pub fn tick(&mut self) {
        if !self.running || self.done {
            return;
        }
        self.position = (self.position + self.chars_per_frame).min(self.text.len());
        if self.position >= self.text.len() {
            self.done = true;
            self.running = false;
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let visible: String = self.text.chars().take(self.position).collect();
        if self.done {
            UiNode::text(visible)
        } else {
            UiNode::row(vec![
                UiNode::text(visible),
                UiNode::styled_text("▌", TextStyle::color(TuiColor::Suggestion)),
            ])
        }
    }
}

/// 脉冲（Pulse）效果状态。
///
/// 文本亮度周期性变化，用于活跃状态指示。
#[derive(Debug, Clone, PartialEq)]
pub struct PulseState {
    /// 文本。
    pub text: String,
    /// 当前亮度（0.0-1.0）。
    pub brightness: f64,
    /// 亮度变化方向。
    pub direction: f64,
    /// 变化速度。
    pub speed: f64,
    /// 是否运行中。
    pub running: bool,
}

impl PulseState {
    /// 创建。
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            brightness: 0.0,
            direction: 0.1,
            speed: 0.05,
            running: true,
        }
    }

    /// 推进动画。
    pub fn tick(&mut self) {
        if !self.running {
            return;
        }
        self.brightness += self.direction * self.speed;
        if self.brightness >= 1.0 {
            self.brightness = 1.0;
            self.direction = -1.0;
        } else if self.brightness <= 0.0 {
            self.brightness = 0.0;
            self.direction = 1.0;
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let style = if self.brightness > 0.5 {
            TextStyle::color(TuiColor::Suggestion)
        } else {
            TextStyle::dim()
        };
        UiNode::styled_text(&self.text, style)
    }
}

/// 进度条动画状态。
///
/// 显示进度条动画，用于不确定进度的操作。
#[derive(Debug, Clone, PartialEq)]
pub struct ProgressBarAnimationState {
    /// 进度条宽度。
    pub width: usize,
    /// 当前位置。
    pub position: usize,
    /// 移动方向。
    pub direction: i32,
    /// 是否运行中。
    pub running: bool,
    /// 进度条字符。
    pub fill_char: char,
    /// 背景字符。
    pub empty_char: char,
}

impl ProgressBarAnimationState {
    /// 创建。
    pub fn new(width: usize) -> Self {
        Self {
            width,
            position: 0,
            direction: 1,
            running: true,
            fill_char: '█',
            empty_char: '░',
        }
    }

    /// 推进动画。
    pub fn tick(&mut self) {
        if !self.running {
            return;
        }
        self.position = (self.position as i32 + self.direction) as usize;
        if self.position >= self.width {
            self.position = self.width;
            self.direction = -1;
        } else if self.position == 0 {
            self.direction = 1;
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let bar_width = 20;
        let pos = (self.position * bar_width) / self.width.max(1);
        let mut bar = String::new();
        for i in 0..bar_width {
            if i >= pos && i < pos + 3 {
                bar.push(self.fill_char);
            } else {
                bar.push(self.empty_char);
            }
        }
        UiNode::styled_text(format!("[{bar}]"), TextStyle::color(TuiColor::Suggestion))
    }
}

/// 等待点动画（三个点依次亮起）。
#[derive(Debug, Clone, PartialEq)]
pub struct WaitingDotsState {
    /// 点的数量。
    pub dots: usize,
    /// 当前高亮位置。
    pub position: usize,
    /// 是否运行中。
    pub running: bool,
}

impl WaitingDotsState {
    /// 创建。
    pub fn new(dots: usize) -> Self {
        Self {
            dots,
            position: 0,
            running: true,
        }
    }

    /// 推进动画。
    pub fn tick(&mut self) {
        if !self.running {
            return;
        }
        self.position = (self.position + 1) % (self.dots + 1);
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let mut parts = Vec::new();
        for i in 0..self.dots {
            let style = if i < self.position {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::dim()
            };
            parts.push(UiNode::styled_text("●", style));
        }
        UiNode::row(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glimmer_state() {
        let mut state = GlimmerState::new("Hello");
        state.tick();
        assert!(state.position > 0);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(20, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(!output.is_empty());
    }

    #[test]
    fn flashing_state() {
        let mut state = FlashingState::new("Warning!");
        state.interval = 2;
        state.tick();
        state.tick();
        state.tick();
        // 应切换可见性
        let renderer = crate::Renderer::new(
            crate::Viewport::new(20, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(!output.is_empty());
    }

    #[test]
    fn typewriter_state() {
        let mut state = TypewriterState::new("Hello World");
        for _ in 0..5 {
            state.tick();
        }
        assert_eq!(state.position, 5);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(20, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Hello"));
    }

    #[test]
    fn pulse_state() {
        let mut state = PulseState::new("●");
        state.tick();
        assert!(state.brightness > 0.0);
    }

    #[test]
    fn progress_bar_animation() {
        let mut state = ProgressBarAnimationState::new(20);
        for _ in 0..5 {
            state.tick();
        }
        assert!(state.position > 0);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(30, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("["));
    }

    #[test]
    fn waiting_dots() {
        let mut state = WaitingDotsState::new(3);
        state.tick();
        assert_eq!(state.position, 1);
        state.tick();
        assert_eq!(state.position, 2);
        state.tick();
        assert_eq!(state.position, 3);
        state.tick();
        assert_eq!(state.position, 0);
    }
}
