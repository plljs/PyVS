//! 快捷键类型定义。

use std::collections::BTreeMap;

/// 解析后的击键。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedKeystroke {
    pub key: String,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
    pub super_key: bool,
}

/// 和弦（一个或多个击键序列）。
pub type Chord = Vec<ParsedKeystroke>;

/// 解析后的绑定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedBinding {
    pub chord: Chord,
    pub action: Option<String>,
    pub context: String,
}

/// 快捷键绑定块（来自 JSON 配置）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeybindingBlock {
    pub context: String,
    pub bindings: BTreeMap<String, Option<String>>,
}

/// 解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveResult {
    Match { action: String },
    None,
    Unbound,
}

/// 和弦解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChordResolveResult {
    Match { action: String },
    None,
    Unbound,
    ChordStarted { pending: Chord },
    ChordCancelled,
}

/// 有效的上下文名称。
pub const VALID_CONTEXTS: &[&str] = &[
    "Global",
    "Chat",
    "Autocomplete",
    "Confirmation",
    "Help",
    "Transcript",
    "HistorySearch",
    "Task",
    "ThemePicker",
    "Settings",
    "Tabs",
    "Attachments",
    "Footer",
    "MessageSelector",
    "DiffDialog",
    "ModelPicker",
    "Select",
    "Plugin",
    "Scroll",
    "MessageActions",
];

/// 有效的修饰键。
pub const MODIFIER_KEYS: &[&str] = &[
    "ctrl", "alt", "shift", "meta", "cmd", "super", "opt", "option", "control", "win",
];

/// 特殊键映射。
pub fn normalize_key_name(key: &str) -> String {
    match key {
        "esc" => "escape".to_string(),
        "return" => "enter".to_string(),
        "space" => " ".to_string(),
        "↑" => "up".to_string(),
        "↓" => "down".to_string(),
        "←" => "left".to_string(),
        "→" => "right".to_string(),
        other => other.to_ascii_lowercase(),
    }
}

/// 显示用键名。
pub fn key_to_display_name(key: &str) -> String {
    match key {
        "escape" => "Esc".to_string(),
        " " => "Space".to_string(),
        "tab" => "Tab".to_string(),
        "enter" => "Enter".to_string(),
        "backspace" => "Backspace".to_string(),
        "delete" => "Delete".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        "pageup" => "PageUp".to_string(),
        "pagedown" => "PageDown".to_string(),
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        other => other.to_string(),
    }
}
