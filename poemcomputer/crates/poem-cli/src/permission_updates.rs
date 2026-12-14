//! 供 TUI/GUI 适配器使用的共享权限更新解析与持久化。

use poem_config::commands::{
    persist_additional_directories, persist_permission_default_mode,
    persist_permission_rule_for_behavior, remove_permission_rule_for_behavior,
    replace_permission_rules_for_behavior,
};
use poem_config::permission::{PermissionPersistence, PermissionSettingsSource};
use poem_config::{ProjectConfig, ResolvedConfig};
use poem_i18n::{t, t_with_params};
use poem_permission::{
    PermissionBehavior, PermissionMode, PermissionRuleValue, PermissionUpdate,
    PermissionUpdateDestination, permission_rule_value_from_string,
    permission_rule_value_to_string,
};
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PermissionUpdateApplyReport {
    pub applied_updates: usize,
    pub persisted_updates: usize,
    pub changed_runtime: bool,
}

pub fn parse_permission_updates_json(source: &str) -> Result<Vec<PermissionUpdate>, String> {
    let value = serde_json::from_str::<serde_json::Value>(source).map_err(|error| {
        t_with_params(
            "cli.permissionUpdates.invalidJson",
            &[("error", &error.to_string())],
        )
    })?;
    let updates = value
        .as_array()
        .ok_or_else(|| t("cli.permissionUpdates.mustBeArray"))?;
    Ok(parse_permission_updates_array(updates))
}

/// 首先从协议字段返回规范的权限更新JSON，然后
/// 从嵌入工具输入的旧版元数据中返回。
///
/// TUI历史上在`tool_input_json`中的
/// `suggestions`、`permissionUpdates`或`permission_updates`。GUI权限
/// 提示使用此共享辅助程序，以便两个UI界面都应用 th
pub fn permission_updates_json_from_sources(
    protocol_updates_json: Option<&str>,
    tool_input_json: Option<&str>,
) -> Option<String> {
    protocol_updates_json
        .and_then(canonical_permission_updates_json)
        .or_else(|| permission_updates_json_from_tool_input(tool_input_json))
}

pub fn permission_updates_json_from_tool_input(input_json: Option<&str>) -> Option<String> {
    let value = serde_json::from_str::<serde_json::Value>(input_json?).ok()?;
    for key in ["suggestions", "permissionUpdates", "permission_updates"] {
        if let Some(canonical) = value.get(key).and_then(canonical_permission_updates_value) {
            return Some(canonical);
        }
    }
    None
}

fn canonical_permission_updates_json(source: &str) -> Option<String> {
    let value = serde_json::from_str::<serde_json::Value>(source).ok()?;
    canonical_permission_updates_value(&value)
}

fn canonical_permission_updates_value(value: &serde_json::Value) -> Option<String> {
    if let Some(source) = value.as_str() {
        return canonical_permission_updates_json(source);
    }
    let updates = value.as_array()?;
    if parse_permission_updates_array(updates).is_empty() {
        return None;
    }
    serde_json::to_string(updates).ok()
}

pub fn parse_permission_updates_array(updates: &[serde_json::Value]) -> Vec<PermissionUpdate> {
    updates
        .iter()
        .filter_map(permission_update_from_json)
        .collect()
}

pub fn permission_update_from_json(value: &serde_json::Value) -> Option<PermissionUpdate> {
    let object = value.as_object()?;
    let update_type = object.get("type")?.as_str()?;
    match update_type {
        "addRules" | "replaceRules" | "removeRules" => {
            let rules = permission_rule_values_from_json(object.get("rules")?)?;
            let behavior = object
                .get("behavior")
                .and_then(serde_json::Value::as_str)
                .and_then(PermissionBehavior::parse)?;
            let destination = permission_update_destination_from_json(object.get("destination")?)?;
            match update_type {
                "addRules" => Some(PermissionUpdate::AddRules {
                    rules,
                    behavior,
                    destination,
                }),
                "replaceRules" => Some(PermissionUpdate::ReplaceRules {
                    rules,
                    behavior,
                    destination,
                }),
                _ => Some(PermissionUpdate::RemoveRules {
                    rules,
                    behavior,
                    destination,
                }),
            }
        }
        "setMode" => {
            let mode = object
                .get("mode")
                .and_then(serde_json::Value::as_str)
                .map(PermissionMode::parse)?;
            let destination = permission_update_destination_from_json(object.get("destination")?)?;
            Some(PermissionUpdate::SetMode { mode, destination })
        }
        "addDirectories" | "removeDirectories" => {
            let directories = object
                .get("directories")?
                .as_array()?
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|directory| !directory.is_empty())
                .map(ToString::to_string)
                .collect::<Vec<_>>();
            if directories.is_empty() {
                return None;
            }
            let destination = permission_update_destination_from_json(object.get("destination")?)?;
            if update_type == "addDirectories" {
                Some(PermissionUpdate::AddDirectories {
                    directories,
                    destination,
                })
            } else {
                Some(PermissionUpdate::RemoveDirectories {
                    directories,
                    destination,
                })
            }
        }
        _ => None,
    }
}

pub fn apply_permission_updates_to_project(
    project: &mut ProjectConfig,
    runtime_permission_mode: &mut String,
    pre_plan_permission_mode: &mut Option<String>,
    config_path: Option<&Path>,
    updates: &[PermissionUpdate],
) -> Result<PermissionUpdateApplyReport, String> {
    let mut report = PermissionUpdateApplyReport::default();
    for update in updates {
        apply_permission_update_to_project(
            project,
            runtime_permission_mode,
            pre_plan_permission_mode,
            config_path,
            update,
            &mut report,
        )?;
    }
    Ok(report)
}

/// 将权限更新应用到合并的运行时配置，同时将每个更新持久化到其目标指定的设置源。
///
/// 这是标准的 GUI/TUI 路径。当解析后的配置未为该确切源暴露可写路径时，
/// 持久化目标会安全失败。
pub fn apply_permission_updates_to_resolved(
    resolved: &mut ResolvedConfig,
    pre_plan_permission_mode: &mut Option<String>,
    updates: &[PermissionUpdate],
) -> Result<PermissionUpdateApplyReport, String> {
    let mut combined = PermissionUpdateApplyReport::default();
    for update in updates {
        let destination = permission_update_destination(update);
        let persistence = permission_settings_source(destination)
            .and_then(|source| PermissionPersistence::from_resolved(resolved, source));
        if supports_persistence(destination) && persistence.is_none() {
            return Err(t_with_params(
                "cli.permissionUpdates.noWritableSource",
                &[("destination", destination.as_str())],
            ));
        }
        let path = persistence.as_ref().map(PermissionPersistence::path);
        let report = apply_permission_updates_to_project(
            &mut resolved.project,
            &mut resolved.permission_mode,
            pre_plan_permission_mode,
            path,
            std::slice::from_ref(update),
        )?;
        combined.applied_updates += report.applied_updates;
        combined.persisted_updates += report.persisted_updates;
        combined.changed_runtime |= report.changed_runtime;
    }
    Ok(combined)
}

pub fn permission_update_destination(update: &PermissionUpdate) -> PermissionUpdateDestination {
    match update {
        PermissionUpdate::SetMode { destination, .. }
        | PermissionUpdate::AddRules { destination, .. }
        | PermissionUpdate::ReplaceRules { destination, .. }
        | PermissionUpdate::RemoveRules { destination, .. }
        | PermissionUpdate::AddDirectories { destination, .. }
        | PermissionUpdate::RemoveDirectories { destination, .. } => *destination,
    }
}

fn permission_settings_source(
    destination: PermissionUpdateDestination,
) -> Option<PermissionSettingsSource> {
    match destination {
        PermissionUpdateDestination::UserSettings => Some(PermissionSettingsSource::UserSettings),
        PermissionUpdateDestination::ProjectSettings => {
            Some(PermissionSettingsSource::ProjectSettings)
        }
        PermissionUpdateDestination::LocalSettings => Some(PermissionSettingsSource::LocalSettings),
        PermissionUpdateDestination::Session | PermissionUpdateDestination::CliArg => None,
    }
}

fn apply_permission_update_to_project(
    project: &mut ProjectConfig,
    runtime_permission_mode: &mut String,
    pre_plan_permission_mode: &mut Option<String>,
    config_path: Option<&Path>,
    update: &PermissionUpdate,
    report: &mut PermissionUpdateApplyReport,
) -> Result<(), String> {
    report.applied_updates += 1;
    report.changed_runtime = true;
    match update {
        PermissionUpdate::SetMode { mode, destination } => {
            let requested_mode = mode.name();
            let current_mode = runtime_permission_mode.clone();
            let mode_name = if requested_mode == "plan" {
                if current_mode != "plan" && pre_plan_permission_mode.is_none() {
                    *pre_plan_permission_mode = Some(current_mode);
                }
                requested_mode.to_string()
            } else if current_mode == "plan" && requested_mode == "default" {
                pre_plan_permission_mode
                    .take()
                    .unwrap_or_else(|| requested_mode.to_string())
            } else {
                *pre_plan_permission_mode = None;
                requested_mode.to_string()
            };
            *runtime_permission_mode = mode_name.clone();
            project.permission_mode = mode_name.clone();
            if supports_persistence(*destination) {
                if let Some(config_path) = config_path {
                    persist_permission_default_mode(config_path, &mode_name)
                        .map_err(|error| error.to_string())?;
                    report.persisted_updates += 1;
                }
            }
        }
        PermissionUpdate::AddRules {
            rules,
            behavior,
            destination,
        } => {
            for rule in rules {
                let rule_text = permission_rule_value_to_string(rule);
                apply_rule_update(project, &rule_text, *behavior, true);
                if supports_persistence(*destination) {
                    if let Some(config_path) = config_path {
                        persist_permission_rule_for_behavior(
                            config_path,
                            &rule_text,
                            behavior.as_str(),
                        )
                        .map_err(|error| error.to_string())?;
                        report.persisted_updates += 1;
                    }
                }
            }
        }
        PermissionUpdate::ReplaceRules {
            rules,
            behavior,
            destination,
        } => {
            let rule_texts = rules
                .iter()
                .map(permission_rule_value_to_string)
                .collect::<Vec<_>>();
            replace_rule_values(project, &rule_texts, *behavior);
            if supports_persistence(*destination) {
                if let Some(config_path) = config_path {
                    replace_permission_rules_for_behavior(
                        config_path,
                        &rule_texts,
                        behavior.as_str(),
                    )
                    .map_err(|error| error.to_string())?;
                    report.persisted_updates += 1;
                }
            }
        }
        PermissionUpdate::RemoveRules {
            rules,
            behavior,
            destination,
        } => {
            for rule in rules {
                let rule_text = permission_rule_value_to_string(rule);
                apply_rule_update(project, &rule_text, *behavior, false);
                if supports_persistence(*destination) {
                    if let Some(config_path) = config_path {
                        remove_permission_rule_for_behavior(
                            config_path,
                            &rule_text,
                            behavior.as_str(),
                        )
                        .map_err(|error| error.to_string())?;
                        report.persisted_updates += 1;
                    }
                }
            }
        }
        PermissionUpdate::AddDirectories {
            directories,
            destination,
        } => {
            for directory in directories {
                push_unique(&mut project.permissions.additional_directories, directory);
            }
            if supports_persistence(*destination) {
                if let Some(config_path) = config_path {
                    persist_additional_directories(config_path, directories, true)
                        .map_err(|error| error.to_string())?;
                    report.persisted_updates += 1;
                }
            }
        }
        PermissionUpdate::RemoveDirectories {
            directories,
            destination,
        } => {
            for directory in directories {
                project
                    .permissions
                    .additional_directories
                    .retain(|existing| existing != directory);
            }
            if supports_persistence(*destination) {
                if let Some(config_path) = config_path {
                    persist_additional_directories(config_path, directories, false)
                        .map_err(|error| error.to_string())?;
                    report.persisted_updates += 1;
                }
            }
        }
    }
    Ok(())
}

fn apply_rule_update(
    project: &mut ProjectConfig,
    rule: &str,
    behavior: PermissionBehavior,
    add: bool,
) {
    let target = match behavior {
        PermissionBehavior::Allow => &mut project.permissions.allow,
        PermissionBehavior::Deny => &mut project.permissions.deny,
        PermissionBehavior::Ask => &mut project.permissions.ask,
    };
    if add {
        push_unique(target, rule);
    } else {
        target.retain(|existing| existing != rule);
    }
}

fn replace_rule_values(
    project: &mut ProjectConfig,
    rules: &[String],
    behavior: PermissionBehavior,
) {
    let target = match behavior {
        PermissionBehavior::Allow => &mut project.permissions.allow,
        PermissionBehavior::Deny => &mut project.permissions.deny,
        PermissionBehavior::Ask => &mut project.permissions.ask,
    };
    target.clear();
    target.extend(rules.iter().cloned());
}

fn permission_rule_values_from_json(value: &serde_json::Value) -> Option<Vec<PermissionRuleValue>> {
    let rules = value.as_array()?;
    let parsed = rules
        .iter()
        .filter_map(|rule| {
            if let Some(text) = rule.as_str() {
                return Some(permission_rule_value_from_string(text));
            }
            let object = rule.as_object()?;
            let tool_name = object
                .get("toolName")
                .or_else(|| object.get("tool_name"))
                .and_then(serde_json::Value::as_str)?;
            let rule_content = object
                .get("ruleContent")
                .or_else(|| object.get("rule_content"))
                .and_then(serde_json::Value::as_str);
            Some(match rule_content {
                Some(content) => PermissionRuleValue::tool_content(tool_name, content),
                None => PermissionRuleValue::tool(tool_name),
            })
        })
        .collect::<Vec<_>>();
    (!parsed.is_empty()).then_some(parsed)
}

fn permission_update_destination_from_json(
    value: &serde_json::Value,
) -> Option<PermissionUpdateDestination> {
    value.as_str().and_then(PermissionUpdateDestination::parse)
}

fn supports_persistence(destination: PermissionUpdateDestination) -> bool {
    poem_permission::supports_persistence(destination)
}

fn push_unique(values: &mut Vec<String>, value: &str) {
    if !values.iter().any(|existing| existing == value) {
        values.push(value.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn updates_json(rule_content: &str) -> String {
        serde_json::json!([
            {
                "type": "addRules",
                "rules": [
                    { "toolName": "Bash", "ruleContent": rule_content }
                ],
                "behavior": "allow",
                "destination": "userSettings"
            }
        ])
        .to_string()
    }

    #[test]
    fn canonical_permission_updates_prefers_protocol_field_over_legacy_tool_input() {
        let protocol = updates_json("npm ci");
        let tool_input = serde_json::json!({
            "suggestions": serde_json::from_str::<serde_json::Value>(&updates_json("npm install vite")).unwrap()
        })
        .to_string();

        let canonical =
            permission_updates_json_from_sources(Some(&protocol), Some(&tool_input)).unwrap();
        let parsed = parse_permission_updates_json(&canonical).unwrap();

        assert_eq!(parsed.len(), 1);
        assert!(canonical.contains("npm ci"));
        assert!(!canonical.contains("npm install vite"));
    }

    #[test]
    fn canonical_permission_updates_reads_legacy_tool_input_keys() {
        for key in ["suggestions", "permissionUpdates", "permission_updates"] {
            let tool_input = format!(r#"{{"{key}":{}}}"#, updates_json("npm install vite"));

            let canonical = permission_updates_json_from_sources(None, Some(&tool_input)).unwrap();
            let parsed = parse_permission_updates_json(&canonical).unwrap();

            assert_eq!(parsed.len(), 1);
            assert!(canonical.contains("npm install vite"));
        }
    }

    #[test]
    fn parses_and_persists_full_permission_update_types() {
        let _env_lock = crate::test_env::lock();
        let root = std::env::temp_dir().join(format!(
            "poem-cli-permission-updates-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let config_path = root.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "unknown": {"keep": true},
  "permissions": {
    "allow": ["Bash(old:*)"],
    "ask": ["Read(secret/**)"],
    "additionalDirectories": ["old-dir"]
  }
}"#,
        )
        .unwrap();

        let updates = parse_permission_updates_json(
            r#"[
              {"type":"replaceRules","rules":[{"toolName":"Bash","ruleContent":"npm ci:*"}],"behavior":"allow","destination":"localSettings"},
              {"type":"removeRules","rules":[{"toolName":"Read","ruleContent":"secret/**"}],"behavior":"ask","destination":"localSettings"},
              {"type":"addRules","rules":[{"toolName":"Read","ruleContent":"tmp/**"}],"behavior":"ask","destination":"localSettings"},
              {"type":"removeDirectories","directories":["old-dir"],"destination":"localSettings"},
              {"type":"addDirectories","directories":["new-dir"],"destination":"localSettings"},
              {"type":"setMode","mode":"acceptEdits","destination":"localSettings"}
            ]"#,
        )
        .unwrap();

        let mut project = ProjectConfig::default();
        let mut mode = "default".to_string();
        let mut pre_plan = None;
        let report = apply_permission_updates_to_project(
            &mut project,
            &mut mode,
            &mut pre_plan,
            Some(&config_path),
            &updates,
        )
        .unwrap();

        assert_eq!(report.applied_updates, 6);
        assert_eq!(project.permissions.allow, vec!["Bash(npm ci:*)"]);
        assert_eq!(project.permissions.ask, vec!["Read(tmp/**)"]);
        assert_eq!(project.permissions.additional_directories, vec!["new-dir"]);
        assert_eq!(mode, "acceptEdits");

        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["unknown"]["keep"], true);
        assert_eq!(
            value["permissions"]["allow"],
            serde_json::json!(["Bash(npm ci:*)"])
        );
        assert_eq!(
            value["permissions"]["ask"],
            serde_json::json!(["Read(tmp/**)"])
        );
        assert_eq!(
            value["permissions"]["additionalDirectories"],
            serde_json::json!(["new-dir"])
        );
        assert_eq!(value["permissions"]["defaultMode"], "acceptEdits");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn resolved_permission_updates_persist_to_their_declared_sources() {
        use poem_config::{ResolvedSettingSourceKind, ResolvedSettingsSource};
        let root = std::env::temp_dir().join(format!(
            "poem-cli-permission-sources-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let user_path = root.join("user.json");
        let project_path = root.join("project.json");
        std::fs::write(&user_path, "{}").unwrap();
        std::fs::write(&project_path, "{}").unwrap();
        let mut resolved = ResolvedConfig::new_with_sources(
            ProjectConfig::default(),
            vec![user_path.clone(), project_path.clone()],
            vec![
                ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::UserSettings,
                    ProjectConfig::default(),
                    Some(user_path.clone()),
                ),
                ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::ProjectSettings,
                    ProjectConfig::default(),
                    Some(project_path.clone()),
                ),
            ],
        );
        let updates = parse_permission_updates_json(
            r#"[
              {"type":"addRules","rules":[{"toolName":"Read","ruleContent":"user/**"}],"behavior":"allow","destination":"userSettings"},
              {"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"cargo test:*"}],"behavior":"allow","destination":"projectSettings"}
            ]"#,
        )
        .unwrap();

        let report =
            apply_permission_updates_to_resolved(&mut resolved, &mut None, &updates).unwrap();

        assert_eq!(report.applied_updates, 2);
        assert_eq!(report.persisted_updates, 2);
        let user = std::fs::read_to_string(&user_path).unwrap();
        let project = std::fs::read_to_string(&project_path).unwrap();
        assert!(user.contains("Read(user/**)"));
        assert!(!user.contains("Bash(cargo test:*)"));
        assert!(project.contains("Bash(cargo test:*)"));
        assert!(!project.contains("Read(user/**)"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn resolved_permission_updates_fail_closed_when_destination_is_unavailable() {
        let mut resolved = ResolvedConfig::new_with_sources_and_filter(
            ProjectConfig::default(),
            vec![],
            vec![],
            Some(Vec::new()),
        );
        let updates = parse_permission_updates_json(
            r#"[{"type":"addRules","rules":["Read"],"behavior":"allow","destination":"userSettings"}]"#,
        )
        .unwrap();

        let error =
            apply_permission_updates_to_resolved(&mut resolved, &mut None, &updates).unwrap_err();

        assert!(error.contains("userSettings"));
        assert!(resolved.project.permissions.allow.is_empty());
    }
}
