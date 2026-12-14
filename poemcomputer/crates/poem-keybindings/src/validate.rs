//! 快捷键验证器。

use crate::parser::parse_keystroke;
use crate::reserved::{normalize_key_for_comparison, reserved_shortcuts};
use crate::schema::is_valid_action;
use crate::types::{KeybindingBlock, VALID_CONTEXTS};

/// 验证警告类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeybindingWarningType {
    ParseError,
    Duplicate,
    Reserved,
    InvalidContext,
    InvalidAction,
}

/// 验证警告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeybindingWarning {
    pub warning_type: KeybindingWarningType,
    pub severity: String,
    pub message: String,
    pub key: Option<String>,
    pub context: Option<String>,
    pub action: Option<String>,
    pub suggestion: Option<String>,
}

/// 验证单个击键字符串。
fn validate_keystroke(keystroke: &str) -> Option<KeybindingWarning> {
    let parts: Vec<&str> = keystroke.split('+').collect();
    for part in &parts {
        if part.trim().is_empty() {
            return Some(KeybindingWarning {
                warning_type: KeybindingWarningType::ParseError,
                severity: "error".to_string(),
                message: format!("Empty key part in \"{keystroke}\""),
                key: Some(keystroke.to_string()),
                context: None,
                action: None,
                suggestion: Some("Remove extra \"+\" characters".to_string()),
            });
        }
    }

    let parsed = parse_keystroke(keystroke);
    if parsed.key.is_empty()
        && !parsed.ctrl
        && !parsed.alt
        && !parsed.shift
        && !parsed.meta
        && !parsed.super_key
    {
        return Some(KeybindingWarning {
            warning_type: KeybindingWarningType::ParseError,
            severity: "error".to_string(),
            message: format!("Could not parse keystroke \"{keystroke}\""),
            key: Some(keystroke.to_string()),
            context: None,
            action: None,
            suggestion: None,
        });
    }

    None
}

/// 验证绑定块。
fn validate_block(
    block: &KeybindingBlock,
    _block_index: usize,
    check_reserved: bool,
) -> Vec<KeybindingWarning> {
    let mut warnings = Vec::new();

    // 验证上下文
    if !VALID_CONTEXTS.contains(&block.context.as_str()) {
        warnings.push(KeybindingWarning {
            warning_type: KeybindingWarningType::InvalidContext,
            severity: "error".to_string(),
            message: format!("Unknown context \"{}\"", block.context),
            key: None,
            context: Some(block.context.clone()),
            action: None,
            suggestion: Some(format!("Valid contexts: {}", VALID_CONTEXTS.join(", "))),
        });
    }

    // 验证绑定
    for (key, action) in &block.bindings {
        // 验证键语法
        if let Some(warning) = validate_keystroke(key) {
            let mut w = warning;
            w.context = Some(block.context.clone());
            warnings.push(w);
        }

        // 验证动作
        if let Some(act) = action
            && !is_valid_action(act)
        {
            warnings.push(KeybindingWarning {
                warning_type: KeybindingWarningType::InvalidAction,
                severity: "warning".to_string(),
                message: format!("Invalid command binding \"{act}\" for \"{key}\""),
                key: Some(key.clone()),
                context: Some(block.context.clone()),
                action: Some(act.clone()),
                suggestion: Some("Command name may only contain alphanumeric characters, colons, hyphens, and underscores".to_string()),
            });
        }

        if check_reserved {
            for reserved in reserved_shortcuts(std::env::consts::OS) {
                if normalize_key_for_comparison(key) == normalize_key_for_comparison(reserved.key) {
                    warnings.push(KeybindingWarning {
                        warning_type: KeybindingWarningType::Reserved,
                        severity: reserved.severity.to_string(),
                        message: format!("Reserved shortcut \"{}\": {}", key, reserved.reason),
                        key: Some(key.clone()),
                        context: Some(block.context.clone()),
                        action: action.clone(),
                        suggestion: Some("Choose a different shortcut".to_string()),
                    });
                    break;
                }
            }
        }
    }

    warnings
}

/// 检查同一上下文中的重复绑定。
pub fn check_duplicates(blocks: &[KeybindingBlock]) -> Vec<KeybindingWarning> {
    let mut warnings = Vec::new();
    let mut seen_by_context: std::collections::HashMap<
        String,
        std::collections::HashMap<String, String>,
    > = std::collections::HashMap::new();

    for block in blocks {
        let context_map = seen_by_context.entry(block.context.clone()).or_default();

        for (key, action) in &block.bindings {
            let normalized = normalize_key_for_comparison(key);
            if let Some(existing) = context_map.get(&normalized)
                && existing != action.as_ref().unwrap_or(&"null".to_string())
            {
                warnings.push(KeybindingWarning {
                    warning_type: KeybindingWarningType::Duplicate,
                    severity: "warning".to_string(),
                    message: format!("Duplicate binding \"{}\" in {} context", key, block.context),
                    key: Some(key.clone()),
                    context: Some(block.context.clone()),
                    action: action.clone(),
                    suggestion: Some(format!(
                        "Previously bound to \"{}\". Only the last binding will be used.",
                        existing
                    )),
                });
            }
            context_map.insert(
                normalized,
                action.clone().unwrap_or_else(|| "null".to_string()),
            );
        }
    }

    warnings
}

/// 验证用户配置并返回所有警告。
pub fn validate_user_config(blocks: &[KeybindingBlock]) -> Vec<KeybindingWarning> {
    validate_config(blocks, true)
}

/// 验证内置默认绑定。
///
/// 默认绑定本身可以包含硬编码保留键；这些键在用户配置模板中会被过滤，
/// 但默认表仍需要保留用于运行时兜底行为。
pub fn validate_default_config(blocks: &[KeybindingBlock]) -> Vec<KeybindingWarning> {
    validate_config(blocks, false)
}

fn validate_config(blocks: &[KeybindingBlock], check_reserved: bool) -> Vec<KeybindingWarning> {
    let mut warnings = Vec::new();

    for (i, block) in blocks.iter().enumerate() {
        warnings.extend(validate_block(block, i, check_reserved));
    }

    warnings.extend(check_duplicates(blocks));

    // 去重
    let mut seen = std::collections::HashSet::new();
    warnings.retain(|w| {
        let key = format!(
            "{:?}:{}:{:?}",
            w.warning_type,
            w.key.as_deref().unwrap_or(""),
            w.context
        );
        seen.insert(key)
    });

    warnings
}

/// 格式化警告用于显示。
pub fn format_warning(warning: &KeybindingWarning) -> String {
    let icon = if warning.severity == "error" {
        "✗"
    } else {
        "⚠"
    };
    let mut msg = format!(
        "{icon} Keybinding {}: {}",
        warning.severity, warning.message
    );
    if let Some(suggestion) = &warning.suggestion {
        msg.push_str(&format!("\n  {suggestion}"));
    }
    msg
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn valid_block() -> KeybindingBlock {
        KeybindingBlock {
            context: "Global".to_string(),
            bindings: BTreeMap::from([("ctrl+l".to_string(), Some("app:redraw".to_string()))]),
        }
    }

    #[test]
    fn valid_config_no_warnings() {
        let blocks = vec![valid_block()];
        let warnings = validate_user_config(&blocks);
        assert!(
            warnings.is_empty(),
            "Expected no warnings, got: {warnings:?}"
        );
    }

    #[test]
    fn invalid_context_warning() {
        let blocks = vec![KeybindingBlock {
            context: "InvalidContext".to_string(),
            bindings: BTreeMap::from([("k".to_string(), Some("test:action".to_string()))]),
        }];
        let warnings = validate_user_config(&blocks);
        assert!(
            warnings
                .iter()
                .any(|w| w.warning_type == KeybindingWarningType::InvalidContext)
        );
    }

    #[test]
    fn duplicate_binding_warning() {
        // BTreeMap 会对键去重，因此使用同一上下文中的两个独立块测试跨块重复。
        // 但 check_duplicates 只检查同一块内部。
        // 因此改为测试两个上下文和键都相同的块。
        let blocks = vec![
            KeybindingBlock {
                context: "Global".to_string(),
                bindings: BTreeMap::from([("ctrl+k".to_string(), Some("action1".to_string()))]),
            },
            KeybindingBlock {
                context: "Global".to_string(),
                bindings: BTreeMap::from([("ctrl+k".to_string(), Some("action2".to_string()))]),
            },
        ];
        let warnings = check_duplicates(&blocks);
        assert!(
            warnings
                .iter()
                .any(|w| w.warning_type == KeybindingWarningType::Duplicate)
        );
    }

    #[test]
    fn empty_key_part_warning() {
        let blocks = vec![KeybindingBlock {
            context: "Global".to_string(),
            bindings: BTreeMap::from([("ctrl++k".to_string(), Some("test:action".to_string()))]),
        }];
        let warnings = validate_user_config(&blocks);
        assert!(
            warnings
                .iter()
                .any(|w| w.warning_type == KeybindingWarningType::ParseError)
        );
    }

    #[test]
    fn format_warning_includes_icon() {
        let warning = KeybindingWarning {
            warning_type: KeybindingWarningType::ParseError,
            severity: "error".to_string(),
            message: "Test error".to_string(),
            key: None,
            context: None,
            action: None,
            suggestion: Some("Fix it".to_string()),
        };
        let formatted = format_warning(&warning);
        assert!(formatted.contains("✗"));
        assert!(formatted.contains("Test error"));
        assert!(formatted.contains("Fix it"));
    }

    #[test]
    fn reserved_shortcut_warning() {
        let blocks = vec![KeybindingBlock {
            context: "Global".to_string(),
            bindings: BTreeMap::from([("ctrl+c".to_string(), Some("app:interrupt".to_string()))]),
        }];
        let warnings = validate_user_config(&blocks);
        assert!(
            warnings
                .iter()
                .any(|w| w.warning_type == KeybindingWarningType::Reserved)
        );
    }

    #[test]
    fn unknown_action_warning() {
        let blocks = vec![KeybindingBlock {
            context: "Global".to_string(),
            bindings: BTreeMap::from([("ctrl+l".to_string(), Some("bad:action".to_string()))]),
        }];
        let warnings = validate_user_config(&blocks);
        assert!(
            warnings
                .iter()
                .any(|w| w.warning_type == KeybindingWarningType::InvalidAction)
        );
    }
}
