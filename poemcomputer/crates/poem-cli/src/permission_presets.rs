//! Shared approval presets. Explicit deny rules remain authoritative.
use poem_protocol::PermissionBehavior;
use std::path::Path;

pub fn is_full_access_mode(mode: &str) -> bool {
    poem_protocol::canonical_permission_mode(mode) == Some("bypassPermissions")
}

pub fn is_dont_ask_mode(mode: &str) -> bool {
    poem_protocol::canonical_permission_mode(mode) == Some("dontAsk")
}

pub fn has_full_access(mode: &str, sandbox: Option<&serde_json::Value>) -> bool {
    !is_dont_ask_mode(mode)
        && (is_full_access_mode(mode) || preset_name(sandbox) == Some("full_access"))
}

pub fn effective_preset_name<'a>(
    mode: &str,
    sandbox: Option<&'a serde_json::Value>,
) -> Option<&'a str> {
    if is_dont_ask_mode(mode) {
        Some("dont_ask")
    } else if is_full_access_mode(mode) {
        Some("full_access")
    } else {
        preset_name(sandbox)
    }
}

pub fn preset_name(sandbox: Option<&serde_json::Value>) -> Option<&str> {
    sandbox?
        .get("permissionPreset")?
        .as_str()
        .filter(|value| matches!(*value, "ask_external" | "risk_only" | "full_access"))
}

fn external_path(value: &serde_json::Value, workspace: &Path) -> bool {
    match value {
        serde_json::Value::Object(values) => values.values().any(|v| external_path(v, workspace)),
        serde_json::Value::Array(values) => values.iter().any(|v| external_path(v, workspace)),
        serde_json::Value::String(value) => value.split_whitespace().any(|token| {
            let token = token.trim_matches(|c: char| "\"'()[]{};,".contains(c));
            let path = Path::new(token);
            let absolute = path.is_absolute()
                || (token.len() > 2
                    && token.as_bytes()[1] == b':'
                    && matches!(token.as_bytes()[2], b'/' | b'\\'));
            let candidate = if absolute {
                path.to_path_buf()
            } else {
                workspace.join(path)
            };
            let normalized = std::fs::canonicalize(&candidate)
                .unwrap_or_else(|_| poem_permission::path_guard::normalize_path(&candidate));
            (absolute || token.contains("../") || token.contains("..\\"))
                && !normalized.starts_with(poem_permission::path_guard::normalize_path(workspace))
        }),
        _ => false,
    }
}

pub fn preset_behavior(
    preset: &str,
    tool: &str,
    input: &serde_json::Value,
    workspace: &Path,
) -> PermissionBehavior {
    if preset == "dont_ask" {
        // Mirror poem-permission's DontAsk rule: read-only tools are allowed,
        // everything else (Write, Edit, Bash, PowerShell, ...) is denied.
        // The predicate is case-sensitive, so check the original tool name.
        return if poem_protocol::permission::is_read_only_tool_name(tool) {
            PermissionBehavior::Allow
        } else {
            PermissionBehavior::Deny
        };
    }
    if preset == "full_access" {
        return PermissionBehavior::Allow;
    }
    let tool = tool.to_ascii_lowercase();
    // WebFetch has a separate host authorization gate; avoid prompting twice.
    if preset == "ask_external" && tool == "webfetch" {
        return PermissionBehavior::Allow;
    }
    let command = input
        .get("command")
        .or_else(|| input.get("cmd"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    fn has_network_url(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Object(values) => values.values().any(has_network_url),
            serde_json::Value::Array(values) => values.iter().any(has_network_url),
            serde_json::Value::String(value) => {
                let value = value.to_ascii_lowercase();
                value.contains("http://") || value.contains("https://")
            }
            _ => false,
        }
    }
    let network = matches!(tool.as_str(), "webfetch" | "websearch")
        || has_network_url(input)
        || command.contains("http://")
        || command.contains("https://")
        || [
            "curl",
            "wget",
            "invoke-webrequest",
            "invoke-restmethod",
            "ssh",
            "scp",
            "git push",
            "git fetch",
            "npm install",
            "pip install",
        ]
        .iter()
        .any(|word| command.to_ascii_lowercase().contains(word));
    if preset == "ask_external" && (network || external_path(input, workspace)) {
        return PermissionBehavior::Ask;
    }
    // 引擎的只读白名单（绿色工具）不需要审批。这里直接复用同一份名单，避免档位自己维护一份
    // 不同步的 `known` 列表，导致白名单里的工具仍然弹窗。外部路径/联网已在上面按档位处理。
    if poem_protocol::permission::READ_ONLY_TOOL_NAMES
        .iter()
        .any(|name| name.eq_ignore_ascii_case(&tool))
    {
        return PermissionBehavior::Allow;
    }
    let risky_shell = match tool.as_str() {
        "bash" => {
            poem_tools::execution_tools::bash_command_permission_review_hint(command, workspace)
                .is_some()
        }
        "powershell" | "shell" => {
            poem_tools::execution_tools::powershell_command_permission_review_hint(
                command, workspace,
            )
            .is_some()
        }
        _ => false,
    };
    let known = matches!(
        tool.as_str(),
        "read"
            | "write"
            | "edit"
            | "glob"
            | "grep"
            | "ls"
            | "bash"
            | "powershell"
            | "shell"
            | "webfetch"
            | "websearch"
            | "todowrite"
            | "tasklist"
            | "taskoutput"
    );
    let operation = tool.rsplit("__").next().unwrap_or(&tool);
    let destructive = [
        "remove",
        "delete",
        "drop",
        "format",
        "publish",
        "deploy",
        "send",
        "push",
        "execute",
        "run_script",
    ]
    .iter()
    .any(|word| operation.contains(word));
    let unsafe_method = input
        .get("method")
        .and_then(|v| v.as_str())
        .is_some_and(|method| !matches!(method.to_ascii_uppercase().as_str(), "GET" | "HEAD"));
    let risky_command = matches!(tool.as_str(), "bash" | "powershell" | "shell")
        && [
            "remove-item",
            "rm ",
            "del ",
            "format ",
            "git push",
            "git reset --hard",
            "python",
            "node ",
            "invoke-expression",
            "start-process",
            "chmod",
            "sudo",
            "reg delete",
        ]
        .iter()
        .any(|pattern| command.to_ascii_lowercase().contains(pattern));
    if risky_shell
        || risky_command
        || destructive
        || unsafe_method
        || (!known
            && !["get_", "list_", "search_", "check_", "read_"]
                .iter()
                .any(|prefix| operation.starts_with(prefix)))
    {
        PermissionBehavior::Ask
    } else {
        PermissionBehavior::Allow
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn engine_read_only_allowlist_never_prompts_under_any_preset() {
        let workspace = Path::new("D:/ws");
        let input = serde_json::json!({});
        for preset in ["ask_external", "risk_only"] {
            for tool in poem_protocol::permission::READ_ONLY_TOOL_NAMES {
                // ask_external 的定义就是“联网时询问”：WebSearch 是联网，仍然要问；
                // WebFetch 有独立的主机授权闸门，在该档位直接放行。
                if *tool == "WebSearch" && preset == "ask_external" {
                    assert_eq!(
                        preset_behavior(preset, tool, &input, workspace),
                        PermissionBehavior::Ask
                    );
                    continue;
                }
                assert_eq!(
                    preset_behavior(preset, tool, &input, workspace),
                    PermissionBehavior::Allow,
                    "{tool} is on the read-only allowlist and must not prompt under {preset}"
                );
            }
        }
        // 白名单不削弱外部路径/联网/写操作的审批。
        assert_eq!(
            preset_behavior(
                "ask_external",
                "Read",
                &serde_json::json!({"file_path":"D:/outside/secret.txt"}),
                workspace
            ),
            PermissionBehavior::Ask
        );
        assert_eq!(
            preset_behavior(
                "risk_only",
                "Bash",
                &serde_json::json!({"command":"rm -rf x"}),
                workspace
            ),
            PermissionBehavior::Ask
        );
    }

    #[test]
    fn full_access_aliases_do_not_include_dont_ask() {
        let sandbox = serde_json::json!({"permissionPreset":"full_access"});
        for mode in ["allow", "allow-all", "bypassPermissions", "bypass", "yolo"] {
            assert!(has_full_access(mode, None));
            assert_eq!(effective_preset_name(mode, None), Some("full_access"));
        }
        assert!(!has_full_access("dontAsk", Some(&sandbox)));
        assert_eq!(
            effective_preset_name("dontAsk", Some(&sandbox)),
            Some("dont_ask")
        );
        assert_eq!(
            preset_behavior("dont_ask", "Write", &serde_json::json!({}), Path::new(".")),
            PermissionBehavior::Deny
        );
    }
    #[test]
    fn dont_ask_allows_read_only_tools_and_denies_writes_and_exec() {
        let workspace = Path::new(".");
        let input = serde_json::json!({});
        for tool in ["Read", "Grep", "Glob"] {
            assert_eq!(
                preset_behavior("dont_ask", tool, &input, workspace),
                PermissionBehavior::Allow,
                "{tool} should be allowed under dont_ask"
            );
        }
        for tool in ["Write", "Edit", "Bash", "PowerShell"] {
            assert_eq!(
                preset_behavior("dont_ask", tool, &input, workspace),
                PermissionBehavior::Deny,
                "{tool} should be denied under dont_ask"
            );
        }
    }
    #[test]
    fn presets_distinguish_external_network_and_risk() {
        let workspace = std::env::temp_dir().join("preset-workspace");
        let external =
            serde_json::json!({"file_path": std::env::temp_dir().join("other/file.txt")});
        assert_eq!(
            preset_behavior("ask_external", "Write", &external, &workspace),
            PermissionBehavior::Ask
        );
        assert_eq!(
            preset_behavior("risk_only", "Write", &external, &workspace),
            PermissionBehavior::Allow
        );
        assert_eq!(
            preset_behavior(
                "ask_external",
                "WebSearch",
                &serde_json::json!({"url":"https://example.com"}),
                &workspace
            ),
            PermissionBehavior::Ask
        );
        assert_eq!(
            preset_behavior(
                "risk_only",
                "delete_project",
                &serde_json::json!({}),
                &workspace
            ),
            PermissionBehavior::Ask
        );
        assert_eq!(
            preset_behavior("full_access", "delete_project", &external, &workspace),
            PermissionBehavior::Allow
        );
    }
}
