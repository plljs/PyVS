//! `/permissions preset …` 与 `/permissions session …` 的实现。
//!
//! 与 GUI 共用同一份预设定义和同一个档位字段：预设定义（含自定义预设）存在用户级设置文件的
//! `permissionPresetDefinitions`，真正生效的只有内置三档 `sandbox.permissionPreset`
//! （`ask_external` / `risk_only` / `full_access`）。名称和 id 只用于显示，绝不会让预设比它的
//! 级别更宽。命令只读写用户级设置文件，不需要工作区。

use crate::CliError;
use poem_i18n::{t, t_with_params};
use std::path::Path;

const DEFINITIONS_KEY: &str = "permissionPresetDefinitions";
const SELECTED_KEY: &str = "permissionPresetId";
const BUILTIN_LEVELS: [&str; 3] = ["ask_external", "risk_only", "full_access"];

/// 一个可选的预设（内置或自定义）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetEntry {
    pub id: String,
    pub name: String,
    pub level: String,
}

fn config_error(reason: impl Into<String>) -> CliError {
    CliError::Config {
        reason: reason.into(),
    }
}

fn read_root(path: &Path) -> Result<serde_json::Value, CliError> {
    match std::fs::read_to_string(path) {
        Ok(raw) => poem_config::loader::decode_settings_overlay(&raw)
            .map_err(|error| config_error(error.to_string())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(serde_json::json!({})),
        Err(error) => Err(config_error(error.to_string())),
    }
}

fn builtin_name(level: &str) -> &'static str {
    match level {
        "ask_external" => "Request approval",
        "risk_only" => "Approve for me",
        _ => "Full access",
    }
}

/// 读取预设列表：内置三项在前（名称可被用户改写），然后是自定义预设。读取或校验失败时只返回内置三项。
pub fn list_presets(user_settings: &Path) -> Vec<PresetEntry> {
    let mut entries: Vec<PresetEntry> = BUILTIN_LEVELS
        .iter()
        .map(|level| PresetEntry {
            id: (*level).to_string(),
            name: builtin_name(level).to_string(),
            level: (*level).to_string(),
        })
        .collect();
    let Ok(root) = read_root(user_settings) else {
        return entries;
    };
    let Some(items) = root
        .get(DEFINITIONS_KEY)
        .and_then(serde_json::Value::as_array)
    else {
        return entries;
    };
    for item in items {
        let id = item
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let level = item
            .get("level")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let name = item
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim();
        // 级别只能是内置三档之一；无效项直接忽略（fail safe，不会产生更宽的级别）。
        if id.is_empty() || !BUILTIN_LEVELS.contains(&level) {
            continue;
        }
        if let Some(existing) = entries.iter_mut().find(|entry| entry.id == id) {
            // 内置预设：只允许改显示名，级别锁死为自己。
            if BUILTIN_LEVELS.contains(&id) && !name.is_empty() {
                existing.name = name.to_string();
            }
        } else if !name.is_empty() {
            entries.push(PresetEntry {
                id: id.to_string(),
                name: name.to_string(),
                level: level.to_string(),
            });
        }
    }
    entries
}

/// 当前个人默认的档位（不含工作区收紧）。`dontAsk` 模式压过一切。
pub fn current_level(user_settings: &Path) -> Result<Option<String>, CliError> {
    let root = read_root(user_settings)?;
    let mode = root
        .get("permissionMode")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("default");
    Ok(
        crate::permission_presets::effective_preset_name(mode, root.get("sandbox"))
            .map(str::to_string),
    )
}

/// 按 id 或名称（忽略大小写）找预设；找不到或有歧义返回错误。
pub fn find_preset(entries: &[PresetEntry], query: &str) -> Result<PresetEntry, CliError> {
    let query = query.trim();
    if query.is_empty() {
        return Err(config_error(t("cli.permissionPresetCommands.missingName")));
    }
    let lower = query.to_ascii_lowercase();
    if let Some(entry) = entries
        .iter()
        .find(|entry| entry.id.eq_ignore_ascii_case(query))
    {
        return Ok(entry.clone());
    }
    let matches: Vec<&PresetEntry> = entries
        .iter()
        .filter(|entry| entry.name.to_ascii_lowercase() == lower)
        .collect();
    match matches.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(config_error(t_with_params(
            "cli.permissionPresetCommands.unknownPreset",
            &[("query", query)],
        ))),
        _ => Err(config_error(t_with_params(
            "cli.permissionPresetCommands.ambiguousName",
            &[("query", query)],
        ))),
    }
}

/// 把档位写入个人默认。只改 `sandbox.permissionPreset` 和选中的预设 id，其它设置原样保留；
/// 若存在提权型的 `permissionMode`，归位为 ask，避免“选了某档却被模式覆盖”。
pub fn apply_preset(user_settings: &Path, entry: &PresetEntry) -> Result<(), CliError> {
    if !BUILTIN_LEVELS.contains(&entry.level.as_str()) {
        return Err(config_error(t("cli.permissionPresetCommands.invalidLevel")));
    }
    poem_config::commands::mutate_json_config_atomic(user_settings, |root| {
        let sandbox = root
            .entry("sandbox")
            .or_insert_with(|| serde_json::json!({}));
        if !sandbox.is_object() {
            *sandbox = serde_json::json!({});
        }
        let sandbox = sandbox.as_object_mut().expect("sandbox is an object");
        sandbox.insert("permissionPreset".into(), serde_json::json!(entry.level));
        // 内置预设 id 与档位同名，不需要额外记录；自定义预设才记录用于显示。
        if BUILTIN_LEVELS.contains(&entry.id.as_str()) {
            sandbox.remove(SELECTED_KEY);
        } else {
            sandbox.insert(SELECTED_KEY.into(), serde_json::json!(entry.id));
        }
        let elevated_mode = root
            .get("permissionMode")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|mode| mode != "ask" && mode != "default");
        if elevated_mode {
            root.insert("permissionMode".into(), serde_json::json!("ask"));
        }
        Ok(())
    })
    .map_err(|error| config_error(error.to_string()))?;
    poem_config::clear_global_cache();
    Ok(())
}

/// `/permissions preset` 的输出：列出所有预设并标出当前生效的那个。
pub fn render_preset_list(user_settings: &Path) -> Result<String, CliError> {
    let entries = list_presets(user_settings);
    let level = current_level(user_settings)?;
    let root = read_root(user_settings)?;
    let selected = root
        .get("sandbox")
        .and_then(|sandbox| sandbox.get(SELECTED_KEY))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let mut lines = vec![t("cli.permissionPresetCommands.listHeader")];
    for entry in &entries {
        // 自定义预设只有在它的级别与真实生效档位一致时才标为当前，否则会显示一个与真实权限不符的名字。
        let is_current = match (&level, &selected) {
            (Some(level), Some(selected)) if selected == &entry.id => &entry.level == level,
            (Some(level), _) if BUILTIN_LEVELS.contains(&entry.id.as_str()) => {
                &entry.id == level
                    && selected.as_ref().is_none_or(|id| {
                        !entries.iter().any(|e| {
                            &e.id == id
                                && &e.level == level
                                && !BUILTIN_LEVELS.contains(&e.id.as_str())
                        })
                    })
            }
            _ => false,
        };
        lines.push(format!(
            "  {} {}  [{}]  {}",
            if is_current { "*" } else { " " },
            entry.id,
            entry.level,
            entry.name
        ));
    }
    if level.as_deref() == Some("dont_ask") {
        lines.push(format!(
            "  {}",
            t("cli.permissionPresetCommands.dontAskNote")
        ));
    } else if level.is_none() {
        lines.push(format!(
            "  {}",
            t("cli.permissionPresetCommands.noPresetNote")
        ));
    }
    lines.push(t("cli.permissionPresetCommands.switchHint"));
    Ok(lines.join("\n"))
}

/// `/permissions preset <id|name>`：切换预设（写入个人默认，所有项目生效）。
pub fn switch_preset(user_settings: &Path, query: &str) -> Result<String, CliError> {
    let entries = list_presets(user_settings);
    let entry = find_preset(&entries, query)?;
    apply_preset(user_settings, &entry)?;
    let warning = if entry.level == "full_access" {
        t("cli.permissionPresetCommands.fullAccessWarning")
    } else {
        String::new()
    };
    Ok(t_with_params(
        "cli.permissionPresetCommands.switched",
        &[
            ("id", entry.id.as_str()),
            ("level", entry.level.as_str()),
            ("warning", warning.as_str()),
        ],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_settings(content: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        if !content.is_empty() {
            std::fs::write(&path, content).unwrap();
        }
        (dir, path)
    }

    #[test]
    fn lists_builtin_and_custom_presets_and_ignores_invalid_levels() {
        let (_dir, path) = temp_settings(
            r#"{"permissionPresetDefinitions":[
                {"id":"mine","name":"My preset","description":"","level":"risk_only"},
                {"id":"evil","name":"Evil","description":"","level":"root"},
                {"id":"risk_only","name":"Renamed","description":"","level":"full_access"}]}"#,
        );
        let entries = list_presets(&path);
        assert_eq!(entries.len(), 4, "{entries:?}");
        assert!(
            entries
                .iter()
                .any(|entry| entry.id == "mine" && entry.level == "risk_only")
        );
        assert!(
            !entries.iter().any(|entry| entry.id == "evil"),
            "无效级别的预设必须忽略"
        );
        let builtin = entries
            .iter()
            .find(|entry| entry.id == "risk_only")
            .unwrap();
        assert_eq!(builtin.name, "Renamed");
        assert_eq!(builtin.level, "risk_only", "内置预设的级别不能被改写");
    }

    #[test]
    fn switching_writes_only_the_level_and_keeps_other_settings() {
        let (_dir, path) = temp_settings(
            r#"{"theme":"dark","permissionMode":"bypassPermissions","sandbox":{"enabled":true}}"#,
        );
        let out = switch_preset(&path, "risk_only").unwrap();
        assert!(out.contains("risk_only"), "{out}");
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["sandbox"]["permissionPreset"], "risk_only");
        assert_eq!(raw["sandbox"]["enabled"], true);
        assert_eq!(raw["theme"], "dark");
        assert_eq!(
            raw["permissionMode"], "ask",
            "提权型模式要归位，否则选了档位也不生效"
        );
        assert!(raw["sandbox"].get("permissionPresetId").is_none());
    }

    #[test]
    fn custom_presets_can_be_selected_by_name_and_are_remembered() {
        let (_dir, path) = temp_settings(
            r#"{"permissionPresetDefinitions":[{"id":"mine","name":"My Preset","description":"","level":"full_access"}]}"#,
        );
        let out = switch_preset(&path, "my preset").unwrap();
        assert!(out.contains("Warning"), "完全访问级别要有提醒: {out}");
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["sandbox"]["permissionPreset"], "full_access");
        assert_eq!(raw["sandbox"]["permissionPresetId"], "mine");
        // 切回内置预设时清掉记录的自定义 id。
        switch_preset(&path, "ask_external").unwrap();
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(raw["sandbox"].get("permissionPresetId").is_none());
        assert_eq!(raw["sandbox"]["permissionPreset"], "ask_external");
    }

    #[test]
    fn unknown_empty_and_ambiguous_names_are_rejected_without_writing() {
        let (dir, path) = temp_settings(
            r#"{"permissionPresetDefinitions":[
                {"id":"a","name":"Same","description":"","level":"risk_only"},
                {"id":"b","name":"same","description":"","level":"full_access"}]}"#,
        );
        let before = std::fs::read_to_string(&path).unwrap();
        assert!(switch_preset(&path, "nope").is_err());
        assert!(switch_preset(&path, "   ").is_err());
        assert!(
            switch_preset(&path, "SAME").is_err(),
            "同名预设有歧义，不能随便选一个"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        // 用 id 能明确选中其中一个。
        assert!(switch_preset(&path, "b").is_ok());
        drop(dir);
    }

    #[test]
    fn a_missing_settings_file_still_lists_the_builtin_presets() {
        let (_dir, path) = temp_settings("");
        assert_eq!(list_presets(&path).len(), 3);
        assert_eq!(current_level(&path).unwrap(), None);
        let listing = render_preset_list(&path).unwrap();
        assert!(
            listing.contains("ask_external") && listing.contains("full_access"),
            "{listing}"
        );
        // 第一次切换会创建文件。
        switch_preset(&path, "full_access").unwrap();
        assert_eq!(
            current_level(&path).unwrap().as_deref(),
            Some("full_access")
        );
    }

    #[test]
    fn the_listing_marks_the_effective_preset_and_never_a_mismatched_alias() {
        let (_dir, path) = temp_settings(
            r#"{"permissionPresetDefinitions":[{"id":"mine","name":"Mine","description":"","level":"risk_only"}],
                "sandbox":{"permissionPreset":"risk_only","permissionPresetId":"mine"}}"#,
        );
        let listing = render_preset_list(&path).unwrap();
        let marked: Vec<&str> = listing
            .lines()
            .filter(|line| line.trim_start().starts_with('*'))
            .collect();
        assert_eq!(marked.len(), 1, "{listing}");
        assert!(marked[0].contains("mine"), "{listing}");
        // 档位被别处改成别的级别后，别名 mine 不能再被标为当前。
        std::fs::write(&path, r#"{"permissionPresetDefinitions":[{"id":"mine","name":"Mine","description":"","level":"risk_only"}],"sandbox":{"permissionPreset":"full_access","permissionPresetId":"mine"}}"#).unwrap();
        let listing = render_preset_list(&path).unwrap();
        let marked: Vec<&str> = listing
            .lines()
            .filter(|line| line.trim_start().starts_with('*'))
            .collect();
        assert_eq!(marked.len(), 1, "{listing}");
        assert!(marked[0].contains("full_access"), "{listing}");
    }

    #[test]
    fn dont_ask_mode_is_reported_and_wins_over_the_preset() {
        let (_dir, path) = temp_settings(
            r#"{"permissionMode":"dontAsk","sandbox":{"permissionPreset":"full_access"}}"#,
        );
        assert_eq!(current_level(&path).unwrap().as_deref(), Some("dont_ask"));
        assert!(render_preset_list(&path).unwrap().contains("dontAsk"));
    }
}
