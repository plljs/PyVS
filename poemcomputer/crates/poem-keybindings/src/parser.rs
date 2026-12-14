//! 快捷键解析器。

use crate::types::{
    Chord, KeybindingBlock, ParsedBinding, ParsedKeystroke, key_to_display_name, normalize_key_name,
};

/// 解析单个击键字符串，如 "ctrl+shift+k"。
pub fn parse_keystroke(input: &str) -> ParsedKeystroke {
    let parts: Vec<&str> = input.split('+').collect();
    let mut keystroke = ParsedKeystroke {
        key: String::new(),
        ctrl: false,
        alt: false,
        shift: false,
        meta: false,
        super_key: false,
    };
    for part in &parts {
        let lower = part.trim().to_ascii_lowercase();
        match lower.as_str() {
            "ctrl" | "control" => keystroke.ctrl = true,
            "alt" | "opt" | "option" => keystroke.alt = true,
            "shift" => keystroke.shift = true,
            "meta" => keystroke.meta = true,
            "cmd" | "command" | "super" | "win" => keystroke.super_key = true,
            _ => keystroke.key = normalize_key_name(&lower),
        }
    }
    keystroke
}

/// 解析和弦字符串，如 "ctrl+k ctrl+s"。
pub fn parse_chord(input: &str) -> Chord {
    if input == " " {
        return vec![parse_keystroke("space")];
    }
    input.split_whitespace().map(parse_keystroke).collect()
}

/// 将击键转换为规范字符串。
pub fn keystroke_to_string(ks: &ParsedKeystroke) -> String {
    let mut parts = Vec::new();
    if ks.ctrl {
        parts.push("ctrl");
    }
    if ks.alt {
        parts.push("alt");
    }
    if ks.shift {
        parts.push("shift");
    }
    if ks.meta {
        parts.push("meta");
    }
    if ks.super_key {
        parts.push("cmd");
    }
    parts.push(&ks.key);
    parts.join("+")
}

/// 将和弦转换为规范字符串。
pub fn chord_to_string(chord: &Chord) -> String {
    chord
        .iter()
        .map(keystroke_to_string)
        .collect::<Vec<_>>()
        .join(" ")
}

/// 将击键转换为平台显示字符串。
pub fn keystroke_to_display_string(ks: &ParsedKeystroke, platform: &str) -> String {
    let mut parts = Vec::new();
    if ks.ctrl {
        parts.push("ctrl".to_string());
    }
    if ks.alt || ks.meta {
        parts.push(if platform == "macos" {
            "opt".to_string()
        } else {
            "alt".to_string()
        });
    }
    if ks.shift {
        parts.push("shift".to_string());
    }
    if ks.super_key {
        parts.push(if platform == "macos" {
            "cmd".to_string()
        } else {
            "super".to_string()
        });
    }
    parts.push(key_to_display_name(&ks.key));
    parts.join("+")
}

/// 将和弦转换为平台显示字符串。
pub fn chord_to_display_string(chord: &Chord, platform: &str) -> String {
    chord
        .iter()
        .map(|ks| keystroke_to_display_string(ks, platform))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 解析绑定块列表为平面绑定列表。
pub fn parse_bindings(blocks: &[KeybindingBlock]) -> Vec<ParsedBinding> {
    let mut bindings = Vec::new();
    for block in blocks {
        for (key, action) in &block.bindings {
            bindings.push(ParsedBinding {
                chord: parse_chord(key),
                action: action.clone(),
                context: block.context.clone(),
            });
        }
    }
    bindings
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn parse_keystroke_simple_key() {
        let ks = parse_keystroke("k");
        assert_eq!(ks.key, "k");
        assert!(!ks.ctrl);
        assert!(!ks.alt);
    }

    #[test]
    fn parse_keystroke_with_ctrl() {
        let ks = parse_keystroke("ctrl+k");
        assert_eq!(ks.key, "k");
        assert!(ks.ctrl);
        assert!(!ks.alt);
    }

    #[test]
    fn parse_keystroke_with_multiple_modifiers() {
        let ks = parse_keystroke("ctrl+shift+k");
        assert_eq!(ks.key, "k");
        assert!(ks.ctrl);
        assert!(ks.shift);
    }

    #[test]
    fn parse_keystroke_special_keys() {
        assert_eq!(parse_keystroke("esc").key, "escape");
        assert_eq!(parse_keystroke("return").key, "enter");
        assert_eq!(parse_keystroke("space").key, " ");
        assert_eq!(parse_keystroke("↑").key, "up");
        assert_eq!(parse_keystroke("↓").key, "down");
    }

    #[test]
    fn parse_keystroke_modifier_aliases() {
        let ks = parse_keystroke("opt+k");
        assert!(ks.alt);
        let ks = parse_keystroke("cmd+k");
        assert!(ks.super_key);
        let ks = parse_keystroke("control+k");
        assert!(ks.ctrl);
    }

    #[test]
    fn parse_chord_single() {
        let chord = parse_chord("ctrl+k");
        assert_eq!(chord.len(), 1);
        assert_eq!(chord[0].key, "k");
    }

    #[test]
    fn parse_chord_multi() {
        let chord = parse_chord("ctrl+k ctrl+s");
        assert_eq!(chord.len(), 2);
        assert_eq!(chord[0].key, "k");
        assert_eq!(chord[1].key, "s");
    }

    #[test]
    fn parse_chord_space_key() {
        let chord = parse_chord(" ");
        assert_eq!(chord.len(), 1);
        assert_eq!(chord[0].key, " ");
    }

    #[test]
    fn keystroke_to_string_roundtrip() {
        let ks = parse_keystroke("ctrl+shift+k");
        let s = keystroke_to_string(&ks);
        assert_eq!(s, "ctrl+shift+k");
    }

    #[test]
    fn chord_to_string_multi() {
        let chord = parse_chord("ctrl+k ctrl+s");
        assert_eq!(chord_to_string(&chord), "ctrl+k ctrl+s");
    }

    #[test]
    fn display_string_macos() {
        let ks = parse_keystroke("alt+k");
        let s = keystroke_to_display_string(&ks, "macos");
        assert!(s.contains("opt"));
    }

    #[test]
    fn display_string_linux() {
        let ks = parse_keystroke("alt+k");
        let s = keystroke_to_display_string(&ks, "linux");
        assert!(s.contains("alt"));
    }

    #[test]
    fn parse_bindings_from_blocks() {
        let blocks = vec![KeybindingBlock {
            context: "Global".to_string(),
            bindings: BTreeMap::from([
                ("ctrl+c".to_string(), Some("app:interrupt".to_string())),
                ("ctrl+d".to_string(), Some("app:exit".to_string())),
            ]),
        }];
        let bindings = parse_bindings(&blocks);
        assert_eq!(bindings.len(), 2);
        assert!(bindings.iter().all(|b| b.context == "Global"));
    }
}
