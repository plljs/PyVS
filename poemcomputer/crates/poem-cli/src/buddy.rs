//! 伙伴模式命令。

use crate::{CliContext, CliError};
use poem_buddy::{RARITY_STARS, render_sprite, roll};
use poem_config::commands::{
    LegacyCompanionConfig, persist_legacy_companion_muted_field,
    persist_legacy_companion_with_muted_fields, read_legacy_companion_field,
    read_legacy_companion_muted_field, remove_legacy_companion_field,
};
use poem_i18n::{t, t_with_params};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const BUDDY_NAME_ADJECTIVES: &[&str] = &[
    "Bright", "Cozy", "Swift", "Calm", "Wise", "Bold", "Fuzzy", "Lucky", "Snappy", "Quirky",
];
const BUDDY_NAME_NOUNS: &[&str] = &[
    "Spark", "Pixel", "Ember", "Glitch", "Byte", "Flux", "Drift", "Blip", "Quip", "Zap",
];

/// 伙伴模式操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuddyAction {
    /// 孵化伙伴。
    Hatch,
    /// 抚摸伙伴。
    Pet,
    /// 静音伙伴。
    Mute,
    /// 取消静音伙伴。
    Unmute,
    /// 查看伙伴信息。
    Info,
    /// 放生伙伴。
    Release,
}

impl BuddyAction {
    /// 从字符串解析操作。
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "hatch" => Some(Self::Hatch),
            "pet" => Some(Self::Pet),
            "mute" => Some(Self::Mute),
            "unmute" => Some(Self::Unmute),
            "info" => Some(Self::Info),
            "release" => Some(Self::Release),
            _ => None,
        }
    }
}

/// 渲染伙伴命令输出。
///
/// `context` 是 CLI 上下文；`action` 是可选操作。
/// 返回值报告当前 CLI 进程内可验证的伙伴状态。该命令会优先从旧版 `companion`
/// / `companionMuted` 配置恢复状态，并在可写操作时写回同一配置文件。
pub fn render_buddy(context: &mut CliContext, action: Option<&str>) -> Result<String, CliError> {
    restore_buddy_from_legacy_config(context)?;
    let action = action.unwrap_or("info");
    let action = BuddyAction::parse(action).ok_or_else(|| CliError::Config {
        reason: t_with_params("cli.unknownBuddyAction", &[("action", action)]),
    })?;

    match action {
        BuddyAction::Hatch => render_buddy_hatch(context),
        BuddyAction::Pet => render_buddy_pet(context),
        BuddyAction::Mute => {
            let config_path = buddy_config_path_for_write(context)?;
            persist_legacy_companion_muted_field(&config_path, true).map_err(config_error)?;
            context
                .config
                .insert("buddy.muted".to_string(), "true".to_string());
            Ok(render_buddy_info(context, "mute"))
        }
        BuddyAction::Unmute => {
            let config_path = buddy_config_path_for_write(context)?;
            persist_legacy_companion_muted_field(&config_path, false).map_err(config_error)?;
            context
                .config
                .insert("buddy.muted".to_string(), "false".to_string());
            Ok(render_buddy_info(context, "unmute"))
        }
        BuddyAction::Info => Ok(render_buddy_info(context, "info")),
        BuddyAction::Release => render_buddy_release(context),
    }
}

/// 孵化当前会话伙伴。
fn render_buddy_hatch(context: &mut CliContext) -> Result<String, CliError> {
    if context.config.contains_key("buddy.name") {
        return Ok(render_buddy_info(context, "hatch"));
    }
    let config_path = buddy_config_path_for_write(context)?;
    let user_id = buddy_user_id(context);
    let bones = roll(&user_id).bones;
    let name = buddy_random_name();
    let personality = format!(
        "A {} {} who loves debugging and hanging out.",
        bones.rarity.name(),
        bones.species.name()
    );
    let hatched_at = current_unix_millis();
    persist_legacy_companion_with_muted_fields(
        &config_path,
        &LegacyCompanionConfig::new(name.clone(), personality.clone(), hatched_at),
        false,
    )
    .map_err(config_error)?;
    context.config.insert("buddy.user_id".to_string(), user_id);
    context
        .config
        .insert("buddy.name".to_string(), name.to_string());
    context
        .config
        .insert("buddy.personality".to_string(), personality);
    context
        .config
        .insert("buddy.hatched_at".to_string(), hatched_at.to_string());
    context
        .config
        .insert("buddy.muted".to_string(), "false".to_string());
    Ok(render_buddy_info(context, "hatch"))
}

/// 抚摸当前会话伙伴。
fn render_buddy_pet(context: &mut CliContext) -> Result<String, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    if !context.config.contains_key("buddy.name") {
        return Err(CliError::Config {
            reason: format!(
                "buddy: unhatched\naction=pet\nmessage=You need to hatch a companion first. Use /buddy hatch\npersistence=legacy-config"
            ),
        });
    }
    let mut output = render_buddy_info(context, "pet");
    output.push_str(&format!(
        "\napp_state_update=unavailable\ncompanionPetAt=not_set\nreason_pet={}",
        t("buddy.reasonPet")
    ));
    Err(CliError::Config { reason: output })
}

/// 放生当前会话伙伴。
fn render_buddy_release(context: &mut CliContext) -> Result<String, CliError> {
    let config_path = buddy_config_path_for_write(context)?;
    let Some(name) = context.config.get("buddy.name").cloned() else {
        return Err(CliError::Config {
            reason: format!(
                "buddy: unhatched\naction=release\nmessage=No companion to release.\npersistence=legacy-config"
            ),
        });
    };
    remove_legacy_companion_field(&config_path).map_err(config_error)?;
    for key in ["buddy.name", "buddy.personality", "buddy.hatched_at"] {
        context.config.remove(key);
    }
    Ok(format!(
        "buddy: released\naction=release\nname={name}\npersistence=legacy-config"
    ))
}

/// 渲染当前伙伴信息。
fn render_buddy_info(context: &CliContext, action: &str) -> String {
    let muted = context
        .config
        .get("buddy.muted")
        .is_some_and(|value| value == "true");
    let user_id = buddy_user_id(context);
    let bones = roll(&user_id).bones;
    let stars = RARITY_STARS
        .iter()
        .find(|(rarity, _)| *rarity == bones.rarity)
        .map(|(_, stars)| *stars)
        .unwrap_or("");
    let preview = render_sprite(&bones, 0).join("\n");
    let Some(name) = context.config.get("buddy.name") else {
        return format!(
            "buddy: unhatched\naction={action}\npreview_species={}\npreview_rarity={}\nstars={stars}\n{}\nmessage=Run /buddy hatch to bring them to life.\npersistence=legacy-config\nreason={}",
            bones.species.name(),
            bones.rarity.name(),
            preview,
            t("buddy.reasonUnhatched")
        );
    };
    format!(
        "buddy: hatched\naction={action}\nname={name}\nspecies={}\nrarity={}\nstars={stars}\nmuted={muted}\n{}\npersistence=legacy-config\napp_state_update=unavailable\nreason={}",
        bones.species.name(),
        bones.rarity.name(),
        preview,
        t("buddy.reasonHatched")
    )
}

/// 从旧配置恢复伙伴状态。
fn restore_buddy_from_legacy_config(context: &mut CliContext) -> Result<(), CliError> {
    let Some(config_path) = buddy_config_path(context) else {
        return Ok(());
    };
    if context.config.contains_key("buddy.name") {
        restore_buddy_muted(context, &config_path)?;
        return Ok(());
    }
    let Some(companion) = read_legacy_companion_field(&config_path).map_err(config_error)? else {
        restore_buddy_muted(context, &config_path)?;
        return Ok(());
    };
    context
        .config
        .insert("buddy.name".to_string(), companion.name);
    context
        .config
        .insert("buddy.personality".to_string(), companion.personality);
    context.config.insert(
        "buddy.hatched_at".to_string(),
        companion.hatched_at.to_string(),
    );
    restore_buddy_muted(context, &config_path)
}

/// 恢复旧配置中的静音状态。
fn restore_buddy_muted(context: &mut CliContext, config_path: &Path) -> Result<(), CliError> {
    if let Some(muted) = read_legacy_companion_muted_field(config_path).map_err(config_error)? {
        context
            .config
            .insert("buddy.muted".to_string(), muted.to_string());
    }
    Ok(())
}

/// 返回伙伴配置写回路径。
fn buddy_config_path(context: &CliContext) -> Option<PathBuf> {
    context
        .runtime_config
        .loaded_files
        .first()
        .cloned()
        .or_else(|| {
            if context.workspace_root == Path::new(".") {
                None
            } else {
                Some(context.workspace_root.join(".poemrc.json"))
            }
        })
}

/// 返回伙伴配置写回路径；写操作必须能落盘，不能只修改内存快照后报告成功。
fn buddy_config_path_for_write(context: &CliContext) -> Result<PathBuf, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    buddy_config_path(context).ok_or_else(|| CliError::Config {
        reason: t("buddy.reasonWriteFailClosed").to_string(),
    })
}

/// 当前 Unix 毫秒，匹配 TS `Date.now()`。
fn current_unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// 映射配置错误。
fn config_error(error: poem_config::ConfigError) -> CliError {
    CliError::Config {
        reason: error.to_string(),
    }
}

/// 返回当前会话的伙伴用户 ID。
fn buddy_user_id(context: &CliContext) -> String {
    if let Some(user_id) = context.config.get("buddy.user_id") {
        return user_id.clone();
    }
    if let Some(config_path) = buddy_config_path(context)
        && let Some(user_id) = read_legacy_companion_user_id(&config_path)
    {
        return user_id;
    }
    "anon".to_string()
}

/// 从旧全局配置读取 TS `companionUserId()` 使用的身份字段。
///
/// TS 顺序是 `oauthAccount.accountUuid ?? userID ?? 'anon'`。这里不把解析失败升级为
/// `/buddy info` 错误；配置结构异常时保持与 TS optional chaining 相同的缺省语义。
fn read_legacy_companion_user_id(config_path: &Path) -> Option<String> {
    let source = std::fs::read_to_string(config_path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&source).ok()?;
    value
        .get("oauthAccount")
        .and_then(|account| account.get("accountUuid"))
        .and_then(|uuid| uuid.as_str())
        .filter(|uuid| !uuid.is_empty())
        .or_else(|| {
            value
                .get("userID")
                .and_then(|user_id| user_id.as_str())
                .filter(|user_id| !user_id.is_empty())
        })
        .map(ToString::to_string)
}

/// 按 TS `/buddy hatch` 的词表生成随机伙伴名。
///
/// TS 使用 `Math.random()` 分别选择 adjective/noun。Rust CLI 使用 UUID v4 作为
/// 本地随机源，只迁移同一词表和「每次 hatch 随机取两个词」的数据面语义。
fn buddy_random_name() -> String {
    let uuid = uuid::Uuid::new_v4();
    let bytes = uuid.as_bytes();
    let adjective_index = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let noun_index = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    buddy_name_from_indices(adjective_index, noun_index)
}

fn buddy_name_from_indices(adjective_index: usize, noun_index: usize) -> String {
    let adjective = BUDDY_NAME_ADJECTIVES[adjective_index % BUDDY_NAME_ADJECTIVES.len()];
    let noun = BUDDY_NAME_NOUNS[noun_index % BUDDY_NAME_NOUNS.len()];
    format!("{adjective} {noun}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_config::ResolvedConfig;

    fn temp_context(name: &str) -> CliContext {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-cli-buddy-{name}-{nonce}"));
        std::fs::create_dir_all(&root).unwrap();
        CliContext::snapshot().with_workspace_root(root)
    }

    fn temp_context_with_config(name: &str) -> CliContext {
        let mut context = temp_context(name);
        let config_path = context.workspace_root.join(".poemrc.json");
        context.runtime_config =
            ResolvedConfig::new(context.runtime_config.project.clone(), vec![config_path]);
        context
    }

    #[test]
    fn buddy_action_parse() {
        assert_eq!(BuddyAction::parse("hatch"), Some(BuddyAction::Hatch));
        assert_eq!(BuddyAction::parse("pet"), Some(BuddyAction::Pet));
        assert_eq!(BuddyAction::parse("mute"), Some(BuddyAction::Mute));
        assert_eq!(BuddyAction::parse("unmute"), Some(BuddyAction::Unmute));
        assert_eq!(BuddyAction::parse("info"), Some(BuddyAction::Info));
        assert_eq!(BuddyAction::parse("release"), Some(BuddyAction::Release));
        assert_eq!(BuddyAction::parse("unknown"), None);
    }

    #[test]
    fn buddy_default_info() {
        let mut context = CliContext::snapshot();
        let result = render_buddy(&mut context, None).unwrap();
        assert!(result.contains("buddy: unhatched"));
        assert!(result.contains("action=info"));
        assert!(result.contains("preview_species="));
        assert!(!result.contains("sessions="));
    }

    #[test]
    fn buddy_hatch_creates_session_companion() {
        let _env_lock = crate::test_env::lock();
        let mut context = temp_context_with_config("hatch");
        let output = render_buddy(&mut context, Some("hatch")).unwrap();
        assert!(output.contains("buddy: hatched"));
        assert!(output.contains("persistence=legacy-config"));
        assert!(context.config.contains_key("buddy.name"));
        let name = context.config.get("buddy.name").unwrap();
        let parts = name.split_whitespace().collect::<Vec<_>>();
        assert_eq!(parts.len(), 2);
        assert!(BUDDY_NAME_ADJECTIVES.contains(&parts[0]));
        assert!(BUDDY_NAME_NOUNS.contains(&parts[1]));
        let source = std::fs::read_to_string(context.workspace_root.join(".poemrc.json")).unwrap();
        assert!(source.contains(r#""companion""#));
        assert!(source.contains(r#""companionMuted": false"#));
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn buddy_name_indices_use_ts_hatch_word_lists() {
        assert_eq!(buddy_name_from_indices(0, 0), "Bright Spark");
        assert_eq!(buddy_name_from_indices(9, 9), "Quirky Zap");
        assert_eq!(buddy_name_from_indices(10, 10), "Bright Spark");
    }

    #[test]
    fn buddy_pet_requires_hatch_then_reports_missing_app_state_runtime() {
        let _env_lock = crate::test_env::lock();
        let mut context = temp_context_with_config("pet");
        let missing = render_buddy(&mut context, Some("pet"))
            .unwrap_err()
            .to_string();
        assert!(missing.contains("buddy: unhatched"));

        render_buddy(&mut context, Some("hatch")).unwrap();
        let error = render_buddy(&mut context, Some("pet")).unwrap_err();
        let output = error.to_string();
        assert!(output.contains("app_state_update=unavailable"));
        assert!(output.contains("companionPetAt=not_set"));
        assert!(output.contains("pet_count/xp/mood"));
        assert!(!output.contains("sessions="));
        assert!(!context.config.contains_key("buddy.pet_count"));
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn buddy_mute_and_unmute_update_session_state() {
        let _env_lock = crate::test_env::lock();
        let mut context = temp_context_with_config("mute");
        render_buddy(&mut context, Some("hatch")).unwrap();
        let muted = render_buddy(&mut context, Some("mute")).unwrap();
        assert!(muted.contains("muted=true"));
        let source = std::fs::read_to_string(context.workspace_root.join(".poemrc.json")).unwrap();
        assert!(source.contains(r#""companionMuted": true"#));
        let unmuted = render_buddy(&mut context, Some("unmute")).unwrap();
        assert!(unmuted.contains("muted=false"));
        let source = std::fs::read_to_string(context.workspace_root.join(".poemrc.json")).unwrap();
        assert!(source.contains(r#""companionMuted": false"#));
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn buddy_release_removes_legacy_companion() {
        let _env_lock = crate::test_env::lock();
        let mut context = temp_context_with_config("release");
        render_buddy(&mut context, Some("hatch")).unwrap();
        render_buddy(&mut context, Some("mute")).unwrap();

        let released = render_buddy(&mut context, Some("release")).unwrap();

        assert!(released.contains("buddy: released"));
        assert!(!context.config.contains_key("buddy.name"));
        let source = std::fs::read_to_string(context.workspace_root.join(".poemrc.json")).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert!(value.get("companion").is_none());
        assert_eq!(value["companionMuted"], true);
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn buddy_release_without_companion_is_explicit_noop() {
        let mut context = temp_context_with_config("release-missing");
        let output = render_buddy(&mut context, Some("release"))
            .unwrap_err()
            .to_string();
        assert!(output.contains("buddy: unhatched"));
        assert!(output.contains("No companion to release"));
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn buddy_restores_legacy_companion_from_config() {
        let mut context = temp_context_with_config("restore");
        let config_path = context.workspace_root.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "companion": {
    "name": "Mochi",
    "personality": "curious",
    "hatchedAt": 123,
    "bones": {"rarity": "legendary"}
  },
  "companionMuted": true
}"#,
        )
        .unwrap();

        let output = render_buddy(&mut context, Some("info")).unwrap();
        assert!(output.contains("buddy: hatched"));
        assert!(output.contains("name=Mochi"));
        assert!(output.contains("muted=true"));
        assert_eq!(
            context.config.get("buddy.hatched_at").map(String::as_str),
            Some("123")
        );
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn buddy_user_id_matches_ts_oauth_then_user_id_then_anon() {
        let context = temp_context_with_config("user-id-oauth");
        let config_path = context.workspace_root.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "oauthAccount": {"accountUuid": "oauth-uuid"},
  "userID": "legacy-user"
}"#,
        )
        .unwrap();

        assert_eq!(buddy_user_id(&context), "oauth-uuid");
        let _ = std::fs::remove_dir_all(&context.workspace_root);

        let context = temp_context_with_config("user-id-legacy");
        let config_path = context.workspace_root.join(".poemrc.json");
        std::fs::write(&config_path, r#"{"userID": "legacy-user"}"#).unwrap();

        assert_eq!(buddy_user_id(&context), "legacy-user");
        let _ = std::fs::remove_dir_all(&context.workspace_root);

        let context = temp_context_with_config("user-id-anon");
        assert_eq!(buddy_user_id(&context), "anon");
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn buddy_user_id_allows_explicit_session_override() {
        let mut context = temp_context_with_config("user-id-override");
        let config_path = context.workspace_root.join(".poemrc.json");
        std::fs::write(&config_path, r#"{"userID": "legacy-user"}"#).unwrap();
        context
            .config
            .insert("buddy.user_id".to_string(), "session-user".to_string());

        assert_eq!(buddy_user_id(&context), "session-user");
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn buddy_write_actions_respect_allow_write() {
        let mut context = temp_context_with_config("readonly");
        context.allow_write = false;
        assert!(matches!(
            render_buddy(&mut context, Some("hatch")),
            Err(CliError::PermissionDenied)
        ));
        assert!(matches!(
            render_buddy(&mut context, Some("mute")),
            Err(CliError::PermissionDenied)
        ));
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn buddy_write_actions_fail_closed_without_config_path() {
        let mut context = CliContext::snapshot();
        context.workspace_root = PathBuf::from(".");
        context.runtime_config.loaded_files.clear();

        let error = render_buddy(&mut context, Some("hatch")).unwrap_err();
        let message = error.to_string();

        assert!(message.contains("[0xP0003041]"));
        assert!(!context.config.contains_key("buddy.name"));
    }

    #[test]
    fn buddy_hatch_existing_companion_does_not_require_write_path() {
        let mut context = CliContext::snapshot();
        context.workspace_root = PathBuf::from(".");
        context.runtime_config.loaded_files.clear();
        context
            .config
            .insert("buddy.name".to_string(), "Mochi".to_string());
        context
            .config
            .insert("buddy.personality".to_string(), "curious".to_string());
        context
            .config
            .insert("buddy.hatched_at".to_string(), "123".to_string());

        let output = render_buddy(&mut context, Some("hatch")).unwrap();

        assert!(output.contains("buddy: hatched"));
        assert!(output.contains("name=Mochi"));
        assert!(!output.contains("buddy: fail-closed"));
    }

    #[test]
    fn buddy_rejects_unknown() {
        let mut context = CliContext::snapshot();
        assert!(render_buddy(&mut context, Some("unknown")).is_err());
    }
}
