//! keybindings.json schema 元数据与模板生成。

use crate::defaults::default_bindings;
use crate::reserved::{NON_REBINDABLE, normalize_key_for_comparison};
use crate::types::{KeybindingBlock, VALID_CONTEXTS};
use std::collections::BTreeSet;

pub const SCHEMA_URL: &str = "https://www.schemastore.org/poem-code-keybindings.json";
pub const DOCS_URL: &str = "https://code.poem.com/docs/en/keybindings";

/// 上下文说明。
pub fn context_description(context: &str) -> Option<&'static str> {
    match context {
        "Global" => Some("Active everywhere, regardless of focus"),
        "Chat" => Some("When the chat input is focused"),
        "Autocomplete" => Some("When autocomplete menu is visible"),
        "Confirmation" => Some("When a confirmation/permission dialog is shown"),
        "Help" => Some("When the help overlay is open"),
        "Transcript" => Some("When viewing the transcript"),
        "HistorySearch" => Some("When searching command history (ctrl+r)"),
        "Task" => Some("When a task/agent is running in the foreground"),
        "ThemePicker" => Some("When the theme picker is open"),
        "Settings" => Some("When the settings menu is open"),
        "Tabs" => Some("When tab navigation is active"),
        "Attachments" => Some("When navigating image attachments in a select dialog"),
        "Footer" => Some("When footer indicators are focused"),
        "MessageSelector" => Some("When the message selector (rewind) is open"),
        "DiffDialog" => Some("When the diff dialog is open"),
        "ModelPicker" => Some("When the model picker is open"),
        "Select" => Some("When a select/list component is focused"),
        "Plugin" => Some("When the plugin dialog is open"),
        "Scroll" => Some("When a scroll container is focused"),
        "MessageActions" => Some("When message actions are open"),
        _ => None,
    }
}

/// 有效 action 集合。
pub const KEYBINDING_ACTIONS: &[&str] = &[
    "app:interrupt",
    "app:exit",
    "app:toggleTodos",
    "app:toggleTranscript",
    "app:toggleBrief",
    "app:toggleTeammatePreview",
    "app:toggleTerminal",
    "app:redraw",
    "app:globalSearch",
    "app:quickOpen",
    "history:search",
    "history:previous",
    "history:next",
    "chat:cancel",
    "chat:killAgents",
    "chat:cycleMode",
    "chat:modelPicker",
    "chat:fastMode",
    "chat:thinkingToggle",
    "chat:submit",
    "chat:newline",
    "chat:undo",
    "chat:externalEditor",
    "chat:stash",
    "chat:imagePaste",
    "chat:messageActions",
    "autocomplete:accept",
    "autocomplete:dismiss",
    "autocomplete:previous",
    "autocomplete:next",
    "confirm:yes",
    "confirm:no",
    "confirm:previous",
    "confirm:next",
    "confirm:nextField",
    "confirm:previousField",
    "confirm:cycleMode",
    "confirm:toggle",
    "confirm:toggleExplanation",
    "tabs:next",
    "tabs:previous",
    "transcript:toggleShowAll",
    "transcript:exit",
    "historySearch:next",
    "historySearch:accept",
    "historySearch:cancel",
    "historySearch:execute",
    "task:background",
    "theme:toggleSyntaxHighlighting",
    "help:dismiss",
    "attachments:next",
    "attachments:previous",
    "attachments:remove",
    "attachments:exit",
    "footer:up",
    "footer:down",
    "footer:next",
    "footer:previous",
    "footer:openSelected",
    "footer:clearSelection",
    "footer:close",
    "messageSelector:up",
    "messageSelector:down",
    "messageSelector:top",
    "messageSelector:bottom",
    "messageSelector:select",
    "diff:dismiss",
    "diff:previousSource",
    "diff:nextSource",
    "diff:back",
    "diff:viewDetails",
    "diff:previousFile",
    "diff:nextFile",
    "modelPicker:decreaseEffort",
    "modelPicker:increaseEffort",
    "select:next",
    "select:previous",
    "select:accept",
    "select:cancel",
    "plugin:toggle",
    "plugin:install",
    "permission:toggleDebug",
    "settings:search",
    "settings:retry",
    "settings:close",
    "voice:pushToTalk",
];

pub fn is_valid_action(action: &str) -> bool {
    KEYBINDING_ACTIONS.contains(&action)
        || action.strip_prefix("command:").is_some_and(|name| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_'))
        })
}

/// 过滤模板中的不可重绑定快捷键。
pub fn filter_reserved_shortcuts(blocks: &[KeybindingBlock]) -> Vec<KeybindingBlock> {
    let reserved = NON_REBINDABLE
        .iter()
        .map(|item| normalize_key_for_comparison(item.key))
        .collect::<BTreeSet<_>>();

    blocks
        .iter()
        .filter_map(|block| {
            let bindings = block
                .bindings
                .iter()
                .filter(|(key, _)| !reserved.contains(&normalize_key_for_comparison(key)))
                .map(|(key, action)| (key.clone(), action.clone()))
                .collect();
            let filtered = KeybindingBlock {
                context: block.context.clone(),
                bindings,
            };
            (!filtered.bindings.is_empty()).then_some(filtered)
        })
        .collect()
}

/// 生成不依赖 serde 的稳定 JSON 模板。
pub fn generate_keybindings_template() -> String {
    let bindings = filter_template_bindings(&default_bindings());
    let mut out = String::new();
    out.push_str("{\n");
    out.push_str(&format!("  \"$schema\": \"{}\",\n", SCHEMA_URL));
    out.push_str(&format!("  \"$docs\": \"{}\",\n", DOCS_URL));
    out.push_str("  \"bindings\": [\n");
    for (block_index, block) in bindings.iter().enumerate() {
        out.push_str("    {\n");
        out.push_str(&format!("      \"context\": \"{}\",\n", block.context));
        out.push_str("      \"bindings\": {\n");
        for (index, (key, action)) in block.bindings.iter().enumerate() {
            let value = action
                .as_ref()
                .map(|action| format!("\"{}\"", escape_json(action)))
                .unwrap_or_else(|| "null".to_string());
            let comma = if index + 1 == block.bindings.len() {
                ""
            } else {
                ","
            };
            out.push_str(&format!(
                "        \"{}\": {}{}\n",
                escape_json(key),
                value,
                comma
            ));
        }
        out.push_str("      }\n");
        let comma = if block_index + 1 == bindings.len() {
            ""
        } else {
            ","
        };
        out.push_str(&format!("    }}{}\n", comma));
    }
    out.push_str("  ]\n");
    out.push_str("}\n");
    out
}

fn filter_template_bindings(blocks: &[KeybindingBlock]) -> Vec<KeybindingBlock> {
    let image_key = image_paste_key();
    filter_reserved_shortcuts(blocks)
        .into_iter()
        .filter_map(|mut block| {
            if block.context == "Chat" {
                block.bindings.retain(|key, action| {
                    action.as_deref() != Some("chat:imagePaste") || key == image_key
                });
            }
            (!block.bindings.is_empty()).then_some(block)
        })
        .collect()
}

fn image_paste_key() -> &'static str {
    if cfg!(windows) { "alt+v" } else { "ctrl+v" }
}

fn escape_json(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn schema_summary() -> String {
    format!(
        "contexts={}, actions={}, schema={}",
        VALID_CONTEXTS.len(),
        KEYBINDING_ACTIONS.len(),
        SCHEMA_URL
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_validation_accepts_known_and_command_actions() {
        assert!(is_valid_action("app:interrupt"));
        assert!(is_valid_action("command:help"));
        assert!(is_valid_action("command:plugin-install"));
        assert!(!is_valid_action("command:bad action"));
        assert!(!is_valid_action("unknown:action"));
    }

    #[test]
    fn template_filters_non_rebindable_keys() {
        let template = generate_keybindings_template();
        assert!(template.contains(SCHEMA_URL));
        assert!(!template.contains("\"ctrl+c\""));
        assert!(template.contains("\"ctrl+l\""));
    }

    #[test]
    fn template_keeps_only_ts_platform_image_paste_key() {
        let template = generate_keybindings_template();
        assert!(template.contains(&format!("\"{}\": \"chat:imagePaste\"", image_paste_key())));
        if cfg!(windows) {
            assert!(!template.contains("\"ctrl+v\": \"chat:imagePaste\""));
        } else {
            assert!(!template.contains("\"alt+v\": \"chat:imagePaste\""));
        }
    }

    #[test]
    fn context_descriptions_cover_valid_contexts() {
        for context in VALID_CONTEXTS {
            assert!(
                context_description(context).is_some(),
                "missing description for {context}"
            );
        }
    }
}
