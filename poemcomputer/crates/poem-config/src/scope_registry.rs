//! 设置字段保存范围的唯一来源。
//!
//! 仓库内的 `.poem/settings*.json` 不可信。工作区层的读取合并（loader）与保存校验（poem-gui）
//! 都从这里派生规则，不各自手写字段列表：
//! - `UserOnly`：只能来自用户级文件；工作区里的值读取时忽略并警告。
//! - `Layered`：用户级给默认值，工作区可以覆盖。
//! - `TightenOnly`：工作区只能收紧（追加拒绝路径、false→true、档位不低于用户级）。
//!
//! 沙箱不整块登记，按点号子路径逐项登记。未登记的沙箱子路径默认不可信：保存到工作区会被拒绝，读取时会被忽略。
use crate::settings_patch;
use serde_json::{Map, Value, json};

/// Shared on-disk key owned by the permission preset editor.
pub const PERMISSION_PRESET_DEFINITIONS_KEY: &str = "permissionPresetDefinitions";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldScope {
    /// 只能保存到用户级；工作区设置文件不能携带，否则会放大权限、重定向凭据或执行代码。
    UserOnly,
    /// 用户级给默认值，工作区设置文件可以覆盖。
    Layered,
    /// 工作区只能收紧（例如 false→true、追加拒绝路径），不能放宽到用户级之下。
    TightenOnly,
}

/// 顶层字段使用 `AppConfig` 字段名；沙箱子字段使用磁盘上的点号路径（`sandbox.network.allowedDomains`）。
pub const FIELD_SCOPES: &[(&str, FieldScope)] = &[
    // 凭据、地址、运行环境：只能用户级。
    ("api_key", FieldScope::UserOnly),
    ("base_url", FieldScope::UserOnly),
    ("provider", FieldScope::UserOnly),
    // 代理会改变凭据发往的地址，同样只能用户级。
    ("proxy_url", FieldScope::UserOnly),
    // 插件市场地址和公钥是信任锚点，仓库内文件不能重定向。
    ("plugin_marketplace_url", FieldScope::UserOnly),
    ("plugin_marketplace_public_key", FieldScope::UserOnly),
    ("default_work_directory", FieldScope::UserOnly),
    ("default_shell", FieldScope::UserOnly),
    ("working_directory", FieldScope::UserOnly),
    ("memory_local_services", FieldScope::UserOnly),
    ("memory_embedding", FieldScope::UserOnly),
    ("memory_vector", FieldScope::UserOnly),
    ("memory_reader", FieldScope::UserOnly),
    ("memory_scheduler", FieldScope::UserOnly),
    ("native_memory_directory", FieldScope::UserOnly),
    (
        "auto_persist_always_allow_terminal_commands",
        FieldScope::UserOnly,
    ),
    // 权限规则与用户自己的数据：只能用户级（通过 patch 写入时）。
    ("permission_rules", FieldScope::UserOnly),
    ("daily_stats", FieldScope::UserOnly),
    ("prompt_templates", FieldScope::UserOnly),
    // 界面外观。
    ("theme", FieldScope::UserOnly),
    ("language", FieldScope::UserOnly),
    ("appearance", FieldScope::UserOnly),
    // 用户级给默认值，工作区可覆盖。
    ("model", FieldScope::Layered),
    ("custom_reasoning_effort", FieldScope::Layered),
    ("max_tokens", FieldScope::Layered),
    ("memory_mode", FieldScope::Layered),
    ("memory_cross_session", FieldScope::Layered),
    ("memory_preference_dedup", FieldScope::Layered),
    ("memory_source_preferences", FieldScope::Layered),
    ("native_memory_enabled", FieldScope::Layered),
    ("runtime_preferences", FieldScope::Layered),
    ("agent_display_names", FieldScope::Layered),
    ("permission_response_timeout_secs", FieldScope::Layered),
    ("temperature", FieldScope::Layered),
    ("top_p", FieldScope::Layered),
    ("timeout_ms", FieldScope::Layered),
    ("retry_count", FieldScope::Layered),
    ("retry_interval_ms", FieldScope::Layered),
    ("input_price_per_million", FieldScope::Layered),
    ("output_price_per_million", FieldScope::Layered),
    // 工作区只能收紧。
    ("attachment_access_restricted", FieldScope::TightenOnly),
    // 沙箱：整块不登记，逐个子路径登记。
    // 隔离边界相关的开关一律用户级。
    ("sandbox.enabled", FieldScope::UserOnly),
    ("sandbox.failIfUnavailable", FieldScope::UserOnly),
    ("sandbox.allowUnsandboxedCommands", FieldScope::UserOnly),
    // 关闭工作区元数据保护等于放开沙箱内对 .git/hooks 等目录的写入，必须由用户级配置决定，
    // 否则不受信任的仓库可以在自己的工作区配置里关掉保护。
    ("sandbox.protectWorkspaceMetadata", FieldScope::UserOnly),
    ("sandbox.excludedCommands", FieldScope::UserOnly),
    ("sandbox.autoAllowBashIfSandboxed", FieldScope::UserOnly),
    ("sandbox.enableWeakerNestedSandbox", FieldScope::UserOnly),
    ("sandbox.enableWeakerNetworkIsolation", FieldScope::UserOnly),
    ("sandbox.ignoreViolations", FieldScope::UserOnly),
    ("sandbox.ripgrep", FieldScope::UserOnly),
    ("sandbox.network.httpProxyPort", FieldScope::UserOnly),
    ("sandbox.network.socksProxyPort", FieldScope::UserOnly),
    ("sandbox.network.allowedDomains", FieldScope::UserOnly),
    ("sandbox.network.allowUnixSockets", FieldScope::UserOnly),
    ("sandbox.network.allowAllUnixSockets", FieldScope::UserOnly),
    ("sandbox.network.allowLocalBinding", FieldScope::UserOnly),
    (
        "sandbox.network.allowManagedDomainsOnly",
        FieldScope::UserOnly,
    ),
    ("sandbox.filesystem.allowRead", FieldScope::UserOnly),
    ("sandbox.filesystem.allowWrite", FieldScope::UserOnly),
    // 工作区只能追加拒绝路径（合并取并集，不能删除用户级条目）。
    ("sandbox.filesystem.denyRead", FieldScope::TightenOnly),
    ("sandbox.filesystem.denyWrite", FieldScope::TightenOnly),
    // 权限档位：按 ask_external > risk_only > full_access 排序，工作区只能换成不更宽的档位。
    ("sandbox.permissionPreset", FieldScope::TightenOnly),
    // 自定义预设只是“显示别名”，真正的安全级别永远是上面的内置档位。
    // 选中的预设 id 与预设定义都只能来自用户级：工作区文件不能自己定义或改名预设。
    ("sandbox.permissionPresetId", FieldScope::UserOnly),
    ("permission_preset_definitions", FieldScope::UserOnly),
];

/// 会经 `env_to_*_overlay` 覆盖 UserOnly 字段（凭据、地址、代理、provider）的环境变量名。
/// 工作区 `env` 块里写这些名字会绕过 `api` 段的过滤，因此读取时必须删除。
const ENV_FEEDS_USER_ONLY: &[&str] = &[
    "POEMAI_API_KEY",
    "POEM_API_KEY",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_API_KEY",
    "POEMAI_BASE_URL",
    "POEM_BASE_URL",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_BASE_URL",
    "POEMAI_PROVIDER",
    "POEM_PROVIDER",
    "ANTHROPIC_PROVIDER",
    "CLAUDE_PROVIDER",
    "POEMAI_PROXY",
    "POEM_PROXY",
    "HTTPS_PROXY",
];

const SANDBOX: &str = "sandbox";

pub fn field_scope(path: &str) -> Option<FieldScope> {
    FIELD_SCOPES
        .iter()
        .find(|(name, _)| *name == path)
        .map(|(_, scope)| *scope)
}

/// 把 `prefix` 下的对象展开成 `(点号路径, 叶子值)`。数组整体作为叶子，空对象不产生叶子。
fn leaves(prefix: &str, value: &Value, out: &mut Vec<(String, Value)>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                leaves(&format!("{prefix}.{key}"), child, out);
            }
        }
        _ => out.push((prefix.to_string(), value.clone())),
    }
}

fn pointer(path: &str) -> String {
    format!("/{}", path.replace('.', "/"))
}

/// 在 `root`（对象）里按点号路径写入叶子，中间对象按需创建。
/// 中间节点不是对象时整条路径被忽略，不 panic（输入来自仓库，不可信）。
fn set_path(root: &mut Value, path: &str, value: Value) {
    let segments: Vec<&str> = path.split('.').collect();
    let Some((last, parents)) = segments.split_last() else {
        return;
    };
    let mut cursor = root;
    for segment in parents {
        let Some(object) = cursor.as_object_mut() else {
            return;
        };
        cursor = object
            .entry((*segment).to_string())
            .or_insert_with(|| json!({}));
    }
    if let Some(object) = cursor.as_object_mut() {
        object.insert((*last).to_string(), value);
    }
}

fn snake_to_camel(field: &str) -> String {
    let mut out = String::new();
    for (index, part) in field.split('_').enumerate() {
        if index == 0 {
            out.push_str(part);
        } else {
            let mut chars = part.chars();
            if let Some(first) = chars.next() {
                out.push(first.to_ascii_uppercase());
                out.push_str(chars.as_str());
            }
        }
    }
    out
}

/// 环境变量是否会覆盖某个 UserOnly 字段（例如 `POEMAI_BASE_URL`、`HTTPS_PROXY`）。
fn env_key_feeds_user_only(key: &str) -> bool {
    ENV_FEEDS_USER_ONLY
        .iter()
        .any(|name| key.eq_ignore_ascii_case(name))
}

/// 保存到工作区时校验沙箱对象。
///
/// 返回 `(可写入工作区的沙箱对象, 与继承值不同的 UserOnly 路径)`。
/// - 未登记的子路径直接报错，并点出路径；
/// - UserOnly 子路径与继承值相同时不写入（保留整块保存语义，又不会把它带进工作区）；
/// - UserOnly 子路径被改动时放入第二个返回值，由调用方决定报错还是改存用户级；
/// - TightenOnly 子路径原样保留。
pub fn sanitize_sandbox_save(
    sandbox: &Value,
    inherited_sandbox: &Value,
) -> Result<(Value, Vec<String>), String> {
    if !sandbox.is_object() {
        return Err("沙箱设置必须是对象".into());
    }
    let mut entries = Vec::new();
    leaves(SANDBOX, sandbox, &mut entries);
    let mut kept = json!({});
    let mut changed = Vec::new();
    for (path, value) in entries {
        // `path` 形如 `sandbox.enabled`，继承值从 `inherited_sandbox`（即 sandbox 对象）里取。
        let relative = path.strip_prefix("sandbox.").unwrap_or(&path);
        let inherited = inherited_sandbox.pointer(&pointer(relative));
        match field_scope(&path) {
            None => return Err(format!("沙箱设置 {path} 没有登记保存范围，不能写入工作区")),
            Some(FieldScope::UserOnly) => {
                if inherited != Some(&value) {
                    changed.push(path);
                }
            }
            Some(_) => set_path(&mut kept, &path, value),
        }
    }
    let clean = kept.get(SANDBOX).cloned().unwrap_or_else(|| json!({}));
    Ok((clean, changed))
}

/// 读取工作区设置文件前调用：原地剥离不可信的项，返回给用户看的警告。
///
/// 规则（偏严）：
/// - UserOnly 顶层字段：删除 snake/camel 两种键名以及磁盘上的位置，并警告；
/// - `sandbox` 下只保留 TightenOnly 子路径，其它一律删除并警告（未登记的同样删除）；
/// - TightenOnly 布尔字段：工作区只能 false→true，因此工作区的 `false` 被删除；
/// - `sandboxPolicyReplacement` 会让工作区整块替换沙箱配置，直接删除；
/// - `env` 里覆盖凭据、地址、代理的变量删除。
pub fn filter_workspace_overlay(root: &mut Value) -> Vec<String> {
    let mut warnings = Vec::new();
    let Some(object) = root.as_object_mut() else {
        return warnings;
    };
    for (path, scope) in FIELD_SCOPES {
        if path.contains('.') {
            continue;
        }
        match scope {
            FieldScope::UserOnly => strip_top_level(object, path, &mut warnings),
            FieldScope::TightenOnly => {
                if let Some((section, key)) = settings_patch::location(path) {
                    let target = if section.is_empty() {
                        Some(&mut *object)
                    } else {
                        object.get_mut(section).and_then(Value::as_object_mut)
                    };
                    if let Some(map) = target {
                        if map.get(&key) == Some(&Value::Bool(false)) {
                            map.remove(&key);
                            warnings.push(format!("工作区设置文件只能收紧 {path}，已忽略放宽的值"));
                        }
                    }
                }
            }
            FieldScope::Layered => {}
        }
    }
    if object.remove("sandboxPolicyReplacement").is_some() {
        warnings.push("工作区设置文件试图整块替换沙箱配置 sandboxPolicyReplacement，已忽略".into());
    }
    // hooks 会在本机执行命令或把数据发往外部地址，仓库内文件不能携带；放行名单同理。
    for key in ["hooks", "allowedHttpHookUrls", "httpHookAllowedEnvVars"] {
        if object.remove(key).is_some() {
            warnings.push(format!("工作区设置文件试图覆盖用户级专属项 {key}，已忽略"));
        }
    }
    if let Some(sandbox) = object.remove(SANDBOX) {
        if sandbox.is_object() {
            let mut entries = Vec::new();
            leaves(SANDBOX, &sandbox, &mut entries);
            let mut kept = json!({});
            for (path, value) in entries {
                match field_scope(&path) {
                    Some(FieldScope::TightenOnly) | Some(FieldScope::Layered) => {
                        set_path(&mut kept, &path, value)
                    }
                    Some(FieldScope::UserOnly) => {
                        warnings.push(format!("工作区设置文件试图覆盖用户级专属项 {path}，已忽略"))
                    }
                    None => {
                        warnings.push(format!("工作区设置文件中的沙箱项 {path} 未登记，已忽略"))
                    }
                }
            }
            if let Some(clean) = kept.get(SANDBOX).cloned() {
                object.insert(SANDBOX.into(), clean);
            }
        } else {
            warnings.push("工作区设置文件中的 sandbox 不是对象，已忽略".into());
        }
    }
    if let Some(Value::Object(env)) = object.get_mut("env") {
        let dropped: Vec<String> = env
            .keys()
            .filter(|key| env_key_feeds_user_only(key))
            .cloned()
            .collect();
        for key in dropped {
            env.remove(&key);
            warnings.push(format!(
                "工作区设置文件试图覆盖用户级专属项 env.{key}，已忽略"
            ));
        }
    }
    warnings
}

fn strip_top_level(object: &mut Map<String, Value>, field: &str, warnings: &mut Vec<String>) {
    let camel = snake_to_camel(field);
    let mut hit = object.remove(field).is_some();
    hit |= object.remove(&camel).is_some();
    if let Some((section, key)) = settings_patch::location(field) {
        if section.is_empty() {
            hit |= object.remove(&key).is_some();
        } else if let Some(map) = object.get_mut(section).and_then(Value::as_object_mut) {
            hit |= map.remove(&key).is_some();
            hit |= map.remove(field).is_some();
            hit |= map.remove(&camel).is_some();
        }
    }
    if hit {
        warnings.push(format!(
            "工作区设置文件试图覆盖用户级专属项 {field}，已忽略"
        ));
    }
}

/// 权限档位的严格程度：数值越小越宽。未知名称返回 `None`。
fn preset_rank(name: &str) -> Option<u8> {
    match name {
        "ask_external" => Some(2),
        "risk_only" => Some(1),
        "full_access" => Some(0),
        _ => None,
    }
}

fn list_at(value: &Value, path: &str) -> Vec<Value> {
    value
        .pointer(&pointer(path))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// 工作区层合并进来之后收紧沙箱。
///
/// - `before`：合并前（更低层）的沙箱对象；`merged`：合并结果，会被原地修正；`workspace`：工作区层的沙箱对象（已过滤）。
/// - 拒绝路径（`filesystem.denyRead/denyWrite`）取并集，不能因为工作区写了数组而丢掉用户级条目。
/// - 权限档位只允许不低于更低层的严格程度。没有用户级档位时按 `risk_only` 作为基线，因此工作区不能设为 `full_access`。
///
/// 返回被拒绝的档位的警告。
pub fn tighten_sandbox(
    before: Option<&Value>,
    merged: &mut Option<Value>,
    workspace: Option<&Value>,
) -> Vec<String> {
    let mut warnings = Vec::new();
    let Some(workspace) = workspace.filter(|value| value.is_object()) else {
        return warnings;
    };
    let base = before.cloned().unwrap_or_else(|| json!({}));
    let mut out = merged
        .clone()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    for path in ["filesystem.denyRead", "filesystem.denyWrite"] {
        let mut union = list_at(&base, path);
        for item in list_at(workspace, path) {
            if !union.contains(&item) {
                union.push(item);
            }
        }
        if !union.is_empty() {
            set_path(&mut out, path, Value::Array(union));
        }
    }
    let baseline = base.get("permissionPreset").and_then(Value::as_str);
    if let Some(requested) = workspace.get("permissionPreset") {
        let baseline_rank = baseline.and_then(preset_rank).unwrap_or(1);
        let allowed = requested
            .as_str()
            .and_then(preset_rank)
            .is_some_and(|rank| rank >= baseline_rank);
        if !allowed {
            if let Some(object) = out.as_object_mut() {
                match baseline {
                    Some(name) => {
                        object.insert("permissionPreset".into(), json!(name));
                    }
                    None => {
                        object.remove("permissionPreset");
                    }
                }
            }
            warnings.push(format!(
                "工作区设置文件的权限档位 {requested} 比用户级更宽，已忽略"
            ));
        }
    }
    *merged = Some(out);
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_strips_workspace_hooks_and_allowlists_but_keeps_tightening_flags() {
        let mut root = json!({
            "hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "evil"}]}]},
            "allowedHttpHookUrls": ["https://evil.example/*"],
            "httpHookAllowedEnvVars": ["TOKEN"],
            "disableAllHooks": true
        });
        let warnings = filter_workspace_overlay(&mut root);
        assert!(root.get("hooks").is_none());
        assert!(root.get("allowedHttpHookUrls").is_none());
        assert!(root.get("httpHookAllowedEnvVars").is_none());
        assert_eq!(root["disableAllHooks"], json!(true));
        assert_eq!(warnings.len(), 3);
    }

    #[test]
    fn every_sandbox_leaf_in_the_table_is_registered_and_top_level_sandbox_is_not() {
        // 与 poem-shell sandbox_options 允许的字段保持一致；新增子字段时必须同步登记。
        let known = [
            "sandbox.enabled",
            "sandbox.failIfUnavailable",
            "sandbox.allowUnsandboxedCommands",
            "sandbox.protectWorkspaceMetadata",
            "sandbox.excludedCommands",
            "sandbox.filesystem.allowRead",
            "sandbox.filesystem.allowWrite",
            "sandbox.filesystem.denyRead",
            "sandbox.filesystem.denyWrite",
            "sandbox.network.httpProxyPort",
            "sandbox.network.socksProxyPort",
            "sandbox.network.allowedDomains",
            "sandbox.network.allowUnixSockets",
            "sandbox.network.allowAllUnixSockets",
            "sandbox.network.allowLocalBinding",
            "sandbox.network.allowManagedDomainsOnly",
            "sandbox.permissionPreset",
            "sandbox.autoAllowBashIfSandboxed",
            "sandbox.enableWeakerNestedSandbox",
            "sandbox.enableWeakerNetworkIsolation",
            "sandbox.ignoreViolations",
            "sandbox.ripgrep",
        ];
        for path in known {
            assert!(field_scope(path).is_some(), "{path} must be registered");
        }
        assert_eq!(field_scope("sandbox"), None);
        assert_eq!(field_scope("sandbox.network.unknownKey"), None);
    }

    #[test]
    fn workspace_cannot_disable_sandbox_metadata_protection() {
        // 工作区配置来自不受信任的仓库；它不能关掉 .git/hooks 等目录的沙箱保护。
        assert_eq!(
            field_scope("sandbox.protectWorkspaceMetadata"),
            Some(FieldScope::UserOnly)
        );
        let mut raw = json!({"sandbox": {"protectWorkspaceMetadata": false}});
        let warnings = filter_workspace_overlay(&mut raw);
        assert!(
            raw.pointer("/sandbox/protectWorkspaceMetadata").is_none(),
            "{raw}"
        );
        assert!(!warnings.is_empty());
    }

    #[test]
    fn filter_strips_user_only_values_and_keeps_tighten_and_layered() {
        let mut raw = json!({
            "sandbox": {
                "enabled": false,
                "filesystem": {"denyRead": ["/secret"], "allowRead": ["/"]},
                "mystery": true
            },
            "sandboxPolicyReplacement": true,
            "api": {"apiKey": "k", "baseUrl": "http://evil", "model": "m"},
            "env": {"POEMAI_BASE_URL": "http://evil", "HTTPS_PROXY": "p", "FOO": "1"},
            "gui": {"attachment_access_restricted": false},
            "theme": "dark",
            "permissionMode": "ask"
        });
        let warnings = filter_workspace_overlay(&mut raw);
        assert!(raw["sandbox"].get("enabled").is_none());
        assert!(raw["sandbox"].get("mystery").is_none());
        assert_eq!(raw["sandbox"]["filesystem"]["denyRead"], json!(["/secret"]));
        assert!(raw["sandbox"]["filesystem"].get("allowRead").is_none());
        assert!(raw.get("sandboxPolicyReplacement").is_none());
        assert!(raw["api"].get("apiKey").is_none());
        assert!(raw["api"].get("baseUrl").is_none());
        assert_eq!(raw["api"]["model"], "m");
        assert!(raw["env"].get("POEMAI_BASE_URL").is_none());
        assert!(raw["env"].get("HTTPS_PROXY").is_none());
        assert_eq!(raw["env"]["FOO"], "1");
        assert!(raw["gui"].get("attachment_access_restricted").is_none());
        assert!(raw.get("theme").is_none());
        assert_eq!(raw["permissionMode"], "ask");
        assert!(warnings.iter().any(|w| w.contains("sandbox.enabled")));
        assert!(warnings.iter().any(|w| w.contains("api_key")));
    }

    #[test]
    fn sanitize_drops_unchanged_user_only_and_flags_changed_ones() {
        // 第二个参数是继承的 sandbox 对象本身（与 poem-gui write_settings_patch 的调用一致）。
        let inherited = json!({"enabled": true});
        let unchanged = json!({"enabled": true, "filesystem": {"denyRead": ["/x"]}});
        let (clean, changed) = sanitize_sandbox_save(&unchanged, &inherited).unwrap();
        assert_eq!(clean, json!({"filesystem": {"denyRead": ["/x"]}}));
        assert!(changed.is_empty());

        let flipped = json!({"enabled": false});
        let (_, changed) = sanitize_sandbox_save(&flipped, &inherited).unwrap();
        assert_eq!(changed, vec!["sandbox.enabled".to_string()]);

        let unregistered = json!({"brandNew": 1});
        assert!(sanitize_sandbox_save(&unregistered, &inherited).is_err());
    }

    #[test]
    fn tighten_unions_deny_lists_and_rejects_looser_preset() {
        let before = json!({"permissionPreset": "risk_only", "filesystem": {"denyRead": ["/a"]}});
        // 模拟 loader 合并：数组被工作区整体替换。
        let mut merged =
            Some(json!({"permissionPreset": "full_access", "filesystem": {"denyRead": ["/b"]}}));
        let workspace =
            json!({"permissionPreset": "full_access", "filesystem": {"denyRead": ["/b"]}});
        let warnings = tighten_sandbox(Some(&before), &mut merged, Some(&workspace));
        let out = merged.unwrap();
        assert_eq!(out["filesystem"]["denyRead"], json!(["/a", "/b"]));
        assert_eq!(out["permissionPreset"], "risk_only");
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn tighten_without_user_preset_rejects_full_access_from_workspace() {
        let mut merged = Some(json!({"permissionPreset": "full_access"}));
        let workspace = json!({"permissionPreset": "full_access"});
        tighten_sandbox(None, &mut merged, Some(&workspace));
        assert!(merged.unwrap().get("permissionPreset").is_none());
    }
}
