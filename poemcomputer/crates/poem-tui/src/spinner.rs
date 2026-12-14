use crate::{KeyCode, KeyEvent, TextStyle, TuiColor, UiNode};
use std::time::{Duration, Instant};

use poem_i18n::t;

/// 加载动画帧集合。
///
/// 默认使用 Braille 点字符循环。
const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Spinner 动词列表（英文）。
///
/// 与旧版 `SPINNER_VERBS_EN` 对齐，用于加载时随机显示。
const SPINNER_VERBS_EN: &[&str] = &[
    "Accomplishing",
    "Actioning",
    "Actualizing",
    "Architecting",
    "Baking",
    "Beaming",
    "Booping",
    "Bootstrapping",
    "Brewing",
    "Calculating",
    "Cascading",
    "Channeling",
    "Churning",
    "Coalescing",
    "Cogitating",
    "Composing",
    "Computing",
    "Concocting",
    "Considering",
    "Contemplating",
    "Cooking",
    "Crafting",
    "Creating",
    "Crunching",
    "Crystallizing",
    "Cultivating",
    "Deciphering",
    "Deliberating",
    "Determining",
    "Doing",
    "Doodling",
    "Effecting",
    "Elucidating",
    "Embellishing",
    "Envisioning",
    "Fermenting",
    "Flowing",
    "Forging",
    "Forming",
    "Generating",
    "Hashing",
    "Hatching",
    "Ideating",
    "Imagining",
    "Improvising",
    "Incubating",
    "Inferring",
    "Infusing",
    "Manifesting",
    "Marinating",
    "Meandering",
    "Mulling",
    "Musing",
    "Nesting",
    "Noodling",
    "Orchestrating",
    "Percolating",
    "Perusing",
    "Pondering",
    "Processing",
    "Proofing",
    "Propagating",
    "Puzzling",
    "Reticulating",
    "Ruminating",
    "Sautéing",
    "Simmering",
    "Sketching",
    "Spinning",
    "Stewing",
    "Swirling",
    "Synthesizing",
    "Tempering",
    "Thinking",
    "Tinkering",
    "Transmuting",
    "Twisting",
    "Undulating",
    "Unfurling",
    "Vibing",
    "Wandering",
    "Warping",
    "Whisking",
    "Working",
    "Wrangling",
];

/// 返回随机动词。
///
/// `seed` 是用于伪随机选择的种子值（通常使用时间戳或帧索引）。
/// 返回值从英文动词列表中选择。
pub fn random_verb(seed: u64) -> &'static str {
    let index = (seed as usize) % SPINNER_VERBS_EN.len();
    SPINNER_VERBS_EN[index]
}

/// 返回随机中文动词。
///
/// `seed` 是用于伪随机选择的种子值。
pub fn random_verb_zh(seed: u64) -> String {
    let s = t("tui.spinner.verbs");
    let verbs: Vec<&str> = s.split(',').collect();
    let index = (seed as usize) % verbs.len();
    verbs[index].to_string()
}

/// Spinner 动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpinnerAction {
    /// 动画已更新。
    Tick,
    /// 用户请求取消。
    Cancelled,
    /// 按键被忽略。
    Ignored,
}

/// Spinner 状态。
///
/// 状态保存帧索引、速度、显示文本和取消标志。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpinnerState {
    /// 当前帧索引。
    pub frame_index: usize,
    /// 帧切换间隔。
    pub interval: Duration,
    /// 上次帧切换时间。
    pub last_tick: Instant,
    /// 显示文本。
    pub text: String,
    /// 是否已完成。
    pub done: bool,
    /// 是否取消。
    pub cancelled: bool,
    /// 是否使用随机动词。
    pub use_random_verb: bool,
    /// 动词种子（用于伪随机选择）。
    pub verb_seed: u64,
}

impl SpinnerState {
    /// 创建 Spinner 状态。
    ///
    /// `text` 是显示文本；默认 80ms 帧间隔。
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            frame_index: 0,
            interval: Duration::from_millis(80),
            last_tick: Instant::now(),
            text: text.into(),
            done: false,
            cancelled: false,
            use_random_verb: false,
            verb_seed: 0,
        }
    }

    /// 创建使用随机动词的 Spinner 状态。
    ///
    /// `seed` 是动词选择的种子值；默认 80ms 帧间隔。
    pub fn with_random_verb(seed: u64) -> Self {
        Self {
            use_random_verb: true,
            verb_seed: seed,
            ..Self::new(random_verb(seed))
        }
    }

    /// 创建指定间隔的 Spinner 状态。
    pub fn with_interval(text: impl Into<String>, interval: Duration) -> Self {
        Self {
            interval,
            ..Self::new(text)
        }
    }

    /// 返回当前显示文本。
    ///
    /// 如果启用了随机动词，返回动词 + "…"；否则返回静态文本。
    pub fn display_text(&self) -> String {
        if self.use_random_verb {
            format!("{}…", random_verb(self.verb_seed))
        } else {
            format!("{}…", self.text)
        }
    }

    /// 标记完成。
    pub fn finish(&mut self) {
        self.done = true;
    }

    /// 推进动画帧。
    ///
    /// 返回值表示是否切换了帧。
    pub fn tick(&mut self) -> bool {
        if self.done || self.cancelled {
            return false;
        }
        let now = Instant::now();
        if now.duration_since(self.last_tick) >= self.interval {
            self.frame_index = (self.frame_index + 1) % SPINNER_FRAMES.len();
            self.last_tick = now;
            true
        } else {
            false
        }
    }

    /// 应用按键事件。
    pub fn apply_key(&mut self, event: &KeyEvent) -> SpinnerAction {
        if self.done {
            return SpinnerAction::Ignored;
        }
        match event.code {
            KeyCode::Escape => {
                self.cancelled = true;
                SpinnerAction::Cancelled
            }
            KeyCode::Char('c') if event.modifiers.ctrl => {
                self.cancelled = true;
                SpinnerAction::Cancelled
            }
            _ => SpinnerAction::Ignored,
        }
    }

    /// 返回当前帧字符。
    pub fn current_frame(&self) -> &'static str {
        if self.done {
            "✓"
        } else if self.cancelled {
            "✗"
        } else {
            SPINNER_FRAMES[self.frame_index % SPINNER_FRAMES.len()]
        }
    }

    /// 渲染 Spinner。
    ///
    /// 返回值包含帧字符和文本。
    pub fn render(&self) -> UiNode {
        let frame = self.current_frame();
        let style = if self.done {
            TextStyle::color(TuiColor::Success)
        } else if self.cancelled {
            TextStyle::color(TuiColor::Error)
        } else {
            TextStyle::color(TuiColor::Suggestion)
        };
        UiNode::row(vec![
            UiNode::styled_text(format!("{frame} "), style),
            UiNode::text(self.display_text()),
        ])
    }
}

/// 渲染带进度的 Spinner。
///
/// `state` 是 Spinner 状态；`current` 是当前进度；`total` 是总数。
pub fn spinner_with_progress(state: &SpinnerState, current: usize, total: usize) -> UiNode {
    let frame = state.current_frame();
    let pct = if total == 0 {
        0
    } else {
        (current * 100) / total
    };
    let style = if state.done {
        TextStyle::color(TuiColor::Success)
    } else {
        TextStyle::color(TuiColor::Suggestion)
    };
    UiNode::row(vec![
        UiNode::styled_text(format!("{frame} "), style),
        UiNode::text(&state.text),
        UiNode::styled_text(format!(" [{current}/{total} {pct}%]"), TextStyle::dim()),
    ])
}

/// 渲染多行 Spinner 列表。
///
/// `spinners` 是多个 Spinner 状态。
pub fn spinner_list(spinners: &[SpinnerState]) -> UiNode {
    UiNode::column(spinners.iter().map(|s| s.render()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spinner_new_has_zero_frame() {
        let s = SpinnerState::new("loading");
        assert_eq!(s.frame_index, 0);
        assert_eq!(s.text, "loading");
        assert!(!s.done);
        assert!(!s.cancelled);
    }

    #[test]
    fn spinner_current_frame_rotates() {
        let mut s = SpinnerState::new("test");
        assert_eq!(s.current_frame(), "⠋");
        s.frame_index = 3;
        assert_eq!(s.current_frame(), "⠸");
        s.frame_index = 9;
        assert_eq!(s.current_frame(), "⠏");
        // wraps
        s.frame_index = 10;
        assert_eq!(s.current_frame(), "⠋");
    }

    #[test]
    fn spinner_done_shows_checkmark() {
        let mut s = SpinnerState::new("done");
        s.finish();
        assert_eq!(s.current_frame(), "✓");
    }

    #[test]
    fn spinner_cancelled_shows_cross() {
        let mut s = SpinnerState::new("cancel");
        s.cancelled = true;
        assert_eq!(s.current_frame(), "✗");
    }

    #[test]
    fn spinner_render_snapshot() {
        let s = SpinnerState::new("loading data");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&s.render());
        assert!(output.contains("⠋"));
        assert!(output.contains("loading data"));
    }

    #[test]
    fn spinner_progress_snapshot() {
        let s = SpinnerState::new("items");
        let node = spinner_with_progress(&s, 3, 10);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("[3/10 30%]"));
    }

    #[test]
    fn spinner_cancel_on_escape() {
        let mut s = SpinnerState::new("test");
        let action = s.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert_eq!(action, SpinnerAction::Cancelled);
        assert!(s.cancelled);
    }

    #[test]
    fn spinner_cancel_on_ctrl_c() {
        let mut s = SpinnerState::new("test");
        let event = KeyEvent {
            code: KeyCode::Char('c'),
            modifiers: crate::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: "\u{3}".to_string(),
        };
        let action = s.apply_key(&event);
        assert_eq!(action, SpinnerAction::Cancelled);
    }

    #[test]
    fn spinner_done_ignores_keys() {
        let mut s = SpinnerState::new("test");
        s.finish();
        let action = s.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert_eq!(action, SpinnerAction::Ignored);
    }

    #[test]
    fn spinner_list_renders_multiple() {
        let spinners = vec![SpinnerState::new("first"), SpinnerState::new("second")];
        let node = spinner_list(&spinners);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("first"));
        assert!(output.contains("second"));
    }

    #[test]
    fn spinner_with_custom_interval() {
        let s = SpinnerState::with_interval("slow", Duration::from_millis(200));
        assert_eq!(s.interval, Duration::from_millis(200));
    }
}
