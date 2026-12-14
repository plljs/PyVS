//! 默认快捷键绑定。

use crate::types::KeybindingBlock;
use std::collections::BTreeMap;

/// 默认快捷键绑定。
///
/// 与 TypeScript `DEFAULT_BINDINGS` 对齐。
pub fn default_bindings() -> Vec<KeybindingBlock> {
    let image_paste_key = if get_platform() == "windows" {
        "alt+v"
    } else {
        "ctrl+v"
    };
    vec![
        KeybindingBlock {
            context: "Global".to_string(),
            bindings: BTreeMap::from([
                ("ctrl+c".to_string(), Some("app:interrupt".to_string())),
                ("ctrl+d".to_string(), Some("app:exit".to_string())),
                ("ctrl+l".to_string(), Some("app:redraw".to_string())),
                ("ctrl+t".to_string(), Some("app:toggleTodos".to_string())),
                (
                    "ctrl+o".to_string(),
                    Some("app:toggleTranscript".to_string()),
                ),
                (
                    "ctrl+shift+b".to_string(),
                    Some("app:toggleBrief".to_string()),
                ),
                (
                    "ctrl+shift+o".to_string(),
                    Some("app:toggleTeammatePreview".to_string()),
                ),
                ("ctrl+r".to_string(), Some("history:search".to_string())),
                (
                    "ctrl+shift+f".to_string(),
                    Some("app:globalSearch".to_string()),
                ),
                (
                    "cmd+shift+f".to_string(),
                    Some("app:globalSearch".to_string()),
                ),
                (
                    "ctrl+shift+p".to_string(),
                    Some("app:quickOpen".to_string()),
                ),
                ("cmd+shift+p".to_string(), Some("app:quickOpen".to_string())),
                ("meta+j".to_string(), Some("app:toggleTerminal".to_string())),
            ]),
        },
        KeybindingBlock {
            context: "Chat".to_string(),
            bindings: BTreeMap::from([
                ("escape".to_string(), Some("chat:cancel".to_string())),
                (
                    "ctrl+x ctrl+k".to_string(),
                    Some("chat:killAgents".to_string()),
                ),
                ("shift+tab".to_string(), Some("chat:cycleMode".to_string())),
                ("meta+p".to_string(), Some("chat:modelPicker".to_string())),
                ("meta+o".to_string(), Some("chat:fastMode".to_string())),
                (
                    "meta+t".to_string(),
                    Some("chat:thinkingToggle".to_string()),
                ),
                ("enter".to_string(), Some("chat:submit".to_string())),
                ("up".to_string(), Some("history:previous".to_string())),
                ("down".to_string(), Some("history:next".to_string())),
                ("ctrl+_".to_string(), Some("chat:undo".to_string())),
                ("ctrl+shift+-".to_string(), Some("chat:undo".to_string())),
                (
                    "ctrl+x ctrl+e".to_string(),
                    Some("chat:externalEditor".to_string()),
                ),
                (
                    "ctrl+g".to_string(),
                    Some("chat:externalEditor".to_string()),
                ),
                ("ctrl+s".to_string(), Some("chat:stash".to_string())),
                (
                    image_paste_key.to_string(),
                    Some("chat:imagePaste".to_string()),
                ),
                (
                    "shift+up".to_string(),
                    Some("chat:messageActions".to_string()),
                ),
                ("space".to_string(), Some("voice:pushToTalk".to_string())),
            ]),
        },
        KeybindingBlock {
            context: "Autocomplete".to_string(),
            bindings: BTreeMap::from([
                ("tab".to_string(), Some("autocomplete:accept".to_string())),
                (
                    "escape".to_string(),
                    Some("autocomplete:dismiss".to_string()),
                ),
                ("up".to_string(), Some("autocomplete:previous".to_string())),
                ("down".to_string(), Some("autocomplete:next".to_string())),
            ]),
        },
        KeybindingBlock {
            context: "Confirmation".to_string(),
            bindings: BTreeMap::from([
                ("y".to_string(), Some("confirm:yes".to_string())),
                ("n".to_string(), Some("confirm:no".to_string())),
                ("enter".to_string(), Some("confirm:yes".to_string())),
                ("escape".to_string(), Some("confirm:no".to_string())),
                ("up".to_string(), Some("confirm:previous".to_string())),
                ("down".to_string(), Some("confirm:next".to_string())),
                ("tab".to_string(), Some("confirm:nextField".to_string())),
                ("space".to_string(), Some("confirm:toggle".to_string())),
                (
                    "shift+tab".to_string(),
                    Some("confirm:cycleMode".to_string()),
                ),
                (
                    "ctrl+e".to_string(),
                    Some("confirm:toggleExplanation".to_string()),
                ),
                (
                    "ctrl+d".to_string(),
                    Some("permission:toggleDebug".to_string()),
                ),
            ]),
        },
        KeybindingBlock {
            context: "Settings".to_string(),
            bindings: BTreeMap::from([
                ("escape".to_string(), Some("confirm:no".to_string())),
                ("up".to_string(), Some("select:previous".to_string())),
                ("down".to_string(), Some("select:next".to_string())),
                ("k".to_string(), Some("select:previous".to_string())),
                ("j".to_string(), Some("select:next".to_string())),
                ("ctrl+p".to_string(), Some("select:previous".to_string())),
                ("ctrl+n".to_string(), Some("select:next".to_string())),
                ("space".to_string(), Some("select:accept".to_string())),
                ("enter".to_string(), Some("settings:close".to_string())),
                ("/".to_string(), Some("settings:search".to_string())),
                ("r".to_string(), Some("settings:retry".to_string())),
            ]),
        },
        KeybindingBlock {
            context: "Select".to_string(),
            bindings: BTreeMap::from([
                ("up".to_string(), Some("select:previous".to_string())),
                ("down".to_string(), Some("select:next".to_string())),
                ("j".to_string(), Some("select:next".to_string())),
                ("k".to_string(), Some("select:previous".to_string())),
                ("ctrl+n".to_string(), Some("select:next".to_string())),
                ("ctrl+p".to_string(), Some("select:previous".to_string())),
                ("enter".to_string(), Some("select:accept".to_string())),
                ("escape".to_string(), Some("select:cancel".to_string())),
            ]),
        },
        KeybindingBlock {
            context: "Transcript".to_string(),
            bindings: BTreeMap::from([
                (
                    "ctrl+e".to_string(),
                    Some("transcript:toggleShowAll".to_string()),
                ),
                ("ctrl+c".to_string(), Some("transcript:exit".to_string())),
                ("escape".to_string(), Some("transcript:exit".to_string())),
                ("q".to_string(), Some("transcript:exit".to_string())),
            ]),
        },
        KeybindingBlock {
            context: "Help".to_string(),
            bindings: BTreeMap::from([("escape".to_string(), Some("help:dismiss".to_string()))]),
        },
        KeybindingBlock {
            context: "Tabs".to_string(),
            bindings: BTreeMap::from([
                ("tab".to_string(), Some("tabs:next".to_string())),
                ("shift+tab".to_string(), Some("tabs:previous".to_string())),
                ("right".to_string(), Some("tabs:next".to_string())),
                ("left".to_string(), Some("tabs:previous".to_string())),
            ]),
        },
        KeybindingBlock {
            context: "Scroll".to_string(),
            bindings: BTreeMap::from([
                ("pageup".to_string(), Some("scroll:pageUp".to_string())),
                ("pagedown".to_string(), Some("scroll:pageDown".to_string())),
                ("wheelup".to_string(), Some("scroll:lineUp".to_string())),
                ("wheeldown".to_string(), Some("scroll:lineDown".to_string())),
                ("ctrl+home".to_string(), Some("scroll:top".to_string())),
                ("ctrl+end".to_string(), Some("scroll:bottom".to_string())),
                (
                    "ctrl+shift+c".to_string(),
                    Some("selection:copy".to_string()),
                ),
                ("cmd+c".to_string(), Some("selection:copy".to_string())),
            ]),
        },
        KeybindingBlock {
            context: "HistorySearch".to_string(),
            bindings: BTreeMap::from([
                ("ctrl+r".to_string(), Some("historySearch:next".to_string())),
                (
                    "escape".to_string(),
                    Some("historySearch:accept".to_string()),
                ),
                ("tab".to_string(), Some("historySearch:accept".to_string())),
                (
                    "ctrl+c".to_string(),
                    Some("historySearch:cancel".to_string()),
                ),
                (
                    "enter".to_string(),
                    Some("historySearch:execute".to_string()),
                ),
            ]),
        },
        KeybindingBlock {
            context: "Task".to_string(),
            bindings: BTreeMap::from([("ctrl+b".to_string(), Some("task:background".to_string()))]),
        },
        KeybindingBlock {
            context: "ThemePicker".to_string(),
            bindings: BTreeMap::from([(
                "ctrl+t".to_string(),
                Some("theme:toggleSyntaxHighlighting".to_string()),
            )]),
        },
        KeybindingBlock {
            context: "Attachments".to_string(),
            bindings: BTreeMap::from([
                ("right".to_string(), Some("attachments:next".to_string())),
                ("left".to_string(), Some("attachments:previous".to_string())),
                (
                    "backspace".to_string(),
                    Some("attachments:remove".to_string()),
                ),
                ("delete".to_string(), Some("attachments:remove".to_string())),
                ("down".to_string(), Some("attachments:exit".to_string())),
                ("escape".to_string(), Some("attachments:exit".to_string())),
            ]),
        },
        KeybindingBlock {
            context: "Footer".to_string(),
            bindings: BTreeMap::from([
                ("up".to_string(), Some("footer:up".to_string())),
                ("ctrl+p".to_string(), Some("footer:up".to_string())),
                ("down".to_string(), Some("footer:down".to_string())),
                ("ctrl+n".to_string(), Some("footer:down".to_string())),
                ("right".to_string(), Some("footer:next".to_string())),
                ("left".to_string(), Some("footer:previous".to_string())),
                ("enter".to_string(), Some("footer:openSelected".to_string())),
                (
                    "escape".to_string(),
                    Some("footer:clearSelection".to_string()),
                ),
            ]),
        },
        KeybindingBlock {
            context: "MessageSelector".to_string(),
            bindings: BTreeMap::from([
                ("up".to_string(), Some("messageSelector:up".to_string())),
                ("down".to_string(), Some("messageSelector:down".to_string())),
                ("k".to_string(), Some("messageSelector:up".to_string())),
                ("j".to_string(), Some("messageSelector:down".to_string())),
                ("ctrl+p".to_string(), Some("messageSelector:up".to_string())),
                (
                    "ctrl+n".to_string(),
                    Some("messageSelector:down".to_string()),
                ),
                (
                    "ctrl+up".to_string(),
                    Some("messageSelector:top".to_string()),
                ),
                (
                    "shift+up".to_string(),
                    Some("messageSelector:top".to_string()),
                ),
                (
                    "meta+up".to_string(),
                    Some("messageSelector:top".to_string()),
                ),
                (
                    "shift+k".to_string(),
                    Some("messageSelector:top".to_string()),
                ),
                (
                    "ctrl+down".to_string(),
                    Some("messageSelector:bottom".to_string()),
                ),
                (
                    "shift+down".to_string(),
                    Some("messageSelector:bottom".to_string()),
                ),
                (
                    "meta+down".to_string(),
                    Some("messageSelector:bottom".to_string()),
                ),
                (
                    "shift+j".to_string(),
                    Some("messageSelector:bottom".to_string()),
                ),
                (
                    "enter".to_string(),
                    Some("messageSelector:select".to_string()),
                ),
            ]),
        },
        KeybindingBlock {
            context: "MessageActions".to_string(),
            bindings: BTreeMap::from([
                ("up".to_string(), Some("messageActions:prev".to_string())),
                ("down".to_string(), Some("messageActions:next".to_string())),
                ("k".to_string(), Some("messageActions:prev".to_string())),
                ("j".to_string(), Some("messageActions:next".to_string())),
                (
                    "meta+up".to_string(),
                    Some("messageActions:top".to_string()),
                ),
                (
                    "meta+down".to_string(),
                    Some("messageActions:bottom".to_string()),
                ),
                (
                    "super+up".to_string(),
                    Some("messageActions:top".to_string()),
                ),
                (
                    "super+down".to_string(),
                    Some("messageActions:bottom".to_string()),
                ),
                (
                    "shift+up".to_string(),
                    Some("messageActions:prevUser".to_string()),
                ),
                (
                    "shift+down".to_string(),
                    Some("messageActions:nextUser".to_string()),
                ),
                (
                    "escape".to_string(),
                    Some("messageActions:escape".to_string()),
                ),
                (
                    "ctrl+c".to_string(),
                    Some("messageActions:ctrlc".to_string()),
                ),
                (
                    "enter".to_string(),
                    Some("messageActions:enter".to_string()),
                ),
                ("c".to_string(), Some("messageActions:c".to_string())),
                ("p".to_string(), Some("messageActions:p".to_string())),
            ]),
        },
        KeybindingBlock {
            context: "DiffDialog".to_string(),
            bindings: BTreeMap::from([
                ("escape".to_string(), Some("diff:dismiss".to_string())),
                ("left".to_string(), Some("diff:previousSource".to_string())),
                ("right".to_string(), Some("diff:nextSource".to_string())),
                ("up".to_string(), Some("diff:previousFile".to_string())),
                ("down".to_string(), Some("diff:nextFile".to_string())),
                ("enter".to_string(), Some("diff:viewDetails".to_string())),
            ]),
        },
        KeybindingBlock {
            context: "ModelPicker".to_string(),
            bindings: BTreeMap::from([
                (
                    "left".to_string(),
                    Some("modelPicker:decreaseEffort".to_string()),
                ),
                (
                    "right".to_string(),
                    Some("modelPicker:increaseEffort".to_string()),
                ),
            ]),
        },
        KeybindingBlock {
            context: "Plugin".to_string(),
            bindings: BTreeMap::from([
                ("space".to_string(), Some("plugin:toggle".to_string())),
                ("i".to_string(), Some("plugin:install".to_string())),
            ]),
        },
    ]
}

fn get_platform() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_bindings;
    use crate::validate::validate_default_config;

    #[test]
    fn default_bindings_are_valid() {
        let blocks = default_bindings();
        let warnings = validate_default_config(&blocks);
        // 仅期望对我们可能添加的非标准上下文的警告
        let errors: Vec<_> = warnings.iter().filter(|w| w.severity == "error").collect();
        assert!(
            errors.is_empty(),
            "Default bindings have errors: {errors:?}"
        );
    }

    #[test]
    fn default_bindings_have_global_context() {
        let blocks = default_bindings();
        assert!(blocks.iter().any(|b| b.context == "Global"));
    }

    #[test]
    fn default_bindings_have_chat_context() {
        let blocks = default_bindings();
        assert!(blocks.iter().any(|b| b.context == "Chat"));
    }

    #[test]
    fn default_bindings_parse_to_valid_chords() {
        let blocks = default_bindings();
        let bindings = parse_bindings(&blocks);
        assert!(
            bindings.len() > 20,
            "Expected >20 bindings, got {}",
            bindings.len()
        );
        assert!(bindings.iter().all(|b| !b.chord.is_empty()));
    }

    #[test]
    fn global_has_interrupt_binding() {
        let blocks = default_bindings();
        let global = blocks.iter().find(|b| b.context == "Global").unwrap();
        assert_eq!(
            global.bindings.get("ctrl+c"),
            Some(&Some("app:interrupt".to_string()))
        );
    }
}
