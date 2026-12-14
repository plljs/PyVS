//! 光标管理。
//!
//! 对齐 Ink 的光标显示/隐藏/定位功能。

/// 光标状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorState {
    /// 光标 X 位置（列）。
    pub x: usize,
    /// 光标 Y 位置（行）。
    pub y: usize,
    /// 光标是否可见。
    pub visible: bool,
}

impl CursorState {
    /// 创建默认光标状态。
    pub fn new() -> Self {
        Self {
            x: 0,
            y: 0,
            visible: true,
        }
    }

    /// 设置光标位置。
    pub fn set_position(&mut self, x: usize, y: usize) {
        self.x = x;
        self.y = y;
    }

    /// 设置光标可见性。
    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// 生成 ANSI 光标定位序列。
    pub fn to_position_ansi(&self) -> String {
        format!("\x1b[{};{}H", self.y + 1, self.x + 1)
    }

    /// 生成 ANSI 隐藏光标序列。
    pub fn hide_ansi() -> &'static str {
        "\x1b[?25l"
    }

    /// 生成 ANSI 显示光标序列。
    pub fn show_ansi() -> &'static str {
        "\x1b[?25h"
    }

    /// 生成 ANSI 保存光标序列。
    pub fn save_ansi() -> &'static str {
        "\x1b[s"
    }

    /// 生成 ANSI 恢复光标序列。
    pub fn restore_ansi() -> &'static str {
        "\x1b[u"
    }
}

impl Default for CursorState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_position_ansi() {
        let cursor = CursorState {
            x: 5,
            y: 3,
            visible: true,
        };
        assert_eq!(cursor.to_position_ansi(), "\x1b[4;6H");
    }

    #[test]
    fn cursor_hide_show_ansi() {
        assert_eq!(CursorState::hide_ansi(), "\x1b[?25l");
        assert_eq!(CursorState::show_ansi(), "\x1b[?25h");
    }
}
