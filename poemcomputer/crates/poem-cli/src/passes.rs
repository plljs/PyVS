use crate::{CliContext, CliError};
use poem_config::ResolvedSettingSourceKind;
use poem_config::commands::persist_legacy_passes_visit;
use poem_i18n::t;
use std::path::PathBuf;

/// Render the legacy `/passes` command boundary.
///
/// TS 命令在返回 `Passes` React 界面前会执行三项实际操作：读取全局配置、首次访问时写入
/// `hasVisitedPasses`，并记录 `tengu_guest_passes_visited`。没有这些运行时，Rust CLI 不能声称
/// JSX/账户流程已完成，因此它公开相同的决策模型，尽可能持久化首次访问副作用，
/// 然后返回真实的无头状态视图；不会声称分析或 React 界面已运行。
pub fn render_passes(context: &mut CliContext) -> Result<String, CliError> {
    let has_visited = context
        .config
        .get("hasVisitedPasses")
        .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"));
    let is_first_visit = !has_visited;
    let last_seen_remaining = context
        .config
        .get("passesLastSeenRemaining")
        .cloned()
        .unwrap_or_else(|| "unchanged".to_string());
    let cached_remaining = context
        .config
        .get("cachedRemainingPasses")
        .cloned()
        .unwrap_or_else(|| "unavailable".to_string());
    let cached_remaining_value = context
        .config
        .get("cachedRemainingPasses")
        .and_then(|value| value.parse::<u32>().ok());

    let persisted_value = if is_first_visit {
        cached_remaining.clone()
    } else {
        last_seen_remaining.clone()
    };
    let persist_status = if is_first_visit && !context.allow_write {
        "config_persisted=false\nconfig_reason=writes disabled by allow_write=false".to_string()
    } else if is_first_visit {
        match persist_passes_visit(context, cached_remaining_value) {
            Ok(Some(path)) => {
                context
                    .config
                    .insert("hasVisitedPasses".to_string(), "true".to_string());
                if let Some(remaining) = cached_remaining_value {
                    context
                        .config
                        .insert("passesLastSeenRemaining".to_string(), remaining.to_string());
                }
                format!("config_persisted=true\nconfig_path={}", path.display())
            }
            Ok(None) => {
                "config_persisted=false\nconfig_reason=no writable user settings source in current context"
                    .to_string()
            }
            Err(error) => format!("config_persisted=false\nconfig_error={error}"),
        }
    } else {
        "config_persisted=unchanged".to_string()
    };

    Ok([
        "passes".to_string(),
        "view=headless-status".to_string(),
        format!("is_first_visit={is_first_visit}"),
        format!("hasVisitedPasses={has_visited}"),
        format!("cachedRemainingPasses={cached_remaining}"),
        format!("passesLastSeenRemaining_next={persisted_value}"),
        persist_status,
        "analytics_event=not-emitted".to_string(),
        "result=ok".to_string(),
        format!("note={}", t("cli.passes.note")),
    ]
    .join("\n"))
}

fn persist_passes_visit(
    context: &CliContext,
    cached_remaining: Option<u32>,
) -> Result<Option<PathBuf>, String> {
    let Some(path) = writable_user_settings_path(context) else {
        return Ok(None);
    };
    persist_legacy_passes_visit(&path, cached_remaining).map_err(|error| error.to_string())?;
    Ok(Some(path))
}

fn writable_user_settings_path(context: &CliContext) -> Option<PathBuf> {
    context
        .runtime_config
        .settings_sources
        .iter()
        .find(|source| source.source == ResolvedSettingSourceKind::UserSettings)
        .and_then(|source| source.path.clone())
        .or_else(|| {
            std::env::var_os("POEM_CONFIG_DIR")
                .map(PathBuf::from)
                .map(|dir| dir.join("settings.json"))
        })
}

#[cfg(test)]
mod tests {
    use super::render_passes;
    use crate::CliContext;
    use poem_config::{
        ProjectConfig, ResolvedConfig, ResolvedSettingSourceKind, ResolvedSettingsSource,
    };
    use std::path::PathBuf;

    #[test]
    fn passes_first_visit_persists_legacy_config_write_without_faking_ui_success() {
        let _env = crate::test_env::lock();
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("cachedRemainingPasses".to_string(), "3".to_string());

        let message = render_passes(&mut context).unwrap();

        assert!(message.contains("passes"));
        assert!(message.contains("is_first_visit=true"));
        assert!(message.contains("passesLastSeenRemaining_next=3"));
        assert!(message.contains("config_persisted=false"));
        assert!(message.contains("analytics_event=not-emitted"));
        assert!(message.contains("result=ok"));
        assert_eq!(
            context.config.get("hasVisitedPasses").map(String::as_str),
            None
        );
        assert_eq!(context.config.get("passesLastSeenRemaining"), None);
    }

    #[test]
    fn passes_repeat_visit_does_not_plan_referral_count_overwrite_like_ts() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("hasVisitedPasses".to_string(), "true".to_string());
        context
            .config
            .insert("passesLastSeenRemaining".to_string(), "7".to_string());
        context
            .config
            .insert("cachedRemainingPasses".to_string(), "2".to_string());

        let message = render_passes(&mut context).unwrap();

        assert!(message.contains("is_first_visit=false"));
        assert!(message.contains("passesLastSeenRemaining_next=7"));
        assert!(message.contains("cachedRemainingPasses=2"));
        assert!(message.contains("config_persisted=unchanged"));
        assert_eq!(
            context
                .config
                .get("passesLastSeenRemaining")
                .map(String::as_str),
            Some("7")
        );
    }

    #[test]
    fn passes_first_visit_persists_user_settings_like_ts() {
        let dir = temp_dir("poem-cli-passes-visit");
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"unknown":{"keep":true}}"#,
        )
        .unwrap();
        let mut context = context_with_user_settings_path(&settings_path);
        context
            .config
            .insert("cachedRemainingPasses".to_string(), "4".to_string());

        let message = render_passes(&mut context).unwrap();

        assert!(message.contains("config_persisted=true"));
        assert!(message.contains("result=ok"));
        assert_eq!(
            context.config.get("hasVisitedPasses").map(String::as_str),
            Some("true")
        );
        assert_eq!(
            context
                .config
                .get("passesLastSeenRemaining")
                .map(String::as_str),
            Some("4")
        );
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["hasVisitedPasses"], true);
        assert_eq!(persisted["passesLastSeenRemaining"], 4);
        assert_eq!(persisted["unknown"]["keep"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn passes_does_not_persist_when_writes_are_disabled() {
        let dir = temp_dir("poem-cli-passes-read-only");
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, r#"{"unknown":{"keep":true}}"#).unwrap();
        let original = std::fs::read_to_string(&settings_path).unwrap();
        let mut context = context_with_user_settings_path(&settings_path);
        context.allow_write = false;

        let message = render_passes(&mut context).unwrap();

        assert!(message.contains("allow_write=false"));
        assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), original);
        assert!(!context.config.contains_key("hasVisitedPasses"));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn context_with_user_settings_path(settings_path: &std::path::Path) -> CliContext {
        let mut context = CliContext::snapshot();
        context.runtime_config = ResolvedConfig::new_with_sources(
            ProjectConfig::default(),
            vec![],
            vec![ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::UserSettings,
                ProjectConfig::default(),
                Some(settings_path.to_path_buf()),
            )],
        );
        context
    }

    fn temp_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
