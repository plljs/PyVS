//! TUI 事件循环。
//!
//! 对齐 Ink 的事件循环，支持真实终端事件和离屏模拟。
//! 真实终端模式使用差异化渲染（diff_each），仅输出变化的单元格。

use crate::core::{TuiError, Viewport};
use crate::mouse::MouseState;
use crate::render_node::RenderableNode;
use crate::renderer::{RenderOptions, Renderer};
use crate::screen::{Screen, StylePool, diff_each};
use crate::scroll::ScrollState;
use crate::terminal::{
    TerminalCommand, TerminalConfig, TerminalEvent, TerminalFocusState, TerminalFrame,
};
use poem_i18n::t;
use std::time::{Duration, Instant};

/// TUI 运行时配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuiRuntimeConfig {
    /// 初始视口。
    pub viewport: Viewport,
    /// 超时时间。
    pub timeout: Duration,
    /// 最大事件数。
    pub max_events: usize,
}

/// TUI 运行时结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuiRuntimeResult {
    /// 终端命令。
    pub commands: Vec<TerminalCommand>,
    /// 最后一帧。
    pub last_frame: Option<TerminalFrame>,
}

/// 事件处理回调类型。
pub type EventHandler = Box<dyn FnMut(&TerminalEvent) -> Option<TerminalEvent>>;

/// TUI 运行时。
///
/// 支持离屏模拟和真实终端事件循环。
#[derive(Debug)]
pub struct TuiRuntime {
    /// 运行配置。
    pub config: TuiRuntimeConfig,
    /// 是否取消。
    pub cancelled: bool,
    /// 鼠标状态。
    pub mouse_state: MouseState,
    /// 滚动状态。
    pub scroll_state: ScrollState,
    /// 终端配置。
    pub terminal_config: TerminalConfig,
    /// 终端焦点状态。
    pub terminal_focus_state: TerminalFocusState,
}

impl TuiRuntime {
    /// 创建 TUI 运行时。
    pub fn new(config: TuiRuntimeConfig) -> Self {
        Self {
            config,
            cancelled: false,
            mouse_state: MouseState::new(),
            scroll_state: ScrollState::new(24.0),
            terminal_config: TerminalConfig::default(),
            terminal_focus_state: TerminalFocusState::Unknown,
        }
    }

    /// 执行离屏事件循环。
    ///
    /// `root` 是初始 UI 节点；`events` 是待处理事件。
    pub fn run(
        &mut self,
        root: &crate::core::UiNode,
        events: &[TerminalEvent],
    ) -> Result<TuiRuntimeResult, TuiError> {
        if self.cancelled {
            return Err(TuiError::InvalidInput {
                reason: t("tui.cancelled"),
            });
        }
        let started_at = Instant::now();
        let mut viewport = self.config.viewport;
        let mut commands = vec![TerminalCommand::Clear];
        let mut last_frame = None;

        for event in events.iter().take(self.config.max_events) {
            if started_at.elapsed() > self.config.timeout {
                return Err(TuiError::InvalidInput {
                    reason: t("tui.timeout"),
                });
            }
            match event {
                TerminalEvent::Resize(next) => viewport = *next,
                TerminalEvent::Quit => {
                    commands.push(TerminalCommand::Exit);
                    break;
                }
                TerminalEvent::Input(text) => {
                    commands.push(TerminalCommand::Draw(format!("input: {text}")));
                }
                TerminalEvent::Key(key) => {
                    commands.push(TerminalCommand::Draw(format!("key: {:?}", key.code)));
                }
                TerminalEvent::Mouse(mouse) => {
                    let action = self.mouse_state.handle_event(mouse);
                    commands.push(TerminalCommand::Draw(format!("mouse: {action:?}")));
                }
                TerminalEvent::ClipboardPaste(text) => {
                    commands.push(TerminalCommand::Draw(format!("paste: {text}")));
                }
                TerminalEvent::FocusChanged(state) => {
                    self.terminal_focus_state = *state;
                    commands.push(TerminalCommand::Draw(format!("focus: {state:?}")));
                }
                TerminalEvent::Tick => {
                    let renderer = Renderer::new(viewport, RenderOptions::snapshot());
                    let content = renderer.render(root);
                    let frame = TerminalFrame::new(viewport, content.clone())?;
                    commands.push(TerminalCommand::Draw(content));
                    last_frame = Some(frame);
                }
            }
        }
        Ok(TuiRuntimeResult {
            commands,
            last_frame,
        })
    }

    /// 使用真实终端后端运行事件循环（闭包模式）。
    ///
    /// `render_fn` 是每帧调用的渲染函数。
    /// 使用差异化渲染：仅输出与上一帧不同的单元格。
    pub fn run_real<F>(&mut self, config: &TerminalConfig, mut render_fn: F) -> Result<(), TuiError>
    where
        F: FnMut(&mut crate::output::Output, &mut StylePool),
    {
        use crate::terminal_backend::{STDIN_RESUME_GAP, TerminalBackend};

        let mut backend = TerminalBackend::new();
        backend.enter_raw_mode()?;

        if config.alt_screen {
            backend.enter_alt_screen()?;
        }
        if config.mouse_enabled {
            backend.enable_mouse()?;
        }
        if config.hide_cursor {
            backend.hide_cursor()?;
        }
        backend.enable_bracketed_paste()?;
        backend.enable_focus_reporting()?;
        if config.extended_keys_enabled {
            backend.enable_extended_keys()?;
        }

        let tick_duration = Duration::from_millis(config.tick_interval_ms);
        let mut last_terminal_event_at = Instant::now();
        let mut prev_screen: Option<Screen> = None;
        let mut needs_full_repaint = true;

        loop {
            // 渲染
            let (width, height) = backend.size()?;
            let mut output = crate::output::Output::new(width as usize, height as usize);
            let mut style_pool = StylePool::new();
            render_fn(&mut output, &mut style_pool);

            // 应用到 Screen
            let mut screen = Screen::new(width as usize, height as usize, style_pool);
            output.apply(&mut screen);

            // 差异化渲染
            if needs_full_repaint {
                // 全量渲染：首帧或 resize 后
                Self::write_full_screen(&mut backend, &mut screen)?;
                needs_full_repaint = false;
            } else if let Some(ref prev) = prev_screen {
                // 差异化渲染：仅输出变化的单元格
                Self::write_diff_screen(&mut backend, prev, &mut screen)?;
            } else {
                // 无 prev_screen，全量渲染
                Self::write_full_screen(&mut backend, &mut screen)?;
            }

            backend.flush()?;
            prev_screen = Some(screen);

            // 等待事件
            match backend.poll_event(tick_duration)? {
                Some(TerminalEvent::Quit) => break,
                Some(TerminalEvent::Resize(_new_viewport)) => {
                    // resize 时清除 prev_screen，强制下一帧全量重绘
                    prev_screen = None;
                    needs_full_repaint = true;
                    let now = Instant::now();
                    if now.duration_since(last_terminal_event_at) > STDIN_RESUME_GAP {
                        backend.reassert_terminal_modes()?;
                    }
                    last_terminal_event_at = now;
                }
                Some(event) => {
                    let now = Instant::now();
                    if now.duration_since(last_terminal_event_at) > STDIN_RESUME_GAP {
                        backend.reassert_terminal_modes()?;
                    }
                    last_terminal_event_at = now;
                    if let TerminalEvent::FocusChanged(state) = event {
                        self.terminal_focus_state = state;
                    }
                }
                None => {
                    // Tick - 继续循环，下一帧会自动渲染
                }
            }
        }

        // 清理
        backend.disable_extended_keys()?;
        backend.disable_mouse()?;
        backend.disable_focus_reporting()?;
        backend.disable_bracketed_paste()?;
        backend.exit_alt_screen()?;
        backend.exit_raw_mode()?;
        backend.show_cursor()?;
        Ok(())
    }

    /// 使用真实终端后端运行事件循环（TuiApp 模式）。
    ///
    /// 对齐 Ink 的 App 组件模式，通过 `TuiApp` trait 处理事件和渲染。
    /// 使用差异化渲染，支持 resize、tick 驱动重渲染和光标定位。
    pub fn run_app<A: TuiApp>(
        &mut self,
        config: &TerminalConfig,
        app: &mut A,
    ) -> Result<(), TuiError> {
        use crate::terminal_backend::{STDIN_RESUME_GAP, TerminalBackend};

        let mut backend = TerminalBackend::new();
        backend.enter_raw_mode()?;

        if config.alt_screen {
            backend.enter_alt_screen()?;
        }
        if config.mouse_enabled {
            backend.enable_mouse()?;
        }
        backend.enable_bracketed_paste()?;
        backend.enable_focus_reporting()?;
        if config.extended_keys_enabled {
            backend.enable_extended_keys()?;
        }
        backend.hide_cursor()?;

        let tick_duration = Duration::from_millis(config.tick_interval_ms);
        let mut last_terminal_event_at = Instant::now();
        let mut prev_screen: Option<Screen> = None;
        let mut needs_full_repaint = true;
        let mut needs_render = true; // 首帧必须渲染

        loop {
            // 检查退出
            if app.should_quit() {
                break;
            }

            // 渲染（仅在需要时）
            if needs_render {
                let (width, height) = backend.size()?;
                let node = app.render();
                let mut output = crate::output::Output::new(width as usize, height as usize);
                let mut style_pool = StylePool::new();
                let render_options = crate::render_node::RenderNodeOptions::default();

                // 将 RenderableNode 渲染到 Output
                let mut render_ctx = crate::render_node::RenderContext {
                    output: &mut output,
                    style_pool: &mut style_pool,
                    options: &render_options,
                };
                node.render(&mut render_ctx, 0, 0);

                // 应用到 Screen
                let mut screen = Screen::new(width as usize, height as usize, style_pool);
                output.apply(&mut screen);

                // 差异化渲染
                if needs_full_repaint {
                    Self::write_full_screen(&mut backend, &mut screen)?;
                    needs_full_repaint = false;
                } else if let Some(ref prev) = prev_screen {
                    Self::write_diff_screen(&mut backend, prev, &mut screen)?;
                } else {
                    Self::write_full_screen(&mut backend, &mut screen)?;
                }

                // 光标定位：如果 app 提供了光标位置，显示光标
                if let Some((cx, cy)) = app.cursor_position() {
                    backend.show_cursor()?;
                    backend.move_cursor_to(cx as u16, cy as u16)?;
                } else {
                    backend.hide_cursor()?;
                }

                backend.flush()?;
                prev_screen = Some(screen);
                needs_render = false;
            }

            // 等待事件
            match backend.poll_event(tick_duration)? {
                Some(TerminalEvent::Quit) => break,
                Some(TerminalEvent::Resize(_new_viewport)) => {
                    prev_screen = None;
                    needs_full_repaint = true;
                    needs_render = true;
                    let now = Instant::now();
                    if now.duration_since(last_terminal_event_at) > STDIN_RESUME_GAP {
                        backend.reassert_terminal_modes()?;
                    }
                    last_terminal_event_at = now;
                }
                Some(event) => {
                    let now = Instant::now();
                    if now.duration_since(last_terminal_event_at) > STDIN_RESUME_GAP {
                        backend.reassert_terminal_modes()?;
                    }
                    last_terminal_event_at = now;
                    if let TerminalEvent::FocusChanged(state) = event {
                        self.terminal_focus_state = state;
                    }
                    // 事件处理：如果返回 true，需要重新渲染
                    if app.handle_event(&event) {
                        needs_render = true;
                    }
                }
                None => {
                    // Tick - 通知 app，如果需要重渲染则标记
                    if app.handle_event(&TerminalEvent::Tick) {
                        needs_render = true;
                    }
                }
            }
        }

        // 清理
        backend.disable_extended_keys()?;
        backend.disable_mouse()?;
        backend.disable_focus_reporting()?;
        backend.disable_bracketed_paste()?;
        backend.exit_alt_screen()?;
        backend.exit_raw_mode()?;
        backend.show_cursor()?;
        Ok(())
    }

    /// 全量渲染：将整个 Screen 写入终端。
    fn write_full_screen(
        backend: &mut crate::terminal_backend::TerminalBackend,
        screen: &mut Screen,
    ) -> Result<(), TuiError> {
        // 先擦除终端中的旧内容。调整大小或新帧短于旧帧后都必须这样做；
        // 只写入当前单元格会在终端留下过期的行和数字。
        backend.write_str("\x1b[2J\x1b[H\x1b[0m")?;
        let mut current_style_id: u32 = 0;
        for y in 0..screen.height {
            for x in 0..screen.width {
                if let Some(cell) = screen.cell_at(x, y) {
                    if cell.style_id != current_style_id {
                        let transition = screen
                            .style_pool
                            .transition(current_style_id, cell.style_id);
                        if !transition.is_empty() {
                            backend.write_str(&transition)?;
                        }
                        current_style_id = cell.style_id;
                    }
                    backend.write_str(&cell.char)?;
                }
            }
            if y < screen.height - 1 {
                if current_style_id != 0 {
                    backend.write_str("\x1b[0m")?;
                    current_style_id = 0;
                }
                backend.write_str("\r\n")?;
            }
        }
        if current_style_id != 0 {
            backend.write_str("\x1b[0m")?;
        }
        Ok(())
    }

    /// 差异化渲染：仅输出与上一帧不同的单元格。
    fn write_diff_screen(
        backend: &mut crate::terminal_backend::TerminalBackend,
        prev: &Screen,
        next: &mut Screen,
    ) -> Result<(), TuiError> {
        let mut current_style_id: u32 = 0;
        let mut current_x: usize = 0;
        let mut current_y: usize = 0;

        // 收集所有差异到 Vec，避免在闭包中可变借用 next
        let mut diffs: Vec<(
            usize,
            usize,
            Option<crate::screen::Cell>,
            Option<crate::screen::Cell>,
        )> = Vec::new();
        {
            let mut collect_callback =
                |x: usize,
                 y: usize,
                 prev_cell: Option<&crate::screen::Cell>,
                 next_cell: Option<&crate::screen::Cell>| {
                    diffs.push((x, y, prev_cell.cloned(), next_cell.cloned()));
                };
            diff_each(prev, next, &mut collect_callback);
        }

        // 应用差异
        for (x, y, _prev_cell, next_cell) in diffs {
            // 移动光标到变化位置
            if x != current_x || y != current_y {
                let move_seq = format!("\x1b[{};{}H", y + 1, x + 1);
                backend.write_str(&move_seq)?;
                current_x = x;
                current_y = y;
            }

            if let Some(cell) = next_cell {
                // 样式转换
                if cell.style_id != current_style_id {
                    let transition = next.style_pool.transition(current_style_id, cell.style_id);
                    if !transition.is_empty() {
                        backend.write_str(&transition)?;
                    }
                    current_style_id = cell.style_id;
                }
                backend.write_str(&cell.char)?;
                // 更新当前光标位置（考虑宽字符）
                current_x += match cell.width {
                    crate::screen::CellWidth::Wide => 2,
                    crate::screen::CellWidth::SpacerHead | crate::screen::CellWidth::SpacerTail => {
                        0
                    }
                    _ => 1,
                };
            } else {
                // 清除该位置
                if current_style_id != 0 {
                    backend.write_str("\x1b[0m")?;
                    current_style_id = 0;
                }
                backend.write_str(" ")?;
                current_x += 1;
            }
        }

        // 重置样式
        if current_style_id != 0 {
            backend.write_str("\x1b[0m")?;
        }
        Ok(())
    }
}

/// 实时 TUI 应用 trait。
///
/// 对齐 Ink 的 App 组件，提供事件处理和渲染接口。
pub trait TuiApp {
    /// 处理事件。
    ///
    /// 返回 `true` 表示需要重新渲染，`false` 表示无需更新。
    fn handle_event(&mut self, event: &TerminalEvent) -> bool;

    /// 渲染当前帧。
    fn render(&self) -> RenderableNode;

    /// 是否应该退出。
    fn should_quit(&self) -> bool;

    /// 获取光标位置。
    ///
    /// 返回 `Some((x, y))` 表示在指定位置显示光标（用于文本输入），
    /// 返回 `None` 表示隐藏光标。
    fn cursor_position(&self) -> Option<(usize, usize)> {
        None
    }
}

/// 焦点管理器。
///
/// 追踪当前焦点组件，支持 Tab/Shift-Tab 焦点循环。
#[derive(Debug, Clone)]
pub struct FocusManager {
    /// 已注册的焦点组件 ID 列表。
    focusable_ids: Vec<String>,
    /// 当前焦点组件索引。
    current_index: Option<usize>,
}

impl FocusManager {
    /// 创建空的焦点管理器。
    pub fn new() -> Self {
        Self {
            focusable_ids: Vec::new(),
            current_index: None,
        }
    }

    /// 注册一个可聚焦组件。
    pub fn register(&mut self, id: impl Into<String>) {
        let id = id.into();
        if !self.focusable_ids.contains(&id) {
            self.focusable_ids.push(id);
            // 如果是第一个组件，自动获得焦点
            if self.focusable_ids.len() == 1 {
                self.current_index = Some(0);
            }
        }
    }

    /// 注销一个可聚焦组件。
    pub fn unregister(&mut self, id: &str) {
        if let Some(pos) = self.focusable_ids.iter().position(|i| i == id) {
            self.focusable_ids.remove(pos);
            // 调整当前索引
            if let Some(ref mut idx) = self.current_index {
                if self.focusable_ids.is_empty() {
                    self.current_index = None;
                } else if *idx >= self.focusable_ids.len() {
                    *idx = 0;
                } else if pos < *idx {
                    *idx = idx.saturating_sub(1);
                }
            }
        }
    }

    /// 获取当前焦点组件 ID。
    pub fn current(&self) -> Option<&str> {
        self.current_index
            .and_then(|idx| self.focusable_ids.get(idx))
            .map(|s| s.as_str())
    }

    /// 焦点前进到下一个组件（Tab）。
    pub fn focus_next(&mut self) -> Option<&str> {
        if self.focusable_ids.is_empty() {
            return None;
        }
        self.current_index = Some(match self.current_index {
            Some(idx) => (idx + 1) % self.focusable_ids.len(),
            None => 0,
        });
        self.current()
    }

    /// 焦点后退到上一个组件（Shift-Tab）。
    pub fn focus_prev(&mut self) -> Option<&str> {
        if self.focusable_ids.is_empty() {
            return None;
        }
        self.current_index = Some(match self.current_index {
            Some(idx) => {
                if idx == 0 {
                    self.focusable_ids.len() - 1
                } else {
                    idx - 1
                }
            }
            None => 0,
        });
        self.current()
    }

    /// 设置焦点到指定组件。
    pub fn set_focus(&mut self, id: &str) -> bool {
        if let Some(idx) = self.focusable_ids.iter().position(|i| i == id) {
            self.current_index = Some(idx);
            true
        } else {
            false
        }
    }

    /// 判断指定组件是否拥有焦点。
    pub fn has_focus(&self, id: &str) -> bool {
        self.current() == Some(id)
    }

    /// 返回已注册的焦点组件数量。
    pub fn len(&self) -> usize {
        self.focusable_ids.len()
    }

    /// 判断是否为空。
    pub fn is_empty(&self) -> bool {
        self.focusable_ids.is_empty()
    }
}

impl Default for FocusManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mouse::MouseEvent;

    #[test]
    fn runtime_draws_and_exits() {
        let mut runtime = TuiRuntime::new(TuiRuntimeConfig {
            viewport: Viewport::new(40, 5).unwrap(),
            timeout: Duration::from_secs(1),
            max_events: 8,
        });
        let result = runtime
            .run(
                &crate::core::UiNode::text("PoemAI runtime"),
                &[TerminalEvent::Tick, TerminalEvent::Quit],
            )
            .unwrap();
        assert!(matches!(
            result.commands.last(),
            Some(TerminalCommand::Exit)
        ));
        assert_eq!(result.last_frame.unwrap().content, "PoemAI runtime");
    }

    #[test]
    fn runtime_cancel_fails() {
        let mut runtime = TuiRuntime::new(TuiRuntimeConfig {
            viewport: Viewport::new(20, 3).unwrap(),
            timeout: Duration::from_secs(1),
            max_events: 1,
        });
        runtime.cancelled = true;
        assert!(
            runtime
                .run(&crate::core::UiNode::text("x"), &[TerminalEvent::Tick])
                .is_err()
        );
    }

    #[test]
    fn runtime_handles_mouse_events() {
        let mut runtime = TuiRuntime::new(TuiRuntimeConfig {
            viewport: Viewport::new(40, 5).unwrap(),
            timeout: Duration::from_secs(1),
            max_events: 8,
        });
        let mouse_event = MouseEvent {
            kind: crate::mouse::MouseEventKind::Press(crate::mouse::MouseButton::Left),
            x: 10,
            y: 5,
            modifiers: crate::input::KeyModifiers::default(),
        };
        let result = runtime
            .run(
                &crate::core::UiNode::text("test"),
                &[TerminalEvent::Mouse(mouse_event), TerminalEvent::Quit],
            )
            .unwrap();
        assert!(
            result
                .commands
                .iter()
                .any(|c| matches!(c, TerminalCommand::Draw(s) if s.contains("mouse")))
        );
    }

    #[test]
    fn runtime_tracks_terminal_focus_events_like_legacy_focus_state() {
        let mut runtime = TuiRuntime::new(TuiRuntimeConfig {
            viewport: Viewport::new(40, 5).unwrap(),
            timeout: Duration::from_secs(1),
            max_events: 8,
        });

        assert_eq!(runtime.terminal_focus_state, TerminalFocusState::Unknown);
        assert!(runtime.terminal_focus_state.is_focused());

        let result = runtime
            .run(
                &crate::core::UiNode::text("test"),
                &[
                    TerminalEvent::FocusChanged(TerminalFocusState::Blurred),
                    TerminalEvent::FocusChanged(TerminalFocusState::Focused),
                    TerminalEvent::Quit,
                ],
            )
            .unwrap();

        assert_eq!(runtime.terminal_focus_state, TerminalFocusState::Focused);
        assert!(
            result
                .commands
                .iter()
                .any(|c| matches!(c, TerminalCommand::Draw(s) if s.contains("focus: Blurred")))
        );
        assert!(
            result
                .commands
                .iter()
                .any(|c| matches!(c, TerminalCommand::Draw(s) if s.contains("focus: Focused")))
        );
    }

    #[test]
    fn focus_manager_cycle() {
        let mut fm = FocusManager::new();
        fm.register("input");
        fm.register("conversation");
        fm.register("sidebar");

        // 首个组件自动获得焦点
        assert_eq!(fm.current(), Some("input"));

        // Tab 前进
        assert_eq!(fm.focus_next(), Some("conversation"));
        assert_eq!(fm.focus_next(), Some("sidebar"));
        // 循环
        assert_eq!(fm.focus_next(), Some("input"));

        // Shift-Tab 后退
        assert_eq!(fm.focus_prev(), Some("sidebar"));
        assert_eq!(fm.focus_prev(), Some("conversation"));

        // 直接设置焦点
        assert!(fm.set_focus("sidebar"));
        assert_eq!(fm.current(), Some("sidebar"));
        assert!(fm.has_focus("sidebar"));
        assert!(!fm.has_focus("input"));

        // 注销当前焦点组件
        fm.unregister("sidebar");
        assert_eq!(fm.current(), Some("input")); // 回退到第一个
    }

    #[test]
    fn focus_manager_empty() {
        let mut fm = FocusManager::new();
        assert!(fm.is_empty());
        assert_eq!(fm.current(), None);
        assert_eq!(fm.focus_next(), None);
        assert_eq!(fm.focus_prev(), None);
    }
}
