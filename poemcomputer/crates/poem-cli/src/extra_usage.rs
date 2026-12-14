//! Extra usage CLI 命令。

use crate::{CliContext, CliError};
use poem_config::ResolvedSettingSourceKind;
use poem_config::commands::persist_legacy_bool_field;
use std::path::PathBuf;

/// 渲染 `/extra-usage`。
///
/// 旧版 TS 命令是账户和计费流程，而不是静态本地报告。它会修改全局配置、使账户缓存失效、
/// 读取订阅/计费状态、调用用量和管理员请求 API，并打开浏览器。这些产品运行时提供程序
/// 尚未接入 Rust CLI 入口，因此命令会尽可能持久化首次访问副作用，随后安全失败，
/// 而不是从
/// local snapshots.
pub fn render_extra_usage(context: &mut CliContext) -> Result<String, CliError> {
    if is_extra_usage_disabled() {
        return Err(CliError::Config {
            reason: "extra-usage: disabled\nconfig_persisted=false\nreason=TS /extra-usage is not registered when DISABLE_EXTRA_USAGE_COMMAND is truthy; Rust CLI did not persist hasVisitedExtraUsage or infer billing state"
                .to_string(),
        });
    }
    if !is_overage_provisioning_allowed(context) {
        return Err(CliError::Config {
            reason: "extra-usage: unavailable\nconfig_persisted=false\nreason=TS /extra-usage is only registered when overage provisioning is allowed: account must be a Poem subscriber with supported billingType; Rust CLI did not persist hasVisitedExtraUsage or infer billing state"
                .to_string(),
        });
    }
    let has_visited = context
        .config
        .get("hasVisitedExtraUsage")
        .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"));
    let persist_status = if has_visited {
        "config_persisted=unchanged".to_string()
    } else {
        match persist_extra_usage_visit(context) {
            Ok(Some(path)) => {
                context
                    .config
                    .insert("hasVisitedExtraUsage".to_string(), "true".to_string());
                format!("config_persisted=true\nconfig_path={}", path.display())
            }
            Ok(None) => {
                "config_persisted=false\nconfig_reason=no writable user settings source in current context"
                    .to_string()
            }
            Err(error) => format!("config_persisted=false\nconfig_error={error}"),
        }
    };

    Err(CliError::Config {
        reason: format!(
            "extra-usage: fail-closed\nhasVisitedExtraUsage_current={has_visited}\n{persist_status}\ncache_invalidation=unavailable\nreason=legacy TS runExtraUsage still requires overage credit cache invalidation, auth subscription state, billing access runtime, utilization/admin-request APIs, login flow, and browser opener; Rust CLI persists hasVisitedExtraUsage when possible but will not infer billing state from config snapshots or claim a browser/admin request action"
        ),
    })
}

fn is_extra_usage_disabled() -> bool {
    std::env::var("DISABLE_EXTRA_USAGE_COMMAND")
        .ok()
        .is_some_and(|value| is_truthy_env_value(&value))
}

fn is_truthy_env_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn is_overage_provisioning_allowed(context: &CliContext) -> bool {
    let subscriber = [
        "account.isSubscriber",
        "isSubscriber",
        "poemai.subscriber",
        "poemAI.isSubscriber",
    ]
    .iter()
    .any(|key| {
        context
            .config
            .get(*key)
            .is_some_and(|value| is_truthy_env_value(value))
    });
    if !subscriber {
        return false;
    }

    context
        .config
        .get("billingType")
        .or_else(|| context.config.get("oauthAccount.billingType"))
        .is_some_and(|value| {
            matches!(
                value.trim(),
                "stripe_subscription"
                    | "stripe_subscription_contracted"
                    | "apple_subscription"
                    | "google_play_subscription"
            )
        })
}

fn persist_extra_usage_visit(context: &CliContext) -> Result<Option<PathBuf>, String> {
    let Some(path) = writable_user_settings_path(context) else {
        return Ok(None);
    };
    persist_legacy_bool_field(&path, "hasVisitedExtraUsage", true)
        .map_err(|error| error.to_string())?;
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
    use super::*;
    use crate::CliContext;
    use poem_config::{
        ProjectConfig, ResolvedConfig, ResolvedSettingSourceKind, ResolvedSettingsSource,
    };

    #[test]
    fn extra_usage_fails_closed_without_account_billing_runtime() {
        let _env =
            crate::test_env::EnvVarGuard::unset_many(&["POEM_CONFIG_DIR", "CLAUDE_CONFIG_DIR"]);
        unsafe {
            std::env::remove_var("DISABLE_EXTRA_USAGE_COMMAND");
        }
        let mut context = eligible_context();
        let error = render_extra_usage(&mut context).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("extra-usage: fail-closed"));
        assert!(message.contains("runExtraUsage"));
        assert!(message.contains("billing"));
        assert!(message.contains("config_persisted=false"));
        assert!(message.contains("will not infer"));
        assert_eq!(
            context
                .config
                .get("hasVisitedExtraUsage")
                .map(String::as_str),
            None
        );
    }

    #[test]
    fn extra_usage_persists_first_visit_like_ts_before_runtime_boundary() {
        let _env = crate::test_env::lock();
        unsafe {
            std::env::remove_var("DISABLE_EXTRA_USAGE_COMMAND");
        }
        let dir = temp_dir("poem-cli-extra-usage");
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"unknown":{"keep":true}}"#,
        )
        .unwrap();
        let mut context = eligible_context_with_user_settings_path(&settings_path);

        let message = render_extra_usage(&mut context).unwrap_err().to_string();

        assert!(message.contains("config_persisted=true"));
        assert!(message.contains("cache_invalidation=unavailable"));
        assert_eq!(
            context
                .config
                .get("hasVisitedExtraUsage")
                .map(String::as_str),
            Some("true")
        );
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["hasVisitedExtraUsage"], true);
        assert_eq!(persisted["unknown"]["keep"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn extra_usage_repeat_visit_does_not_rewrite_settings() {
        let _env = crate::test_env::lock();
        unsafe {
            std::env::remove_var("DISABLE_EXTRA_USAGE_COMMAND");
        }
        let mut context = eligible_context();
        context
            .config
            .insert("hasVisitedExtraUsage".to_string(), "true".to_string());

        let message = render_extra_usage(&mut context).unwrap_err().to_string();

        assert!(message.contains("hasVisitedExtraUsage_current=true"));
        assert!(message.contains("config_persisted=unchanged"));
    }

    #[test]
    fn extra_usage_disabled_by_env_does_not_persist_visit_flag() {
        let _env = crate::test_env::lock();
        unsafe {
            std::env::set_var("DISABLE_EXTRA_USAGE_COMMAND", "true");
        }
        let dir = temp_dir("poem-cli-extra-usage-disabled");
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, r#"{"unknown":{"keep":true}}"#).unwrap();
        let mut context = eligible_context_with_user_settings_path(&settings_path);

        let message = render_extra_usage(&mut context).unwrap_err().to_string();

        assert!(message.contains("extra-usage: disabled"));
        assert!(message.contains("config_persisted=false"));
        assert_eq!(
            context
                .config
                .get("hasVisitedExtraUsage")
                .map(String::as_str),
            None
        );
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert!(persisted.get("hasVisitedExtraUsage").is_none());
        assert_eq!(persisted["unknown"]["keep"], true);

        unsafe {
            std::env::remove_var("DISABLE_EXTRA_USAGE_COMMAND");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn extra_usage_unavailable_without_supported_billing_does_not_persist_visit_flag() {
        let _env = crate::test_env::lock();
        unsafe {
            std::env::remove_var("DISABLE_EXTRA_USAGE_COMMAND");
        }
        let dir = temp_dir("poem-cli-extra-usage-unavailable");
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, r#"{"unknown":{"keep":true}}"#).unwrap();
        let mut context = context_with_user_settings_path(&settings_path);

        let message = render_extra_usage(&mut context).unwrap_err().to_string();

        assert!(message.contains("extra-usage: unavailable"));
        assert!(message.contains("overage provisioning is allowed"));
        assert!(message.contains("config_persisted=false"));
        assert_eq!(
            context
                .config
                .get("hasVisitedExtraUsage")
                .map(String::as_str),
            None
        );
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert!(persisted.get("hasVisitedExtraUsage").is_none());
        assert_eq!(persisted["unknown"]["keep"], true);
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

    fn eligible_context() -> CliContext {
        let mut context = CliContext::snapshot();
        inject_eligibility(&mut context);
        context
    }

    fn eligible_context_with_user_settings_path(settings_path: &std::path::Path) -> CliContext {
        let mut context = context_with_user_settings_path(settings_path);
        inject_eligibility(&mut context);
        context
    }

    fn inject_eligibility(context: &mut CliContext) {
        context
            .config
            .insert("account.isSubscriber".to_string(), "true".to_string());
        context
            .config
            .insert("billingType".to_string(), "stripe_subscription".to_string());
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
