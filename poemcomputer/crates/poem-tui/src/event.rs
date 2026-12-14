//! TUI 事件处理模块。
//!
//! 从终端读取 crossterm 事件并转换为应用事件，支持异步通道和 tick 机制。

use std::time::Duration;

use tokio::sync::mpsc;

use crate::terminal::TerminalEvent;

/// 应用事件。
///
/// 统一封装终端事件、tick 和退出信号，供事件循环分发。
#[derive(Debug, Clone)]
pub enum AppEvent {
    /// 终端事件（键盘、鼠标、resize）。
    Terminal(TerminalEvent),
    /// 定时刷新事件。
    Tick,
    /// 退出事件。
    Quit,
}

/// 事件处理配置。
#[derive(Debug, Clone)]
pub struct EventConfig {
    /// tick 间隔。
    pub tick_rate: Duration,
    /// 事件通道容量。
    pub channel_capacity: usize,
}

impl Default for EventConfig {
    fn default() -> Self {
        Self {
            tick_rate: Duration::from_millis(50),
            channel_capacity: 128,
        }
    }
}

/// 事件处理器。
///
/// 在后台线程中轮询 crossterm 事件并通过通道发送给主循环。
pub struct EventHandler {
    /// 事件接收通道。
    rx: mpsc::Receiver<AppEvent>,
    /// 停止信号发送器。
    stop_tx: mpsc::Sender<()>,
}

impl EventHandler {
    /// 创建事件处理器。
    ///
    /// `config` 是事件配置；返回值启动后台线程轮询终端事件。
    pub fn new(config: EventConfig) -> Self {
        let (tx, rx) = mpsc::channel(config.channel_capacity);
        let (stop_tx, mut stop_rx) = mpsc::channel::<()>(1);

        tokio::spawn(async move {
            let tick_rate = config.tick_rate;
            loop {
                // 检查停止信号
                if stop_rx.try_recv().is_ok() {
                    break;
                }

                // 轮询 crossterm 事件
                if crossterm::event::poll(Duration::ZERO).unwrap_or(false)
                    && let Ok(event) = crossterm::event::read()
                {
                    let app_event = match event {
                        crossterm::event::Event::Key(key) => {
                            // Ctrl+C 触发退出
                            if key.code == crossterm::event::KeyCode::Char('c')
                                && key
                                    .modifiers
                                    .contains(crossterm::event::KeyModifiers::CONTROL)
                            {
                                Some(AppEvent::Quit)
                            } else {
                                Some(AppEvent::Terminal(TerminalEvent::Key(
                                    crossterm_key_to_internal(key),
                                )))
                            }
                        }
                        crossterm::event::Event::Mouse(mouse) => Some(AppEvent::Terminal(
                            TerminalEvent::Mouse(crossterm_mouse_to_internal(mouse)),
                        )),
                        crossterm::event::Event::Resize(w, h) => {
                            Some(AppEvent::Terminal(TerminalEvent::Resize(
                                crate::core::Viewport::new(w as usize, h as usize).unwrap_or_else(
                                    |_| crate::core::Viewport::new(80, 24).unwrap(),
                                ),
                            )))
                        }
                        crossterm::event::Event::FocusGained => {
                            Some(AppEvent::Terminal(TerminalEvent::FocusChanged(
                                crate::terminal::TerminalFocusState::Focused,
                            )))
                        }
                        crossterm::event::Event::FocusLost => {
                            Some(AppEvent::Terminal(TerminalEvent::FocusChanged(
                                crate::terminal::TerminalFocusState::Blurred,
                            )))
                        }
                        _ => None,
                    };

                    if let Some(event) = app_event
                        && tx.send(event).await.is_err()
                    {
                        break;
                    }
                }

                // 发送 tick
                if tx.send(AppEvent::Tick).await.is_err() {
                    break;
                }

                tokio::time::sleep(tick_rate).await;
            }
        });

        Self { rx, stop_tx }
    }

    /// 接收下一个事件（异步）。
    ///
    /// 返回值是下一个应用事件；通道关闭时返回 `None`。
    pub async fn next(&mut self) -> Option<AppEvent> {
        self.rx.recv().await
    }

    /// 停止事件处理。
    ///
    /// 发送停止信号给后台线程。
    pub fn stop(&self) {
        let _ = self.stop_tx.try_send(());
    }
}

/// crossterm 键盘事件转内部事件。
fn crossterm_key_to_internal(key: crossterm::event::KeyEvent) -> crate::input::KeyEvent {
    crate::input::crossterm_key_to_key_event(key)
}

/// crossterm 鼠标事件转内部事件。
fn crossterm_mouse_to_internal(mouse: crossterm::event::MouseEvent) -> crate::mouse::MouseEvent {
    use crossterm::event::{MouseButton as CMButton, MouseEventKind as CMKind};

    let kind = match mouse.kind {
        CMKind::Down(btn) => {
            let button = match btn {
                CMButton::Left => crate::mouse::MouseButton::Left,
                CMButton::Right => crate::mouse::MouseButton::Right,
                CMButton::Middle => crate::mouse::MouseButton::Middle,
            };
            crate::mouse::MouseEventKind::Press(button)
        }
        CMKind::Up(btn) => {
            let button = match btn {
                CMButton::Left => crate::mouse::MouseButton::Left,
                CMButton::Right => crate::mouse::MouseButton::Right,
                CMButton::Middle => crate::mouse::MouseButton::Middle,
            };
            crate::mouse::MouseEventKind::Release(button)
        }
        CMKind::Drag(btn) => {
            let button = match btn {
                CMButton::Left => crate::mouse::MouseButton::Left,
                CMButton::Right => crate::mouse::MouseButton::Right,
                CMButton::Middle => crate::mouse::MouseButton::Middle,
            };
            crate::mouse::MouseEventKind::Drag(button)
        }
        CMKind::Moved => crate::mouse::MouseEventKind::Move,
        CMKind::ScrollUp => crate::mouse::MouseEventKind::ScrollUp,
        CMKind::ScrollDown => crate::mouse::MouseEventKind::ScrollDown,
        CMKind::ScrollLeft => crate::mouse::MouseEventKind::ScrollLeft,
        CMKind::ScrollRight => crate::mouse::MouseEventKind::ScrollRight,
    };

    crate::mouse::MouseEvent {
        kind,
        x: mouse.column as usize,
        y: mouse.row as usize,
        modifiers: crate::input::KeyModifiers {
            ctrl: mouse
                .modifiers
                .contains(crossterm::event::KeyModifiers::CONTROL),
            alt: mouse
                .modifiers
                .contains(crossterm::event::KeyModifiers::ALT),
            shift: mouse
                .modifiers
                .contains(crossterm::event::KeyModifiers::SHIFT),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 EventConfig 默认值。
    #[test]
    fn event_config_default() {
        let config = EventConfig::default();
        assert_eq!(config.tick_rate, Duration::from_millis(50));
        assert_eq!(config.channel_capacity, 128);
    }

    /// 校验键盘事件转换。
    #[test]
    fn crossterm_key_conversion() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let key = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
        let internal = crossterm_key_to_internal(key);
        assert_eq!(internal.code, crate::input::KeyCode::Char('a'));
        assert!(!internal.modifiers.ctrl);
        assert_eq!(internal.raw, "a");

        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let internal = crossterm_key_to_internal(ctrl_c);
        assert!(internal.modifiers.ctrl);
        assert_eq!(internal.raw, "\u{3}");
    }

    /// 校验鼠标事件转换。
    #[test]
    fn crossterm_mouse_conversion() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

        let mouse = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 10,
            row: 5,
            modifiers: crossterm::event::KeyModifiers::NONE,
        };
        let internal = crossterm_mouse_to_internal(mouse);
        assert_eq!(internal.x, 10);
        assert_eq!(internal.y, 5);
    }

    #[test]
    fn crossterm_horizontal_wheel_conversion_preserves_noop_kind_like_legacy() {
        use crossterm::event::{MouseEvent, MouseEventKind};

        let left = crossterm_mouse_to_internal(MouseEvent {
            kind: MouseEventKind::ScrollLeft,
            column: 10,
            row: 5,
            modifiers: crossterm::event::KeyModifiers::NONE,
        });
        let right = crossterm_mouse_to_internal(MouseEvent {
            kind: MouseEventKind::ScrollRight,
            column: 11,
            row: 6,
            modifiers: crossterm::event::KeyModifiers::NONE,
        });

        assert_eq!(left.kind, crate::mouse::MouseEventKind::ScrollLeft);
        assert_eq!(right.kind, crate::mouse::MouseEventKind::ScrollRight);
    }

    /// 校验终端焦点事件形状。
    #[test]
    fn terminal_focus_event_shape_matches_legacy_state() {
        assert_eq!(
            TerminalEvent::FocusChanged(crate::terminal::TerminalFocusState::Focused),
            TerminalEvent::FocusChanged(crate::terminal::TerminalFocusState::Focused)
        );
        assert!(crate::terminal::TerminalFocusState::Unknown.is_focused());
        assert!(!crate::terminal::TerminalFocusState::Blurred.is_focused());
    }
}
