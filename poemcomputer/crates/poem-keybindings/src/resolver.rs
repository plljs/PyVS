//! 快捷键解析器。

use crate::matcher::{keystrokes_equal, matches_binding};
use crate::types::{ChordResolveResult, ParsedBinding, ParsedKeystroke, ResolveResult};

/// 解析按键输入到动作。
///
/// `active_contexts` 是当前活跃的上下文列表；`bindings` 是所有已解析的绑定。
#[allow(clippy::too_many_arguments)]
pub fn resolve_key(
    input: &str,
    ctrl: bool,
    shift: bool,
    meta: bool,
    super_key: bool,
    escape: bool,
    active_contexts: &[&str],
    bindings: &[ParsedBinding],
) -> ResolveResult {
    let mut match_result: Option<&ParsedBinding> = None;
    let ctx_set: std::collections::HashSet<&str> = active_contexts.iter().copied().collect();

    for binding in bindings {
        // Phase 1: 仅处理单击键绑定
        if binding.chord.len() != 1 {
            continue;
        }
        if !ctx_set.contains(binding.context.as_str()) {
            continue;
        }
        if matches_binding(input, ctrl, shift, meta, super_key, escape, binding) {
            match_result = Some(binding);
        }
    }

    match match_result {
        None => ResolveResult::None,
        Some(binding) => match &binding.action {
            None => ResolveResult::Unbound,
            Some(action) => ResolveResult::Match {
                action: action.clone(),
            },
        },
    }
}

/// 从击键和输入构建 ParsedKeystroke。
fn build_keystroke(
    input: &str,
    ctrl: bool,
    shift: bool,
    meta: bool,
    super_key: bool,
    escape: bool,
) -> Option<ParsedKeystroke> {
    let key_name = if escape {
        "escape".to_string()
    } else if input.is_empty() {
        return None;
    } else {
        input.to_ascii_lowercase()
    };
    // Escape 的 meta 修正
    let effective_meta = if escape { false } else { meta };
    Some(ParsedKeystroke {
        key: key_name,
        ctrl,
        alt: effective_meta,
        shift,
        meta: effective_meta,
        super_key,
    })
}

/// 检查和弦前缀是否匹配绑定的开头。
fn chord_prefix_matches(prefix: &[ParsedKeystroke], binding: &ParsedBinding) -> bool {
    if prefix.len() >= binding.chord.len() {
        return false;
    }
    for (i, prefix_key) in prefix.iter().enumerate() {
        if let Some(binding_key) = binding.chord.get(i) {
            if !keystrokes_equal(prefix_key, binding_key) {
                return false;
            }
        } else {
            return false;
        }
    }
    true
}

/// 检查完整和弦是否匹配绑定。
fn chord_exactly_matches(chord: &[ParsedKeystroke], binding: &ParsedBinding) -> bool {
    if chord.len() != binding.chord.len() {
        return false;
    }
    for (chord_key, binding_key) in chord.iter().zip(binding.chord.iter()) {
        if !keystrokes_equal(chord_key, binding_key) {
            return false;
        }
    }
    true
}

/// 带和弦状态的按键解析。
///
/// 处理多击键和弦绑定，如 "ctrl+k ctrl+s"。
#[allow(clippy::too_many_arguments)]
pub fn resolve_key_with_chord_state(
    input: &str,
    ctrl: bool,
    shift: bool,
    meta: bool,
    super_key: bool,
    escape: bool,
    active_contexts: &[&str],
    bindings: &[ParsedBinding],
    pending: Option<&[ParsedKeystroke]>,
) -> ChordResolveResult {
    // Escape 取消和弦
    if escape && pending.is_some() {
        return ChordResolveResult::ChordCancelled;
    }

    // 构建当前击键
    let current = match build_keystroke(input, ctrl, shift, meta, super_key, escape) {
        Some(ks) => ks,
        None => {
            if pending.is_some() {
                return ChordResolveResult::ChordCancelled;
            }
            return ChordResolveResult::None;
        }
    };

    // 构建完整和弦序列
    let mut test_chord: Vec<ParsedKeystroke> = match pending {
        Some(p) => p.to_vec(),
        None => Vec::new(),
    };
    test_chord.push(current);

    // 按上下文过滤绑定
    let ctx_set: std::collections::HashSet<&str> = active_contexts.iter().copied().collect();
    let context_bindings: Vec<&ParsedBinding> = bindings
        .iter()
        .filter(|b| ctx_set.contains(b.context.as_str()))
        .collect();

    // 检查是否有更长的和弦前缀匹配
    let mut has_longer_chords = false;
    for binding in &context_bindings {
        if binding.chord.len() > test_chord.len()
            && chord_prefix_matches(&test_chord, binding)
            && binding.action.is_some()
        {
            has_longer_chords = true;
            break;
        }
    }

    if has_longer_chords {
        return ChordResolveResult::ChordStarted {
            pending: test_chord,
        };
    }

    // 检查完全匹配（最后一个获胜）
    let mut exact_match: Option<&ParsedBinding> = None;
    for binding in &context_bindings {
        if chord_exactly_matches(&test_chord, binding) {
            exact_match = Some(binding);
        }
    }

    if let Some(m) = exact_match {
        return match &m.action {
            None => ChordResolveResult::Unbound,
            Some(action) => ChordResolveResult::Match {
                action: action.clone(),
            },
        };
    }

    // 没有匹配也没有潜在的更长和弦
    if pending.is_some() {
        return ChordResolveResult::ChordCancelled;
    }
    ChordResolveResult::None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::{parse_bindings, parse_keystroke};
    use crate::types::KeybindingBlock;
    use std::collections::BTreeMap;

    fn test_bindings() -> Vec<ParsedBinding> {
        let blocks = vec![
            KeybindingBlock {
                context: "Global".to_string(),
                bindings: BTreeMap::from([
                    ("ctrl+c".to_string(), Some("app:interrupt".to_string())),
                    ("ctrl+d".to_string(), Some("app:exit".to_string())),
                    ("ctrl+l".to_string(), Some("app:redraw".to_string())),
                ]),
            },
            KeybindingBlock {
                context: "Chat".to_string(),
                bindings: BTreeMap::from([
                    ("escape".to_string(), Some("chat:cancel".to_string())),
                    ("enter".to_string(), Some("chat:submit".to_string())),
                    ("ctrl+k ctrl+s".to_string(), Some("chat:stash".to_string())),
                ]),
            },
        ];
        parse_bindings(&blocks)
    }

    #[test]
    fn resolve_simple_match() {
        let bindings = test_bindings();
        let result = resolve_key(
            "c",
            true,
            false,
            false,
            false,
            false,
            &["Global"],
            &bindings,
        );
        assert_eq!(
            result,
            ResolveResult::Match {
                action: "app:interrupt".to_string()
            }
        );
    }

    #[test]
    fn resolve_no_match() {
        let bindings = test_bindings();
        let result = resolve_key(
            "z",
            false,
            false,
            false,
            false,
            false,
            &["Global"],
            &bindings,
        );
        assert_eq!(result, ResolveResult::None);
    }

    #[test]
    fn resolve_wrong_context() {
        let bindings = test_bindings();
        let result = resolve_key("c", true, false, false, false, false, &["Chat"], &bindings);
        assert_eq!(result, ResolveResult::None);
    }

    #[test]
    fn resolve_escape_key() {
        let bindings = test_bindings();
        let result = resolve_key("", false, false, true, false, true, &["Chat"], &bindings);
        assert_eq!(
            result,
            ResolveResult::Match {
                action: "chat:cancel".to_string()
            }
        );
    }

    #[test]
    fn resolve_chord_started() {
        let bindings = test_bindings();
        // ctrl+k should start a chord
        let result = resolve_key_with_chord_state(
            "k",
            true,
            false,
            false,
            false,
            false,
            &["Chat"],
            &bindings,
            None,
        );
        assert!(matches!(result, ChordResolveResult::ChordStarted { .. }));
    }

    #[test]
    fn resolve_chord_completed() {
        let bindings = test_bindings();
        // First: ctrl+k starts chord
        let pending = match resolve_key_with_chord_state(
            "k",
            true,
            false,
            false,
            false,
            false,
            &["Chat"],
            &bindings,
            None,
        ) {
            ChordResolveResult::ChordStarted { pending } => pending,
            _ => panic!("Expected chord started"),
        };
        // Second: ctrl+s completes chord
        let result = resolve_key_with_chord_state(
            "s",
            true,
            false,
            false,
            false,
            false,
            &["Chat"],
            &bindings,
            Some(&pending),
        );
        assert_eq!(
            result,
            ChordResolveResult::Match {
                action: "chat:stash".to_string()
            }
        );
    }

    #[test]
    fn resolve_chord_cancelled_by_escape() {
        let bindings = test_bindings();
        let pending = vec![parse_keystroke("ctrl+k")];
        let result = resolve_key_with_chord_state(
            "",
            false,
            false,
            true,
            false,
            true,
            &["Chat"],
            &bindings,
            Some(&pending),
        );
        assert_eq!(result, ChordResolveResult::ChordCancelled);
    }
}
