//! Editable settings are explicit field patches, never runtime projections.
use serde_json::{Value, json};

pub const FIELDS: &[&str] = &[
    "api_key",
    "base_url",
    "provider",
    "model",
    "theme",
    "language",
    "max_tokens",
    "temperature",
    "top_p",
    "timeout_ms",
    "retry_count",
    "retry_interval_ms",
    "proxy_url",
    "input_price_per_million",
    "output_price_per_million",
    "working_directory",
    "default_work_directory",
    "appearance",
    "attachment_access_restricted",
    "auto_persist_always_allow_terminal_commands",
    "agent_display_names",
    "sandbox",
    "permission_response_timeout_secs",
    "memory_mode",
    "memory_local_services",
    "memory_preference_dedup",
    "memory_source_preferences",
    "memory_cross_session",
    "memory_scheduler",
    "memory_reader",
    "memory_embedding",
    "memory_vector",
    "native_memory_enabled",
    "native_memory_directory",
    "runtime_preferences",
    "default_shell",
    "custom_reasoning_effort",
    "plugin_marketplace_url",
    "plugin_marketplace_public_key",
];

/// Extract only fields actually present in a raw overlay. Missing fields do
/// not reset inherited values, and no execution policy is applied here.
pub fn extract(root: &Value) -> Value {
    let mut updates = serde_json::Map::new();
    for field in FIELDS {
        let (section, key) = location(field).unwrap();
        let parent = if section.is_empty() {
            root
        } else {
            &root[section]
        };
        let camel = match *field {
            "api_key" => "apiKey",
            "base_url" => "baseUrl",
            "max_tokens" => "maxTokens",
            "top_p" => "topP",
            "timeout_ms" => "timeout",
            "retry_count" => "retry",
            "retry_interval_ms" => "retryIntervalMs",
            "proxy_url" => "proxy",
            "working_directory" => "workingDirectory",
            _ => field,
        };
        if let Some(value) = parent.get(&key).or_else(|| {
            if section == "api" {
                parent
                    .get(camel)
                    .or_else(|| root.get(*field))
                    .or_else(|| root.get(camel))
            } else {
                parent.get(camel).or_else(|| {
                    if section.is_empty() {
                        root.get(*field)
                    } else {
                        None
                    }
                })
            }
        }) {
            updates.insert((*field).into(), value.clone());
        }
    }
    Value::Object(updates)
}

pub fn merge_overlay(target: &mut Value, root: &Value) {
    let patch = extract(root);
    merge(target, &patch);
    if root
        .get("sandboxPolicyReplacement")
        .and_then(Value::as_bool)
        == Some(true)
    {
        if let Some(sandbox) = patch.get("sandbox") {
            target["sandbox"] = sandbox.clone();
        }
    }
}

pub fn merge(target: &mut Value, patch: &Value) {
    if let (Some(target), Some(patch)) = (target.as_object_mut(), patch.as_object()) {
        for (key, value) in patch {
            merge(target.entry(key.clone()).or_insert(Value::Null), value);
        }
    } else {
        *target = patch.clone();
    }
}

/// 沙箱专用合并：对象逐层合并，数组与标量整体替换，`null` 删除该键。
/// 补丁不是对象时（或原值不是对象）直接以补丁为准，保持旧的整块替换行为。
fn merge_sandbox(base: &Value, patch: &Value) -> Value {
    let Some(patch_map) = patch.as_object() else {
        return patch.clone();
    };
    let mut out = base.as_object().cloned().unwrap_or_default();
    for (key, value) in patch_map {
        if value.is_null() {
            out.remove(key);
        } else if value.is_object() {
            let existing = out.get(key).cloned().unwrap_or_else(|| json!({}));
            out.insert(key.clone(), merge_sandbox(&existing, value));
        } else {
            out.insert(key.clone(), value.clone());
        }
    }
    Value::Object(out)
}

pub(crate) fn location(field: &str) -> Option<(&'static str, String)> {
    let root = match field {
        "memory_mode" => "memoryMode",
        "memory_local_services" => "memoryLocalServices",
        "memory_preference_dedup" => "memoryPreferenceDedup",
        "memory_source_preferences" => "memorySourcePreferences",
        "memory_cross_session" => "memoryCrossSession",
        "memory_scheduler" => "memoryScheduler",
        "memory_reader" => "memoryReader",
        "memory_embedding" => "memoryEmbedding",
        "memory_vector" => "memoryVector",
        "native_memory_enabled" => "autoMemoryEnabled",
        "native_memory_directory" => "autoMemoryDirectory",
        "runtime_preferences" => "runtimePreferences",
        "default_shell" => "defaultShell",
        "custom_reasoning_effort" => "customReasoningEffort",
        "plugin_marketplace_url" => "pluginMarketplaceUrl",
        "plugin_marketplace_public_key" => "pluginMarketplacePublicKey",
        "theme" => "theme",
        "language" => "language",
        "sandbox" => "sandbox",
        "permission_preset_definitions" => crate::scope_registry::PERMISSION_PRESET_DEFINITIONS_KEY,
        "api_key"
        | "base_url"
        | "provider"
        | "model"
        | "max_tokens"
        | "temperature"
        | "top_p"
        | "timeout_ms"
        | "retry_count"
        | "retry_interval_ms"
        | "proxy_url"
        | "input_price_per_million"
        | "output_price_per_million" => return Some(("api", field.into())),
        "working_directory"
        | "default_work_directory"
        | "appearance"
        | "attachment_access_restricted"
        | "auto_persist_always_allow_terminal_commands"
        | "agent_display_names" => return Some(("gui", field.into())),
        "permission_response_timeout_secs" => {
            return Some(("permissions", "response_timeout_secs".into()));
        }
        _ => return None,
    };
    Some(("", root.into()))
}

/// Atomic caller supplies the current file object. Unmentioned fields, policy
/// arrays, credentials and settings owned by other domains remain untouched.
pub fn apply(root: &mut Value, updates: &Value) -> Result<(), String> {
    apply_with_base(root, updates, &json!({}))
}

/// Validate against inherited settings, but persist only explicit target leaves.
pub fn apply_with_base(root: &mut Value, updates: &Value, inherited: &Value) -> Result<(), String> {
    let mut effective = inherited.clone();
    merge_overlay(&mut effective, root);
    let fields = updates
        .as_object()
        .ok_or("settings updates must be an object")?;
    let mut candidate = root.clone();
    if !candidate.is_object() {
        return Err("settings root must be an object".into());
    }
    for (field, patch) in fields {
        let (section, key) = location(field)
            .ok_or_else(|| format!("setting is not editable through this endpoint: {field}"))?;
        let parent = if section.is_empty() {
            &mut candidate
        } else {
            if candidate.get(section).is_none() {
                candidate[section] = json!({});
            }
            &mut candidate[section]
        };
        if !parent.is_object() {
            return Err(format!("{section} settings must be an object"));
        }
        let mut value = parent.get(&key).cloned().unwrap_or(Value::Null);
        if field == "sandbox" {
            // 深度合并：补丁里没出现的子键保留（前端会把 UserOnly 子项与其余子项分开保存），
            // `null` 表示删除该子键，数组整体替换。
            value = merge_sandbox(&value, patch);
        } else {
            merge(&mut value, patch);
        }
        if field == "plugin_marketplace_url" {
            if !value.is_null() && !value.is_string() {
                return Err("marketplace URL must be a string".into());
            }
            value = normalize_marketplace_url(value.as_str())?
                .map(Value::String)
                .unwrap_or(Value::Null);
        }
        let mut validated = effective.get(field).cloned().unwrap_or(Value::Null);
        if field == "sandbox" {
            validated = value.clone();
        } else {
            merge(&mut validated, &value);
        }
        validate(field, &validated)?;
        effective[field] = validated;
        parent[&key] = value.clone();
        if section == "api" {
            crate::commands::sync_api_field_aliases(
                candidate.as_object_mut().unwrap(),
                field,
                value.clone(),
            );
            // Null means explicitly clear; config reset uses removal to inherit.
            if value.is_null() {
                candidate["api"][&key] = Value::Null;
            }
            if field == "provider" {
                // The GUI uses provider as its protocol selector and does not
                // expose api.format. Replace the old wire format in the same
                // patch, or an earlier Anthropic selection can keep routing a
                // Responses profile to /v1/messages after reload.
                let provider = value
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase();
                let format = match provider.as_str() {
                    "responses" | "openai-responses" | "openai_responses" => "responses",
                    "anthropic" | "claude" | "messages" | "anthropic_messages" => "anthropic",
                    "openai"
                    | "chat"
                    | "openai-chat"
                    | "openai_chat"
                    | "chatgpt"
                    | "completions"
                    | "chat-completions"
                    | "openai_chat_completions" => "openai",
                    _ => "auto",
                };
                crate::commands::sync_api_field_aliases(
                    candidate.as_object_mut().unwrap(),
                    "format",
                    json!(format),
                );
            }
        }
    }
    if fields.contains_key("sandbox") {
        candidate["sandboxPolicyReplacement"] = Value::Bool(true);
    }
    *root = candidate;
    Ok(())
}

/// Persistence and request construction share the same URL acceptance rules.
pub fn normalize_marketplace_url(value: Option<&str>) -> Result<Option<String>, String> {
    let Some(text) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let parsed = url::Url::parse(text).map_err(|_| "invalid marketplace URL")?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("marketplace URL must use http or https".into());
    }
    if parsed.scheme() == "http"
        && !parsed
            .host_str()
            .is_some_and(|host| matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]"))
    {
        return Err(
            "plugin marketplace URL must use HTTPS except for localhost development".into(),
        );
    }
    Ok(Some(text.trim_end_matches('/').to_string()))
}

fn validate(field: &str, value: &Value) -> Result<(), String> {
    let invalid = || format!("invalid setting: {field}");
    match field {
        "memory_mode" if !matches!(value.as_str(), Some("native" | "memos")) => {
            return Err(invalid());
        }
        "memory_local_services" => {
            crate::memos_local_services::MemosLocalServicesSettings::parse(Some(value))?;
        }
        "runtime_preferences" => crate::runtime_preferences::validate(value)?,
        "memory_scheduler" if !value.is_null() => {
            crate::memory_scheduler::MemorySchedulerSettings::parse(value)?;
        }
        "memory_embedding" if !value.is_null() => {
            crate::memory_embedding::parse(value)?;
        }
        "memory_vector" if !value.is_null() => {
            crate::memory_vector::parse(value)?;
        }
        "memory_reader" if !value.is_null() => {
            crate::memos_reader_config::MemReaderConfigFactory::parse(
                value,
                &std::env::vars().collect(),
            )?;
        }
        "memory_cross_session"
        | "memory_preference_dedup"
        | "memory_source_preferences"
        | "native_memory_enabled"
        | "attachment_access_restricted"
        | "auto_persist_always_allow_terminal_commands"
            if !value.is_boolean() =>
        {
            return Err(invalid());
        }
        "appearance" | "agent_display_names" | "sandbox" if !value.is_object() => {
            return Err(invalid());
        }
        "max_tokens" | "timeout_ms" | "permission_response_timeout_secs"
            if !value.is_null() && value.as_u64().is_none_or(|value| value == 0) =>
        {
            return Err(invalid());
        }
        "retry_count" | "retry_interval_ms" if !value.is_null() && value.as_u64().is_none() => {
            return Err(invalid());
        }
        "temperature"
            if !value.is_null()
                && value
                    .as_f64()
                    .is_none_or(|value| !(0.0..=2.0).contains(&value)) =>
        {
            return Err(invalid());
        }
        "top_p"
            if !value.is_null()
                && value
                    .as_f64()
                    .is_none_or(|value| !(0.0..=1.0).contains(&value)) =>
        {
            return Err(invalid());
        }
        "input_price_per_million" | "output_price_per_million"
            if !value.is_null() && value.as_f64().is_none_or(|value| value < 0.0) =>
        {
            return Err(invalid());
        }
        "default_shell"
            if !value.is_null() && !matches!(value.as_str(), Some("bash" | "powershell")) =>
        {
            return Err(invalid());
        }
        "theme"
            if !matches!(
                value.as_str(),
                Some(
                    "dark"
                        | "light"
                        | "system"
                        | "auto"
                        | "dark-daltonized"
                        | "light-daltonized"
                        | "dark-ansi"
                        | "light-ansi"
                )
            ) =>
        {
            return Err(invalid());
        }
        "language" => {
            crate::schema::canonicalize_language(value.as_str().ok_or_else(invalid)?)
                .map_err(|error| error.to_string())?;
        }
        "native_memory_directory"
            if !value.is_null()
                && value
                    .as_str()
                    .is_none_or(|path| !std::path::Path::new(path).is_absolute()) =>
        {
            return Err(invalid());
        }
        "default_work_directory"
            if value
                .as_str()
                .is_none_or(|path| !std::path::Path::new(path).is_absolute()) =>
        {
            return Err(invalid());
        }
        "api_key" | "base_url" | "provider" | "model" | "working_directory"
            if !value.is_string() =>
        {
            return Err(invalid());
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_patch_replaces_stale_wire_format_and_survives_reload() {
        let mut root = json!({
            "api": {"provider":"anthropic", "format":"anthropic", "api_key":"fixture", "model":"custom-model"},
            "format":"anthropic", "permissions":{"deny":["Shell(rm *)"]},
        });
        for (provider, format) in [
            ("responses", "responses"),
            ("openai", "openai"),
            ("anthropic", "anthropic"),
            ("openai-responses", "responses"),
            ("custom-gateway", "auto"),
            ("auto", "auto"),
        ] {
            apply(&mut root, &json!({"provider":provider})).unwrap();
            let config = crate::loader::project_from_settings_overlay(&root).unwrap();
            assert_eq!(config.api.provider.as_deref(), Some(provider));
            assert_eq!(config.api.format, format);
            assert_eq!(root["api"]["format"], format);
            assert_eq!(root["format"], format);
            assert_eq!(config.api.api_key.as_deref(), Some("fixture"));
            assert_eq!(root["permissions"]["deny"], json!(["Shell(rm *)"]));
        }
    }

    #[test]
    fn model_only_patch_preserves_explicit_wire_format() {
        let mut root = json!({"api":{"provider":"custom-gateway", "format":"responses"}});
        apply(&mut root, &json!({"model":"another-custom-model"})).unwrap();
        let config = crate::loader::project_from_settings_overlay(&root).unwrap();
        assert_eq!(config.api.format, "responses");
        assert_eq!(config.api.model.as_deref(), Some("another-custom-model"));
    }

    #[test]
    fn reselecting_responses_repairs_an_empty_format_without_changing_credentials() {
        let mut root = json!({"language":"en-US", "api":{
            "provider":"responses", "format":"", "model":"gpt-6.1-sol",
            "api_key":"fixture", "base_url":"https://gateway.example/v1",
        }});
        apply(&mut root, &json!({"provider":"responses"})).unwrap();
        let config = crate::loader::project_from_settings_overlay(&root).unwrap();
        assert_eq!(config.api.format, "responses");
        assert_eq!(config.api.api_key.as_deref(), Some("fixture"));
        assert_eq!(
            config.api.base_url.as_deref(),
            Some("https://gateway.example/v1")
        );
        crate::validation::validate_runtime_config(&config).unwrap();
    }

    #[test]
    fn sandbox_patch_deep_merges_and_keeps_unmentioned_keys() {
        let mut root = json!({"sandbox":{"enabled":true,"permissionPreset":"ask_external",
            "filesystem":{"denyRead":["a"],"allowWrite":["w"]}}});
        apply(
            &mut root,
            &json!({"sandbox":{"filesystem":{"denyRead":["a","b"]}}}),
        )
        .unwrap();
        assert_eq!(root["sandbox"]["enabled"], true);
        assert_eq!(root["sandbox"]["permissionPreset"], "ask_external");
        assert_eq!(root["sandbox"]["filesystem"]["allowWrite"], json!(["w"]));
        assert_eq!(root["sandbox"]["filesystem"]["denyRead"], json!(["a", "b"]));
    }

    #[test]
    fn sandbox_patch_null_removes_only_that_key() {
        let mut root = json!({"sandbox":{"enabled":true,"permissionPreset":"risk_only"}});
        apply(&mut root, &json!({"sandbox":{"permissionPreset":null}})).unwrap();
        assert_eq!(root["sandbox"]["enabled"], true);
        assert!(root["sandbox"].get("permissionPreset").is_none());
    }

    #[test]
    fn settings_save_round_trip_uses_atomic_file_writer_and_rejects_invalid_edits() {
        let directory =
            std::env::temp_dir().join(format!("poem-settings-save-audit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("settings.local.json");
        let original = json!({"api":{"api_key":"fixture-only","model":"fixture"},"permissions":{"deny":["Bash(rm *)"]}});
        std::fs::write(&path, original.to_string()).unwrap();
        let edits = json!({
            "appearance":{"chatSize":19,"surfaces":{"dark":{"composer":{"transparent":true,"backgroundOpacity":0.3}}}},
            "language":"en-US",
            "runtime_preferences":{"memos_llm_roles":{"dream":"fixture-role-model"}},
            "memory_scheduler":{"activation_interval":17,"activation_capacity":20,"activation":{"backend":"local_activation","config":{}}}
        });
        let write = |patch: &Value| {
            crate::commands::mutate_json_config_atomic(&path, |root| {
                let mut candidate = Value::Object(root.clone());
                apply(&mut candidate, patch).map_err(|reason| {
                    crate::ConfigError::InvalidField {
                        field: "settings".into(),
                        reason,
                    }
                })?;
                *root = candidate.as_object().unwrap().clone();
                Ok(())
            })
        };
        write(&edits).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        let root = crate::loader::decode_settings_overlay(&saved).unwrap();
        let restored = extract(&root);
        assert_eq!(restored["appearance"], edits["appearance"]);
        assert_eq!(restored["memory_scheduler"], edits["memory_scheduler"]);
        assert_eq!(restored["language"], "en-US");
        let project = crate::ProjectConfig::parse_legacy_json_sample(&saved).unwrap();
        assert_eq!(
            project.legacy_extra["runtimePreferences"]["memos_llm_roles"]["dream"],
            "fixture-role-model"
        );
        assert_eq!(root["api"]["api_key"], original["api"]["api_key"]);
        assert_eq!(root["permissions"], original["permissions"]);
        assert!(write(&json!({"appearance":[]})).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
        // Only remove this test's newly created child of the system temp directory.
        assert_eq!(directory.parent(), Some(std::env::temp_dir().as_path()));
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn saved_role_models_reach_the_runtime_factory() {
        let mut root = json!({"memoryStructureLlm":{"backend":"openai","config":{"model_name_or_path":"base","api_key":"fixture"}},"runtimePreferences":{"environment":"native"}});
        apply(&mut root, &json!({"runtime_preferences":{"memos_llm_roles":{"organize":"new-organizer","dream":"","parse":"small"}}})).unwrap();
        let project = crate::ProjectConfig::parse_legacy_json_sample(&root.to_string()).unwrap();
        let prefs = &project.legacy_extra["runtimePreferences"];
        crate::runtime_preferences::child_environment(prefs).unwrap();
        let factory = crate::memos_llm::LlmConfigFactory::parse(
            &project.legacy_extra["memoryStructureLlm"],
            &Default::default(),
        )
        .unwrap();
        assert_eq!(
            factory
                .resolve_with_preferences("organize", prefs)
                .unwrap()
                .common
                .model_name_or_path,
            "new-organizer"
        );
        assert_eq!(
            factory
                .resolve_with_preferences("dream", prefs)
                .unwrap()
                .common
                .model_name_or_path,
            "base"
        );
        let original = root.clone();
        for roles in [
            json!([]),
            json!({"dream":false}),
            json!({"unknown":"model"}),
        ] {
            assert!(
                apply(
                    &mut root,
                    &json!({"runtime_preferences":{"memos_llm_roles":roles}})
                )
                .is_err()
            );
            assert_eq!(root, original);
        }
    }

    #[test]
    fn patches_preserve_other_domains_and_merge_nested_fields() {
        let mut root = json!({"permissions":{"deny":["Bash(rm *)"]},"memoryVector":{"endpoint":"private"},"memoryScheduler":{"enabled":true,"top_k":5}});
        apply(
            &mut root,
            &json!({"memory_scheduler":{"top_k":9},"theme":"light"}),
        )
        .unwrap();
        assert_eq!(root["memoryScheduler"]["enabled"], true);
        assert_eq!(root["memoryScheduler"]["top_k"], 9);
        assert_eq!(root["permissions"]["deny"][0], "Bash(rm *)");
        assert_eq!(root["memoryVector"]["endpoint"], "private");
    }
    #[test]
    fn rejects_projections_and_invalid_patch_without_mutating() {
        let mut root = json!({"memoryReader":{"old":"unsupported"}});
        apply(&mut root, &json!({"theme":"dark"})).unwrap();
        let original = root.clone();
        assert!(apply(&mut root, &json!({"permission_rules":[]})).is_err());
        assert!(apply(&mut root, &json!({"memory_scheduler":{"top_k":1.5}})).is_err());
        assert_eq!(root, original);
    }

    #[test]
    fn raw_overlay_does_not_erase_inherited_credentials() {
        let mut editable = extract(
            &json!({"memoryVector":{"endpoint":"private"},"memoryEmbedding":{"apiKey":"fixture-only"},"api":{"model":"first"}}),
        );
        merge(
            &mut editable,
            &extract(&json!({"theme":"light","api":{"model":"second"}})),
        );
        assert_eq!(editable["memory_vector"]["endpoint"], "private");
        assert_eq!(editable["memory_embedding"]["apiKey"], "fixture-only");
        assert_eq!(editable["model"], "second");
    }

    #[test]
    fn explicit_null_and_native_policy_are_preserved() {
        let mut root = json!({"language":"zh-CN","memoryReader":{"config":{"private":"fixture"}},"api":{"model":"old"}});
        apply(&mut root, &json!({"memory_reader":null,"memory_mode":"native","native_memory_enabled":true,"model":"new"})).unwrap();
        assert!(root["memoryReader"].is_null());
        assert_eq!(root["autoMemoryEnabled"], true);
        assert_eq!(root["api"]["model"], "new");
        let project = crate::ProjectConfig::parse_legacy_json_sample(&root.to_string()).unwrap();
        assert_eq!(project.memory.auto_memory_enabled, Some(true));
        assert_eq!(project.legacy_extra["memoryMode"], "native");
    }
}
