// opencode 精确主题色值（dark 模式）
// 来源: opencode-dev/packages/tui/src/theme/assets/opencode.json

use crate::TuiColor;

// === 艉阶（dark 模式）RGB 值 ===
pub const DARK_STEP_1: (u8, u8, u8) = (0x0a, 0x0a, 0x0a); // background
pub const DARK_STEP_2: (u8, u8, u8) = (0x14, 0x14, 0x14); // backgroundPanel
pub const DARK_STEP_3: (u8, u8, u8) = (0x1e, 0x1e, 0x1e); // backgroundElement
pub const DARK_STEP_7: (u8, u8, u8) = (0x48, 0x48, 0x48); // border
pub const DARK_STEP_8: (u8, u8, u8) = (0x60, 0x60, 0x60); // borderActive
pub const DARK_STEP_9: (u8, u8, u8) = (0xfa, 0xb2, 0x83); // primary
pub const DARK_STEP_11: (u8, u8, u8) = (0x80, 0x80, 0x80); // textMuted
pub const DARK_STEP_12: (u8, u8, u8) = (0xee, 0xee, 0xee); // text

// === 语义色 RGB ===
pub const PRIMARY: (u8, u8, u8) = (0xfa, 0xb2, 0x83); // 暖橙
pub const SECONDARY: (u8, u8, u8) = (0x5c, 0x9c, 0xf5); // 蓝
pub const ACCENT: (u8, u8, u8) = (0x9d, 0x7c, 0xd8); // 紫
pub const ERROR: (u8, u8, u8) = (0xe0, 0x6c, 0x75); // 红
pub const WARNING: (u8, u8, u8) = (0xf5, 0xa7, 0x42); // 橙
pub const SUCCESS: (u8, u8, u8) = (0x7f, 0xd8, 0x8f); // 绿
pub const INFO: (u8, u8, u8) = (0x56, 0xb6, 0xc2); // 青

// === 工具图标（精确匹配 opencode）===
pub const ICON_SHELL: &str = "$";
pub const ICON_READ: &str = "→";
pub const ICON_WRITE: &str = "←";
pub const ICON_GLOB: &str = "✱";
pub const ICON_GREP: &str = "✱";
pub const ICON_WEBFETCH: &str = "%";
pub const ICON_WEBSEARCH: &str = "◈";
pub const ICON_TASK: &str = "✓";
pub const ICON_GENERIC: &str = "⚙";

// === 状态图标 ===
pub const ICON_DONE: &str = "✓";
pub const ICON_ERROR: &str = "✗";
pub const ICON_PENDING: &str = "│";
pub const ICON_PERMISSION: &str = "△";
pub const ICON_LSP: &str = "•";
pub const ICON_MCP: &str = "⊙";

// === Spinner 帧（精确）===
pub const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

// === 边框字符 ===
pub const BORDER_LEFT: &str = "┃"; // U+2503
pub const BORDER_BOTTOM_LEFT: &str = "╹"; // U+2579
pub const BORDER_SHADOW: &str = "▀"; // U+2580

/// 获取语义色的 TuiColor
pub fn primary() -> TuiColor {
    TuiColor::Rgb(PRIMARY.0, PRIMARY.1, PRIMARY.2)
}
pub fn secondary() -> TuiColor {
    TuiColor::Rgb(SECONDARY.0, SECONDARY.1, SECONDARY.2)
}
pub fn accent() -> TuiColor {
    TuiColor::Rgb(ACCENT.0, ACCENT.1, ACCENT.2)
}
pub fn error() -> TuiColor {
    TuiColor::Rgb(ERROR.0, ERROR.1, ERROR.2)
}
pub fn warning() -> TuiColor {
    TuiColor::Rgb(WARNING.0, WARNING.1, WARNING.2)
}
pub fn success() -> TuiColor {
    TuiColor::Rgb(SUCCESS.0, SUCCESS.1, SUCCESS.2)
}
pub fn info() -> TuiColor {
    TuiColor::Rgb(INFO.0, INFO.1, INFO.2)
}
pub fn text() -> TuiColor {
    TuiColor::Rgb(DARK_STEP_12.0, DARK_STEP_12.1, DARK_STEP_12.2)
}
pub fn text_muted() -> TuiColor {
    TuiColor::Rgb(DARK_STEP_11.0, DARK_STEP_11.1, DARK_STEP_11.2)
}
pub fn background() -> TuiColor {
    TuiColor::Rgb(DARK_STEP_1.0, DARK_STEP_1.1, DARK_STEP_1.2)
}
pub fn background_panel() -> TuiColor {
    TuiColor::Rgb(DARK_STEP_2.0, DARK_STEP_2.1, DARK_STEP_2.2)
}
pub fn background_element() -> TuiColor {
    TuiColor::Rgb(DARK_STEP_3.0, DARK_STEP_3.1, DARK_STEP_3.2)
}

pub fn background_menu() -> TuiColor {
    background_element()
}

pub fn border() -> TuiColor {
    TuiColor::Rgb(DARK_STEP_7.0, DARK_STEP_7.1, DARK_STEP_7.2)
}
