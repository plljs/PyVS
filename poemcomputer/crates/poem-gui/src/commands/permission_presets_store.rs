//! 用户自定义的权限预设（显示别名）。
//!
//! 安全模型：预设只有 id、名称、描述和 `level`。`level` 只能取三个内置档位之一
//! （`ask_external` / `risk_only` / `full_access`），运行时的权限判定、完全访问判定和工作区
//! 收紧规则都只认这个内置档位，不认预设的名字或 id。所以用户可以随意取名，
//! 但叫什么都不会让预设比它的 `level` 更宽。
//!
//! 预设定义与“当前选中的预设 id”都只存在用户级设置文件里（见 `scope_registry`），
//! 本模块直接读写该文件，不经过会合并工作区层的运行时配置。

use serde::{Deserialize, Serialize};
use std::path::Path;

/// 顶层键名（磁盘上）。
const DEFINITIONS_KEY: &str = poem_config::scope_registry::PERMISSION_PRESET_DEFINITIONS_KEY;
/// 选中的预设 id 存在 `sandbox` 下。
const SELECTED_KEY: &str = "permissionPresetId";

pub const BUILTIN_LEVELS: [&str; 3] = ["ask_external", "risk_only", "full_access"];
const MAX_PRESETS: usize = 32;
const MAX_NAME_CHARS: usize = 40;
const MAX_DESCRIPTION_CHARS: usize = 200;
const MAX_ID_CHARS: usize = 48;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionPresetDefinition {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// 内置档位，决定真实的权限行为。
    pub level: String,
    /// 内置预设：不能删除，但可以改名、改描述。
    #[serde(default)]
    pub builtin: bool,
}

/// 内置三个预设的默认定义。id 与级别同名，保证旧数据（只存档位名）无缝对应。
pub fn builtin_definitions() -> Vec<PermissionPresetDefinition> {
    let make = |id: &str| PermissionPresetDefinition {
        id: id.to_string(),
        name: String::new(),
        description: String::new(),
        level: id.to_string(),
        builtin: true,
    };
    BUILTIN_LEVELS.iter().map(|id| make(id)).collect()
}

fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_ID_CHARS
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

/// 校验并规范化一组定义。任何一项不合法都整体拒绝（不部分写入）。
///
/// 规则：
/// - 三个内置预设必须都在，且 `level` 必须等于自己的 id（内置预设不能被改成别的级别）；
/// - 自定义预设的 `level` 只能是内置档位之一，id 不能与内置 id 冲突、不能重复；
/// - 名称去首尾空白后不能为空（内置预设允许为空，表示使用默认译名）；
/// - 长度和数量有上限。
pub fn validate_definitions(
    input: Vec<PermissionPresetDefinition>,
) -> Result<Vec<PermissionPresetDefinition>, String> {
    if input.len() > MAX_PRESETS {
        return Err(format!("预设数量不能超过 {MAX_PRESETS} 个"));
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::with_capacity(input.len());
    for mut item in input {
        item.id = item.id.trim().to_string();
        item.name = item.name.trim().to_string();
        item.description = item.description.trim().to_string();
        if !is_valid_id(&item.id) {
            return Err(format!(
                "预设 id 只能包含字母、数字、下划线和连字符，且不超过 {MAX_ID_CHARS} 个字符：{}",
                item.id
            ));
        }
        if !seen.insert(item.id.clone()) {
            return Err(format!("预设 id 重复：{}", item.id));
        }
        if !BUILTIN_LEVELS.contains(&item.level.as_str()) {
            return Err(format!("预设“{}”的级别必须是内置档位之一", item.id));
        }
        let is_builtin_id = BUILTIN_LEVELS.contains(&item.id.as_str());
        if is_builtin_id {
            // 内置预设：级别锁死为自己，不能借改名/改级别变宽。
            if item.level != item.id {
                return Err(format!("内置预设 {} 的级别不能修改", item.id));
            }
            item.builtin = true;
        } else {
            if item.name.is_empty() {
                return Err("自定义预设的名称不能为空".to_string());
            }
            item.builtin = false;
        }
        if item.name.chars().count() > MAX_NAME_CHARS {
            return Err(format!("预设名称不能超过 {MAX_NAME_CHARS} 个字符"));
        }
        if item.description.chars().count() > MAX_DESCRIPTION_CHARS {
            return Err(format!("预设描述不能超过 {MAX_DESCRIPTION_CHARS} 个字符"));
        }
        if item.name.chars().any(char::is_control) || item.description.chars().any(char::is_control)
        {
            return Err("预设名称和描述不能包含控制字符".to_string());
        }
        out.push(item);
    }
    for id in BUILTIN_LEVELS {
        if !out.iter().any(|item| item.id == id) {
            return Err(format!("内置预设 {id} 不能删除"));
        }
    }
    Ok(out)
}

/// 读取定义。文件缺失、字段缺失、解析失败或校验失败时回退到内置三项（fail safe：
/// 坏数据不会让界面丢失预设，更不会产生比内置更宽的级别）。
pub fn read_definitions(user_settings: &Path) -> Vec<PermissionPresetDefinition> {
    let stored = std::fs::read_to_string(user_settings)
        .ok()
        .and_then(|raw| poem_config::loader::decode_settings_overlay(&raw).ok())
        .and_then(|root| root.get(DEFINITIONS_KEY).cloned())
        .and_then(|value| serde_json::from_value::<Vec<PermissionPresetDefinition>>(value).ok())
        .and_then(|items| validate_definitions(items).ok());
    stored.unwrap_or_else(builtin_definitions)
}

/// 整体替换定义。先校验，通过后才写文件；若当前选中的自定义预设被删除，
/// 选中项回落到它原来的级别对应的内置预设，避免悬空引用。
pub fn write_definitions(
    user_settings: &Path,
    input: Vec<PermissionPresetDefinition>,
) -> Result<Vec<PermissionPresetDefinition>, String> {
    let definitions = validate_definitions(input)?;
    let value = serde_json::to_value(&definitions).map_err(|error| error.to_string())?;
    let kept_ids: Vec<String> = definitions.iter().map(|item| item.id.clone()).collect();
    poem_config::commands::mutate_json_config_atomic(user_settings, |root| {
        root.insert(DEFINITIONS_KEY.to_string(), value);
        // 选中的预设被删掉了：回落到当前生效的内置档位（permissionPreset 仍然有效）。
        if let Some(sandbox) = root
            .get_mut("sandbox")
            .and_then(serde_json::Value::as_object_mut)
        {
            let dangling = sandbox
                .get(SELECTED_KEY)
                .and_then(serde_json::Value::as_str)
                .is_some_and(|id| !kept_ids.iter().any(|kept| kept == id));
            if dangling {
                sandbox.remove(SELECTED_KEY);
            }
        }
        Ok(())
    })
    .map_err(|error| error.to_string())?;
    Ok(definitions)
}

/// 选中一个预设：同时写入它对应的内置档位（真正生效的东西）和预设 id（仅用于显示）。
/// 返回应写入的内置档位。
pub fn level_for_selection(
    definitions: &[PermissionPresetDefinition],
    preset_id: &str,
) -> Result<String, String> {
    definitions
        .iter()
        .find(|item| item.id == preset_id)
        .map(|item| item.level.clone())
        .ok_or_else(|| format!("未知的权限预设：{preset_id}"))
}

/// 记录（或清除）选中的预设 id。内置预设 id 与档位同名，不需要额外记录，
/// 因此选中内置预设时会清掉这个键，保持旧数据格式不变。
pub fn write_selected_id(user_settings: &Path, preset_id: Option<&str>) -> Result<(), String> {
    poem_config::commands::mutate_json_config_atomic(user_settings, |root| {
        let sandbox = root
            .entry("sandbox")
            .or_insert_with(|| serde_json::json!({}));
        if !sandbox.is_object() {
            *sandbox = serde_json::json!({});
        }
        let sandbox = sandbox.as_object_mut().unwrap();
        match preset_id.filter(|id| !BUILTIN_LEVELS.contains(id)) {
            Some(id) => {
                sandbox.insert(SELECTED_KEY.to_string(), serde_json::json!(id));
            }
            None => {
                sandbox.remove(SELECTED_KEY);
            }
        }
        Ok(())
    })
    .map_err(|error| error.to_string())
}

/// 解析当前应显示的预设 id。
///
/// 只有当“选中的自定义预设 id 存在，且它的级别与当前生效的内置档位一致”时才显示自定义预设；
/// 否则显示内置档位本身。这样即使档位被别处（例如手机端、TUI）改动，界面也不会
/// 显示一个与真实权限不符的名字。
pub fn resolve_display_id(
    definitions: &[PermissionPresetDefinition],
    selected_id: Option<&str>,
    effective_level: Option<&str>,
) -> Option<String> {
    let level = effective_level?;
    if let Some(id) = selected_id
        && let Some(item) = definitions.iter().find(|item| item.id == id)
        && item.level == level
    {
        return Some(item.id.clone());
    }
    Some(level.to_string())
}

pub fn read_selected_id(user_settings: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(user_settings).ok()?;
    let root = poem_config::loader::decode_settings_overlay(&raw).ok()?;
    root.get("sandbox")?
        .get(SELECTED_KEY)?
        .as_str()
        .map(str::to_string)
}

// ---------------------------------------------------------------------------
// 导入 / 导出
// ---------------------------------------------------------------------------

const EXPORT_FORMAT: &str = "poem-permission-presets";
const MAX_IMPORT_BYTES: usize = 256 * 1024;

/// 一次导入的结果统计。
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct ImportSummary {
    /// 新增的自定义预设数量。
    pub added: usize,
    /// 被更新名称/描述的内置预设数量。
    pub updated: usize,
    /// 与现有预设完全相同而被跳过的数量。
    pub skipped: usize,
    /// 新增的预设中级别为“完全访问权限”的数量（界面据此提醒）。
    pub elevated: usize,
}

/// 导出为可分享的 JSON 文本（只含预设定义，不含任何规则或密钥）。
pub fn export_json(definitions: &[PermissionPresetDefinition]) -> Result<String, String> {
    serde_json::to_string_pretty(&serde_json::json!({
        "format": EXPORT_FORMAT,
        "version": 1,
        "presets": definitions,
    }))
    .map_err(|error| error.to_string())
}

/// 解析导入文本：接受导出格式，也接受裸数组。超大或格式不符直接拒绝。
pub fn parse_import(text: &str) -> Result<Vec<PermissionPresetDefinition>, String> {
    if text.len() > MAX_IMPORT_BYTES {
        return Err("导入文件过大".to_string());
    }
    let value: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{FEFF}'))
        .map_err(|error| format!("导入文件不是有效的 JSON：{error}"))?;
    let list = match value {
        serde_json::Value::Array(_) => value,
        serde_json::Value::Object(ref object) => {
            if let Some(format) = object.get("format").and_then(serde_json::Value::as_str)
                && format != EXPORT_FORMAT
            {
                return Err("导入文件不是权限预设导出文件".to_string());
            }
            object
                .get("presets")
                .cloned()
                .ok_or_else(|| "导入文件缺少 presets".to_string())?
        }
        _ => return Err("导入文件格式不正确".to_string()),
    };
    serde_json::from_value::<Vec<PermissionPresetDefinition>>(list)
        .map_err(|error| format!("导入文件中的预设格式不正确：{error}"))
}

fn fresh_id(existing: &[PermissionPresetDefinition]) -> String {
    for n in 1..1000 {
        let candidate = format!("imported-{n}");
        if !existing.iter().any(|item| item.id == candidate) {
            return candidate;
        }
    }
    format!(
        "imported-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    )
}

/// 把导入的预设合并进现有预设，**绝不覆盖现有预设的级别**：
/// - 内置预设：只更新名称和描述（级别锁定）；
/// - 自定义预设：内容完全相同则跳过；id 冲突或不合法则分配新 id，永远是新增而不是替换；
/// - 任何一项级别无效，整体拒绝，不部分写入。
pub fn merge_imported(
    existing: Vec<PermissionPresetDefinition>,
    imported: Vec<PermissionPresetDefinition>,
) -> Result<(Vec<PermissionPresetDefinition>, ImportSummary), String> {
    let mut out = existing;
    let mut summary = ImportSummary::default();
    for mut item in imported {
        item.id = item.id.trim().to_string();
        item.name = item.name.trim().to_string();
        item.description = item.description.trim().to_string();
        if !BUILTIN_LEVELS.contains(&item.level.as_str()) {
            return Err(format!("导入的预设“{}”级别无效", item.id));
        }
        if BUILTIN_LEVELS.contains(&item.id.as_str()) {
            if let Some(target) = out.iter_mut().find(|existing| existing.id == item.id) {
                if target.name == item.name && target.description == item.description {
                    summary.skipped += 1;
                } else {
                    target.name = item.name;
                    target.description = item.description;
                    summary.updated += 1;
                }
            }
            continue;
        }
        if out.iter().any(|existing| {
            !existing.builtin
                && existing.name == item.name
                && existing.description == item.description
                && existing.level == item.level
        }) {
            summary.skipped += 1;
            continue;
        }
        if !is_valid_id(&item.id) || out.iter().any(|existing| existing.id == item.id) {
            item.id = fresh_id(&out);
        }
        item.builtin = false;
        if item.level == "full_access" {
            summary.elevated += 1;
        }
        out.push(item);
        summary.added += 1;
    }
    Ok((validate_definitions(out)?, summary))
}

#[cfg(test)]
mod import_export_tests {
    use super::*;

    fn custom(id: &str, name: &str, level: &str) -> PermissionPresetDefinition {
        PermissionPresetDefinition {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            level: level.into(),
            builtin: false,
        }
    }

    #[test]
    fn export_then_import_round_trips_and_is_idempotent() {
        let mut defs = builtin_definitions();
        defs.push(custom("mine", "我的预设", "risk_only"));
        let text = export_json(&defs).unwrap();
        let (merged, summary) = merge_imported(defs.clone(), parse_import(&text).unwrap()).unwrap();
        assert_eq!(merged, defs, "再导入自己的导出文件不应改变任何东西");
        assert_eq!(
            summary,
            ImportSummary {
                skipped: 4,
                ..Default::default()
            }
        );
    }

    #[test]
    fn import_never_overwrites_an_existing_preset_or_raises_a_builtin_level() {
        let mut existing = builtin_definitions();
        existing.push(custom("mine", "我的预设", "ask_external"));
        // 同 id、同名称但级别更宽：不能覆盖，只能作为新预设加入。
        let imported = vec![
            custom("mine", "我的预设", "full_access"),
            // 试图借内置 id 改级别：只允许改名称/描述，级别保持不变。
            PermissionPresetDefinition {
                id: "ask_external".into(),
                name: "改名".into(),
                description: String::new(),
                level: "full_access".into(),
                builtin: true,
            },
        ];
        let (merged, summary) = merge_imported(existing, imported).unwrap();
        let mine = merged.iter().find(|item| item.id == "mine").unwrap();
        assert_eq!(mine.level, "ask_external", "现有预设的级别不能被导入改宽");
        let builtin = merged
            .iter()
            .find(|item| item.id == "ask_external")
            .unwrap();
        assert_eq!(
            (builtin.level.as_str(), builtin.name.as_str()),
            ("ask_external", "改名")
        );
        assert_eq!(merged.len(), 5);
        assert_eq!(
            summary,
            ImportSummary {
                added: 1,
                updated: 1,
                skipped: 0,
                elevated: 1
            }
        );
    }

    #[test]
    fn import_rejects_bad_files_without_partial_writes() {
        assert!(parse_import("not json").is_err());
        assert!(parse_import(r#"{"format":"other","presets":[]}"#).is_err());
        assert!(parse_import(&"x".repeat(MAX_IMPORT_BYTES + 1)).is_err());
        let bad = vec![custom("a", "A", "root")];
        assert!(merge_imported(builtin_definitions(), bad).is_err());
        // 非法 id 会被分配新 id，而不是被拒绝或原样写入。
        let (merged, _) = merge_imported(
            builtin_definitions(),
            vec![custom("../evil", "X", "risk_only")],
        )
        .unwrap();
        assert!(merged.iter().all(|item| is_valid_id(&item.id)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn custom(id: &str, name: &str, level: &str) -> PermissionPresetDefinition {
        PermissionPresetDefinition {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            level: level.into(),
            builtin: false,
        }
    }

    fn with_builtins(extra: Vec<PermissionPresetDefinition>) -> Vec<PermissionPresetDefinition> {
        let mut all = builtin_definitions();
        all.extend(extra);
        all
    }

    #[test]
    fn custom_presets_can_only_use_builtin_levels() {
        assert!(
            validate_definitions(with_builtins(vec![custom("mine", "我的", "risk_only")])).is_ok()
        );
        // 不能发明新级别，也不能用 dont_ask 等内部档位。
        for level in ["super_full", "dont_ask", "", "FULL_ACCESS"] {
            let result = validate_definitions(with_builtins(vec![custom("mine", "我的", level)]));
            assert!(result.is_err(), "level {level:?} must be rejected");
        }
    }

    #[test]
    fn a_name_can_never_widen_a_preset() {
        // 叫“安全模式”但级别是 full_access：级别原样保留，运行时只认级别。
        let out = validate_definitions(with_builtins(vec![custom(
            "safe",
            "安全模式",
            "full_access",
        )]))
        .unwrap();
        let safe = out.iter().find(|item| item.id == "safe").unwrap();
        assert_eq!(safe.level, "full_access");
    }

    #[test]
    fn builtin_presets_are_locked_to_their_own_level_and_cannot_be_removed() {
        let mut widened = with_builtins(vec![]);
        widened[0].level = "full_access".into();
        assert!(validate_definitions(widened).is_err());

        let missing: Vec<_> = builtin_definitions().into_iter().skip(1).collect();
        assert!(validate_definitions(missing).is_err());

        // 内置预设可以改名、改描述。
        let mut renamed = builtin_definitions();
        renamed[2].name = "放开".into();
        renamed[2].description = "我自己的说明".into();
        let out = validate_definitions(renamed).unwrap();
        assert_eq!(out[2].name, "放开");
        assert!(out[2].builtin);
    }

    #[test]
    fn ids_names_and_sizes_are_validated() {
        assert!(
            validate_definitions(with_builtins(vec![custom("a b", "x", "risk_only")])).is_err()
        );
        assert!(validate_definitions(with_builtins(vec![custom("", "x", "risk_only")])).is_err());
        assert!(
            validate_definitions(with_builtins(vec![custom("x", "   ", "risk_only")])).is_err()
        );
        assert!(
            validate_definitions(with_builtins(vec![custom("x", "n\u{0007}", "risk_only")]))
                .is_err()
        );
        let long = "长".repeat(MAX_NAME_CHARS + 1);
        assert!(
            validate_definitions(with_builtins(vec![custom("x", &long, "risk_only")])).is_err()
        );
        // 重复 id、与内置 id 冲突（冲突的自定义项级别不等于自身 id）。
        assert!(
            validate_definitions(with_builtins(vec![
                custom("x", "a", "risk_only"),
                custom("x", "b", "risk_only")
            ]))
            .is_err()
        );
        assert!(
            validate_definitions(with_builtins(vec![custom("full_access", "a", "risk_only")]))
                .is_err()
        );
        // 数量上限。
        let many: Vec<_> = (0..MAX_PRESETS)
            .map(|n| custom(&format!("p{n}"), "n", "risk_only"))
            .collect();
        assert!(validate_definitions(with_builtins(many)).is_err());
    }

    #[test]
    fn round_trip_keeps_other_settings_and_bad_data_falls_back_to_builtins() {
        // 写配置会把备份放进当前配置目录（POEM_CONFIG_DIR）；其它测试会临时改写并删除它，必须持锁。
        let _lock = crate::commands::config::tests::CONFIG_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = std::env::temp_dir().join(format!("preset-store-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"theme":"dark","sandbox":{"enabled":true,"permissionPreset":"risk_only","permissionPresetId":"mine"}}"#).unwrap();

        // 没有定义：回退内置。
        assert_eq!(read_definitions(&path), builtin_definitions());

        let written = write_definitions(
            &path,
            with_builtins(vec![custom("mine", "我的", "risk_only")]),
        )
        .unwrap();
        assert_eq!(read_definitions(&path), written);
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["theme"], "dark");
        assert_eq!(saved["sandbox"]["enabled"], true);
        assert_eq!(saved["sandbox"]["permissionPresetId"], "mine");

        // 删除被选中的自定义预设：选中 id 被清掉，档位本身保持。
        write_definitions(&path, builtin_definitions()).unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(saved["sandbox"].get("permissionPresetId").is_none());
        assert_eq!(saved["sandbox"]["permissionPreset"], "risk_only");

        // 磁盘上被手改成非法级别：整体回退内置，不会产生更宽的级别。
        std::fs::write(&path, r#"{"permissionPresetDefinitions":[{"id":"x","name":"x","level":"root","description":""}]}"#).unwrap();
        assert_eq!(read_definitions(&path), builtin_definitions());

        // 非法写入不会改动文件。
        let before = std::fs::read_to_string(&path).unwrap();
        assert!(write_definitions(&path, vec![custom("x", "x", "root")]).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn display_id_never_shows_a_name_that_disagrees_with_the_real_level() {
        let defs = with_builtins(vec![custom("mine", "我的", "risk_only")]);
        // 档位与选中预设一致：显示自定义预设。
        assert_eq!(
            resolve_display_id(&defs, Some("mine"), Some("risk_only")).as_deref(),
            Some("mine")
        );
        // 档位被别处改成 full_access：不能继续显示“我的”，回到真实档位。
        assert_eq!(
            resolve_display_id(&defs, Some("mine"), Some("full_access")).as_deref(),
            Some("full_access")
        );
        // 选中的 id 不存在：回到真实档位。
        assert_eq!(
            resolve_display_id(&defs, Some("gone"), Some("risk_only")).as_deref(),
            Some("risk_only")
        );
        // 没有生效档位：什么都不显示（界面显示“自定义权限”）。
        assert_eq!(resolve_display_id(&defs, Some("mine"), None), None);
        assert_eq!(level_for_selection(&defs, "mine").unwrap(), "risk_only");
        assert!(level_for_selection(&defs, "nope").is_err());
    }
}
