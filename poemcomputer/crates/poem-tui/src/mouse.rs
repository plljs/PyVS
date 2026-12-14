//! 鼠标事件支持。
//!
//! 提供鼠标事件类型和命中测试功能。

use crate::input::KeyModifiers;

/// 鼠标按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    /// 左键。
    Left,
    /// 右键。
    Right,
    /// 中键。
    Middle,
}

/// 鼠标事件类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseEventKind {
    /// 按下。
    Press(MouseButton),
    /// 释放。
    Release(MouseButton),
    /// 拖拽。
    Drag(MouseButton),
    /// 移动。
    Move,
    /// 向上滚动。
    ScrollUp,
    /// 向下滚动。
    ScrollDown,
    /// 向左滚动。
    ScrollLeft,
    /// 向右滚动。
    ScrollRight,
}

/// 鼠标事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MouseEvent {
    /// 事件类型。
    pub kind: MouseEventKind,
    /// X 位置（列）。
    pub x: usize,
    /// Y 位置（行）。
    pub y: usize,
    /// 键盘修饰符。
    pub modifiers: KeyModifiers,
}

/// 命中测试结果。
#[derive(Debug, Clone)]
pub struct HitTestResult {
    /// 命中的节点索引路径。
    pub path: Vec<usize>,
    /// 命中的 X 位置。
    pub x: usize,
    /// 命中的 Y 位置。
    pub y: usize,
}

/// 鼠标状态追踪器。
#[derive(Debug)]
pub struct MouseState {
    /// 上次按下的位置。
    pub last_press: Option<(usize, usize)>,
    /// 是否正在拖拽。
    pub dragging: bool,
    /// 拖拽的按钮。
    pub drag_button: Option<MouseButton>,
    /// 拖拽起点。
    pub drag_start: Option<(usize, usize)>,
}

impl MouseState {
    /// 创建鼠标状态。
    pub fn new() -> Self {
        Self {
            last_press: None,
            dragging: false,
            drag_button: None,
            drag_start: None,
        }
    }

    /// 处理鼠标事件。
    pub fn handle_event(&mut self, event: &MouseEvent) -> MouseEventAction {
        match event.kind {
            MouseEventKind::Press(btn) => {
                self.last_press = Some((event.x, event.y));
                self.dragging = false;
                self.drag_button = Some(btn);
                self.drag_start = Some((event.x, event.y));
                MouseEventAction::Click {
                    x: event.x,
                    y: event.y,
                    button: btn,
                }
            }
            MouseEventKind::Release(btn) => {
                if self.dragging {
                    self.dragging = false;
                    self.drag_button = None;
                    self.drag_start = None;
                    MouseEventAction::DragEnd {
                        x: event.x,
                        y: event.y,
                        button: btn,
                    }
                } else {
                    self.drag_button = None;
                    self.drag_start = None;
                    MouseEventAction::Release {
                        x: event.x,
                        y: event.y,
                        button: btn,
                    }
                }
            }
            MouseEventKind::Drag(btn) => {
                self.dragging = true;
                MouseEventAction::Drag {
                    x: event.x,
                    y: event.y,
                    button: btn,
                    start_x: self.drag_start.map(|(x, _)| x).unwrap_or(event.x),
                    start_y: self.drag_start.map(|(_, y)| y).unwrap_or(event.y),
                }
            }
            MouseEventKind::ScrollUp => MouseEventAction::Scroll {
                x: event.x,
                y: event.y,
                delta: -3,
            },
            MouseEventKind::ScrollDown => MouseEventAction::Scroll {
                x: event.x,
                y: event.y,
                delta: 3,
            },
            MouseEventKind::Move => MouseEventAction::Move {
                x: event.x,
                y: event.y,
            },
            _ => MouseEventAction::None,
        }
    }
}

impl Default for MouseState {
    fn default() -> Self {
        Self::new()
    }
}

/// 鼠标事件动作。
#[derive(Debug, Clone, PartialEq)]
pub enum MouseEventAction {
    /// 点击。
    Click {
        x: usize,
        y: usize,
        button: MouseButton,
    },
    /// 释放。
    Release {
        x: usize,
        y: usize,
        button: MouseButton,
    },
    /// 拖拽。
    Drag {
        x: usize,
        y: usize,
        button: MouseButton,
        start_x: usize,
        start_y: usize,
    },
    /// 拖拽结束。
    DragEnd {
        x: usize,
        y: usize,
        button: MouseButton,
    },
    /// 滚动。
    Scroll { x: usize, y: usize, delta: isize },
    /// 移动。
    Move { x: usize, y: usize },
    /// 无操作。
    None,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_state_click() {
        let mut state = MouseState::new();
        let action = state.handle_event(&MouseEvent {
            kind: MouseEventKind::Press(MouseButton::Left),
            x: 10,
            y: 5,
            modifiers: KeyModifiers::default(),
        });
        assert!(matches!(
            action,
            MouseEventAction::Click {
                x: 10,
                y: 5,
                button: MouseButton::Left,
            }
        ));
    }

    #[test]
    fn mouse_state_drag() {
        let mut state = MouseState::new();
        state.handle_event(&MouseEvent {
            kind: MouseEventKind::Press(MouseButton::Left),
            x: 5,
            y: 5,
            modifiers: KeyModifiers::default(),
        });
        let action = state.handle_event(&MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            x: 10,
            y: 8,
            modifiers: KeyModifiers::default(),
        });
        assert!(matches!(
            action,
            MouseEventAction::Drag {
                x: 10,
                y: 8,
                start_x: 5,
                start_y: 5,
                ..
            }
        ));
    }

    #[test]
    fn mouse_state_scroll() {
        let mut state = MouseState::new();
        let action = state.handle_event(&MouseEvent {
            kind: MouseEventKind::ScrollUp,
            x: 10,
            y: 5,
            modifiers: KeyModifiers::default(),
        });
        assert!(matches!(action, MouseEventAction::Scroll { delta: -3, .. }));
    }

    #[test]
    fn mouse_state_horizontal_scroll_is_noop_like_legacy_wheel_parser() {
        let mut state = MouseState::new();
        let left = state.handle_event(&MouseEvent {
            kind: MouseEventKind::ScrollLeft,
            x: 10,
            y: 5,
            modifiers: KeyModifiers::default(),
        });
        let right = state.handle_event(&MouseEvent {
            kind: MouseEventKind::ScrollRight,
            x: 11,
            y: 6,
            modifiers: KeyModifiers::default(),
        });

        assert_eq!(left, MouseEventAction::None);
        assert_eq!(right, MouseEventAction::None);
    }
}
