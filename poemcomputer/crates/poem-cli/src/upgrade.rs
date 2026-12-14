//! 升级 CLI 命令。

use crate::browser::{ExternalOpenResult, open_browser};
use crate::{CliContext, CliError};

const UPGRADE_URL: &str = "https://poem.ai/upgrade/max";

/// 升级 URL 打开器。
pub trait UpgradeUrlOpener {
    /// 打开升级 URL。
    fn open_url(&self, url: &str) -> Result<(), String>;
}

/// 系统浏览器升级打开器。
#[derive(Debug, Default)]
pub struct SystemUpgradeUrlOpener;

impl UpgradeUrlOpener for SystemUpgradeUrlOpener {
    fn open_url(&self, url: &str) -> Result<(), String> {
        let result = open_browser(url)?;
        if result.success() {
            Ok(())
        } else {
            Err(render_open_failure(&result))
        }
    }
}

/// 渲染升级命令输出。
pub fn render_upgrade(context: &CliContext) -> Result<String, CliError> {
    render_upgrade_with_opener(context, &SystemUpgradeUrlOpener)
}

/// 使用注入 opener 渲染升级命令输出。
pub fn render_upgrade_with_opener(
    context: &CliContext,
    opener: &dyn UpgradeUrlOpener,
) -> Result<String, CliError> {
    if is_upgrade_disabled() {
        return Ok(
            "upgrade\nbrowser_opened=false\nmessage=Upgrade command is disabled.".to_string(),
        );
    }
    if is_enterprise_subscription(context) {
        return Ok(
            "upgrade\nsubscriptionType=enterprise\nbrowser_opened=false\nmessage=Upgrade is not available for enterprise subscriptions."
                .to_string(),
        );
    }
    if is_max_20x(context) {
        return Ok(
            "upgrade\nsubscriptionType=max\nrateLimitTier=default_poemai_max_20x\nbrowser_opened=false\nmessage=You are already on the highest Max subscription plan. For additional usage, run /login to switch to an API usage-billed account."
                .to_string(),
        );
    }

    match opener.open_url(UPGRADE_URL) {
        Ok(()) => Err(CliError::Config {
            reason: format!(
                "upgrade: login-runtime-required\nurl={UPGRADE_URL}\nbrowser_opened=true\nstarting_message=Starting new login following /upgrade. Exit with Ctrl-C to use existing account.\nreason=legacy TS /upgrade opens the Max upgrade page and then renders Login; Rust CLI opened the real browser URL but will not fabricate OAuth/Login success"
            ),
        }),
        Err(error) => Ok(format!(
            "upgrade\nurl={UPGRADE_URL}\nbrowser_opened=false\nbrowser_error={error}\nmessage=Failed to open browser. Please visit {UPGRADE_URL} to upgrade."
        )),
    }
}

fn is_max_20x(context: &CliContext) -> bool {
    context.config.get("subscriptionType").map(String::as_str) == Some("max")
        && context.config.get("rateLimitTier").map(String::as_str) == Some("default_poemai_max_20x")
}

fn is_enterprise_subscription(context: &CliContext) -> bool {
    context
        .config
        .get("subscriptionType")
        .map(|value| value.trim().eq_ignore_ascii_case("enterprise"))
        .unwrap_or(false)
}

fn is_upgrade_disabled() -> bool {
    std::env::var("DISABLE_UPGRADE_COMMAND")
        .ok()
        .is_some_and(|value| is_truthy_env_value(&value))
}

fn is_truthy_env_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn render_open_failure(result: &ExternalOpenResult) -> String {
    format!(
        "browser command failed: program={} args={} exit_code={}",
        result.program,
        result.args.join(" "),
        result
            .exit_code
            .map(|code| code.to_string())
            .unwrap_or_else(|| "<none>".to_string())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct RecordingOpener {
        calls: Mutex<Vec<String>>,
        result: Result<(), String>,
    }

    impl Default for RecordingOpener {
        fn default() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                result: Ok(()),
            }
        }
    }

    impl UpgradeUrlOpener for RecordingOpener {
        fn open_url(&self, url: &str) -> Result<(), String> {
            self.calls.lock().unwrap().push(url.to_string());
            self.result.clone()
        }
    }

    #[test]
    fn upgrade_opens_browser_then_fails_closed_for_login_runtime() {
        let _env = crate::test_env::lock();
        let context = CliContext::snapshot();
        let opener = RecordingOpener::default();

        let error = render_upgrade_with_opener(&context, &opener).unwrap_err();

        assert!(error.to_string().contains("browser_opened=true"));
        assert!(error
            .to_string()
            .contains("starting_message=Starting new login following /upgrade. Exit with Ctrl-C to use existing account."));
        assert!(
            error
                .to_string()
                .contains("will not fabricate OAuth/Login success")
        );
        assert_eq!(
            opener.calls.lock().unwrap().as_slice(),
            &[UPGRADE_URL.to_string()]
        );
    }

    #[test]
    fn upgrade_reports_browser_open_failure_with_url() {
        let _env = crate::test_env::lock();
        let context = CliContext::snapshot();
        let opener = RecordingOpener {
            calls: Mutex::new(Vec::new()),
            result: Err("browser unavailable".to_string()),
        };

        let output = render_upgrade_with_opener(&context, &opener).unwrap();

        assert!(output.contains("browser_opened=false"));
        assert!(output.contains("browser unavailable"));
        assert!(output.contains(UPGRADE_URL));
    }

    #[test]
    fn upgrade_does_not_open_browser_for_max_20x() {
        let _env = crate::test_env::lock();
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("subscriptionType".to_string(), "max".to_string());
        context.config.insert(
            "rateLimitTier".to_string(),
            "default_poemai_max_20x".to_string(),
        );
        let opener = RecordingOpener::default();

        let output = render_upgrade_with_opener(&context, &opener).unwrap();

        assert!(output.contains("highest Max subscription plan"));
        assert!(opener.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn upgrade_does_not_open_browser_for_enterprise_subscription() {
        let _env = crate::test_env::lock();
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("subscriptionType".to_string(), "enterprise".to_string());
        let opener = RecordingOpener::default();

        let output = render_upgrade_with_opener(&context, &opener).unwrap();

        assert!(output.contains("subscriptionType=enterprise"));
        assert!(output.contains("browser_opened=false"));
        assert!(output.contains("not available for enterprise subscriptions"));
        assert!(opener.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn upgrade_disabled_by_env_fails_closed_without_opening_browser() {
        let _env = crate::test_env::lock();
        unsafe {
            std::env::set_var("DISABLE_UPGRADE_COMMAND", "1");
        }
        let context = CliContext::snapshot();
        let opener = RecordingOpener::default();

        let output = render_upgrade_with_opener(&context, &opener).unwrap();

        assert!(output.contains("Upgrade command is disabled."));
        assert!(output.contains("browser_opened=false"));
        assert!(opener.calls.lock().unwrap().is_empty());

        unsafe {
            std::env::remove_var("DISABLE_UPGRADE_COMMAND");
        }
    }
}
