//! PoemAI 快捷键绑定系统。
//!
//! 本 crate 重建快捷键解析、匹配、解析器、验证和默认绑定。

pub mod defaults;
pub mod matcher;
pub mod parser;
pub mod reserved;
pub mod resolver;
pub mod schema;
pub mod types;
pub mod validate;

pub use parser::{chord_to_string, parse_chord, parse_keystroke};
pub use reserved::{ReservedShortcut, normalize_key_for_comparison, reserved_shortcuts};
pub use resolver::{resolve_key, resolve_key_with_chord_state};
pub use schema::{generate_keybindings_template, is_valid_action};
pub use types::{
    ChordResolveResult, KeybindingBlock, ParsedBinding, ParsedKeystroke, ResolveResult,
};
pub use validate::{KeybindingWarning, validate_default_config, validate_user_config};
