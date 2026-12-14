//! 隐私设置命令。

use crate::{CliContext, CliError};

const PRIVACY_SETTINGS_GAP: &str = "privacy-settings requires the TS Grove privacy runtime: isQualifiedForGrove, getGroveSettings, getGroveNoticeConfig, GroveDialog/PrivacySettingsDialog, settings re-fetch, and analytics logging";
const FALLBACK_MESSAGE: &str =
    "Review and manage your privacy settings at https://poem.ai/settings/data-privacy-controls";

/// 渲染隐私设置命令输出。
///
/// 旧版命令不是 permissionMode 状态查看器：它调用 Grove API 并打开 React/Ink 隐私对话框。
/// Rust 当前没有这套网络/API/UI runtime，因此不能把本地权限模式冒充为隐私设置状态。
pub fn render_privacy_settings(
    context: &CliContext,
    action: Option<&str>,
) -> Result<String, CliError> {
    let ignored_args = action.unwrap_or("<none>");
    if !is_consumer_subscriber(context) {
        return Ok(format!(
            "privacy-settings\nlegacy_type=local-jsx\nconsumer_only=true\nignored_args={ignored_args}\nenabled=false\nresult=unavailable\nreason=TS /privacy-settings is only registered for consumer subscribers (pro/max); Rust CLI did not call Grove APIs or return privacy fallback guidance for an ineligible account"
        ));
    }
    Ok(format!(
        "privacy-settings\nlegacy_type=local-jsx\nconsumer_only=true\nignored_args={ignored_args}\nqualified=not-checked\nsettings_api=not-called\nnotice_config_api=not-called\nfallback_message={FALLBACK_MESSAGE}\nresult=fallback-guidance\nboundary={PRIVACY_SETTINGS_GAP}; Rust CLI will not report or mutate Grove privacy settings from permissionMode/config snapshots"
    ))
}

fn is_consumer_subscriber(context: &CliContext) -> bool {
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
            .is_some_and(|value| is_truthy_value(value))
    });
    let consumer_plan = context
        .config
        .get("subscriptionType")
        .is_some_and(|value| matches!(value.trim(), "max" | "pro"));
    subscriber && consumer_plan
}

fn is_truthy_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_default_fails_closed_without_grove_runtime() {
        let context = consumer_context();
        let output = render_privacy_settings(&context, None).unwrap();
        assert!(output.contains("legacy_type=local-jsx"));
        assert!(output.contains("ignored_args=<none>"));
        assert!(output.contains("fallback_message=Review and manage your privacy settings"));
        assert!(output.contains("Grove"));
        assert!(!output.contains("privacy: status"));
    }

    #[test]
    fn privacy_status_does_not_fake_permission_mode_as_privacy_state() {
        let mut context = consumer_context();
        context.config.insert(
            "permissionMode".to_string(),
            "bypassPermissions".to_string(),
        );

        let output = render_privacy_settings(&context, Some("status")).unwrap();

        assert!(output.contains("result=fallback-guidance"));
        assert!(output.contains("permissionMode/config snapshots"));
        assert!(output.contains("ignored_args=status"));
        assert!(!output.contains("bypassPermissions"));
    }

    #[test]
    fn privacy_ignores_unknown_argument_like_ts_call_signature() {
        let context = consumer_context();
        let output = render_privacy_settings(&context, Some("unknown")).unwrap();
        assert!(output.contains("ignored_args=unknown"));
        assert!(output.contains(FALLBACK_MESSAGE));
    }

    #[test]
    fn privacy_unavailable_for_non_consumer_subscriber_like_ts_registry_gate() {
        let context = CliContext::snapshot();
        let output = render_privacy_settings(&context, None).unwrap();

        assert!(output.contains("enabled=false"));
        assert!(output.contains("result=unavailable"));
        assert!(output.contains("only registered for consumer subscribers"));
        assert!(!output.contains(FALLBACK_MESSAGE));
    }

    fn consumer_context() -> CliContext {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("account.isSubscriber".to_string(), "true".to_string());
        context
            .config
            .insert("subscriptionType".to_string(), "pro".to_string());
        context
    }
}
