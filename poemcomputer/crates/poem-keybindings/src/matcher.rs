//! 快捷键匹配器。

use crate::types::{ParsedBinding, ParsedKeystroke};

/// 检查修饰键是否匹配。
///
/// alt 和 meta 在终端中等效，所以 `alt || meta` 任一为 true 即匹配。
fn modifiers_match(
    ink_ctrl: bool,
    ink_shift: bool,
    ink_meta: bool,
    ink_super: bool,
    target: &ParsedKeystroke,
) -> bool {
    if ink_ctrl != target.ctrl {
        return false;
    }
    if ink_shift != target.shift {
        return false;
    }
    let target_needs_meta = target.alt || target.meta;
    if ink_meta != target_needs_meta {
        return false;
    }
    if ink_super != target.super_key {
        return false;
    }
    true
}

/// 检查输入是否匹配目标击键。
///
/// `input` 是字符输入；`ctrl/shift/meta/super` 是修饰键状态；
/// `escape` 标记是否按下了 Escape 键。
pub fn matches_keystroke(
    input: &str,
    ctrl: bool,
    shift: bool,
    meta: bool,
    super_key: bool,
    escape: bool,
    target: &ParsedKeystroke,
) -> bool {
    let key_name = if escape {
        "escape".to_string()
    } else {
        input.to_ascii_lowercase()
    };
    if key_name != target.key {
        return false;
    }
    // Escape 键的特殊处理：忽略 meta 修饰键
    if escape {
        return modifiers_match(ctrl, shift, false, super_key, target);
    }
    modifiers_match(ctrl, shift, meta, super_key, target)
}

/// 检查输入是否匹配绑定的第一个击键。
pub fn matches_binding(
    input: &str,
    ctrl: bool,
    shift: bool,
    meta: bool,
    super_key: bool,
    escape: bool,
    binding: &ParsedBinding,
) -> bool {
    if binding.chord.len() != 1 {
        return false;
    }
    let keystroke = match binding.chord.first() {
        Some(ks) => ks,
        None => return false,
    };
    matches_keystroke(input, ctrl, shift, meta, super_key, escape, keystroke)
}

/// 比较两个击键是否相等（alt/meta 等效）。
pub fn keystrokes_equal(a: &ParsedKeystroke, b: &ParsedKeystroke) -> bool {
    a.key == b.key
        && a.ctrl == b.ctrl
        && a.shift == b.shift
        && (a.alt || a.meta) == (b.alt || b.meta)
        && a.super_key == b.super_key
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_keystroke;

    fn make_binding(key: &str) -> ParsedBinding {
        ParsedBinding {
            chord: vec![parse_keystroke(key)],
            action: Some("test:action".to_string()),
            context: "Global".to_string(),
        }
    }

    #[test]
    fn matches_simple_key() {
        let target = parse_keystroke("k");
        assert!(matches_keystroke(
            "k", false, false, false, false, false, &target
        ));
        assert!(!matches_keystroke(
            "j", false, false, false, false, false, &target
        ));
    }

    #[test]
    fn matches_ctrl_modifier() {
        let target = parse_keystroke("ctrl+k");
        assert!(matches_keystroke(
            "k", true, false, false, false, false, &target
        ));
        assert!(!matches_keystroke(
            "k", false, false, false, false, false, &target
        ));
    }

    #[test]
    fn matches_shift_modifier() {
        let target = parse_keystroke("shift+k");
        assert!(matches_keystroke(
            "k", false, true, false, false, false, &target
        ));
    }

    #[test]
    fn matches_alt_meta_equivalence() {
        let target = parse_keystroke("alt+k");
        // alt 和 meta 等效
        assert!(matches_keystroke(
            "k", false, false, true, false, false, &target
        ));
        let target = parse_keystroke("meta+k");
        assert!(matches_keystroke(
            "k", false, false, true, false, false, &target
        ));
    }

    #[test]
    fn matches_escape_quirk() {
        let target = parse_keystroke("escape");
        // Escape 键忽略 meta 修饰符
        assert!(matches_keystroke(
            "", false, false, true, false, true, &target
        ));
    }

    #[test]
    fn matches_binding_single_keystroke() {
        let binding = make_binding("ctrl+k");
        assert!(matches_binding(
            "k", true, false, false, false, false, &binding
        ));
    }

    #[test]
    fn matches_binding_chord_rejected() {
        let binding = ParsedBinding {
            chord: vec![parse_keystroke("ctrl+k"), parse_keystroke("ctrl+s")],
            action: Some("test:action".to_string()),
            context: "Global".to_string(),
        };
        // Phase 1 only handles single-keystroke bindings
        assert!(!matches_binding(
            "k", true, false, false, false, false, &binding
        ));
    }

    #[test]
    fn keystrokes_equal_alt_meta() {
        let a = parse_keystroke("alt+k");
        let b = parse_keystroke("meta+k");
        assert!(keystrokes_equal(&a, &b));
    }

    #[test]
    fn keystrokes_not_equal_different_key() {
        let a = parse_keystroke("ctrl+k");
        let b = parse_keystroke("ctrl+j");
        assert!(!keystrokes_equal(&a, &b));
    }
}
