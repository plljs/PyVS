use crate::browser::{ExternalOpenResult, open_browser};
use crate::{CliContext, CliError};
use poem_config::ResolvedSettingSourceKind;
use poem_config::commands::persist_legacy_u32_field;

const SLACK_APP_URL: &str = "https://slack.com/marketplace/A08SF47R6P4-poem";
const SLACK_INSTALL_COUNT_KEY: &str = "slackAppInstallCount";

/// URL 打开器。
///
/// 旧 TS `install-slack-app` 调用 `openBrowser(SLACK_APP_URL)`。Rust 命令通过该 trait
/// 注入 opener，测试不启动真实浏览器，产品运行时使用系统默认浏览器。
pub trait SlackAppUrlOpener {
    /// 打开 URL。
    fn open_url(&self, url: &str) -> Result<(), String>;
}

/// 系统默认 URL 打开器。
#[derive(Debug, Default)]
pub struct SystemSlackAppUrlOpener;

impl SlackAppUrlOpener for SystemSlackAppUrlOpener {
    fn open_url(&self, url: &str) -> Result<(), String> {
        let result = open_browser(url)?;
        if result.success() {
            Ok(())
        } else {
            Err(render_open_failure(&result))
        }
    }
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

/// 执行旧 TS `install-slack-app` 的本地业务逻辑。
///
/// 旧版行为：
/// - 记录 analytics 事件；
/// - `saveGlobalConfig` 递增 `slackAppInstallCount`；
/// - 打开 Slack Marketplace URL；
/// - 浏览器打开失败时返回包含 URL 的提示。
///
/// Rust 当前没有 analytics runtime 注入，因此不伪造 analytics success；其它本地行为
/// 按旧版真实执行。计数必须先写入 user settings，随后才打开浏览器；否则会
/// fail-closed，避免只修改内存快照或只打开浏览器却报告旧版流程完成。
pub fn render_install_slack_app(
    context: &mut CliContext,
    opener: Option<&dyn SlackAppUrlOpener>,
) -> Result<String, CliError> {
    let current_count = context
        .config
        .get(SLACK_INSTALL_COUNT_KEY)
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or_default();
    let next_count = current_count.saturating_add(1);
    let settings_path = writable_user_settings_path(context).ok_or_else(|| CliError::Config {
        reason: format!(
            "install-slack-app: fail-closed\nurl={SLACK_APP_URL}\nslackAppInstallCount_current={current_count}\nslackAppInstallCount_requested={next_count}\nconfig_persisted=false\nbrowser_opened=false\nreason=no writable TS user settings source is available; Rust CLI will not mutate only context.config or open the browser while skipping saveGlobalConfig"
        ),
    })?;
    persist_legacy_u32_field(&settings_path, SLACK_INSTALL_COUNT_KEY, next_count).map_err(
        |error| CliError::Config {
            reason: format!(
                "install-slack-app: fail-closed\nurl={SLACK_APP_URL}\nslackAppInstallCount_current={current_count}\nslackAppInstallCount_requested={next_count}\nconfig_persisted=false\nbrowser_opened=false\nconfig_error={error}"
            ),
        },
    )?;
    context
        .config
        .insert(SLACK_INSTALL_COUNT_KEY.to_string(), next_count.to_string());

    let opener = opener.unwrap_or(&SystemSlackAppUrlOpener);
    let open_result = opener.open_url(SLACK_APP_URL);

    let mut lines = Vec::new();
    lines.push("install-slack-app".to_string());
    lines.push(format!("url={SLACK_APP_URL}"));
    lines.push(format!("slackAppInstallCount={next_count}"));
    lines.push("config_persisted=true".to_string());
    lines.push(format!("config_path={}", settings_path.display()));

    match open_result {
        Ok(()) => {
            lines.push("browser_opened=true".to_string());
            lines.push(format!(
                "message={}",
                poem_i18n::t("cli.installSlackApp.opening")
            ));
        }
        Err(error) => {
            lines.push("browser_opened=false".to_string());
            lines.push(format!("browser_error={error}"));
            lines.push(format!(
                "message=Could not open browser. Visit {SLACK_APP_URL}"
            ));
        }
    }

    Ok(lines.join("\n"))
}

fn writable_user_settings_path(context: &CliContext) -> Option<std::path::PathBuf> {
    context
        .runtime_config
        .settings_sources
        .iter()
        .find(|source| source.source == ResolvedSettingSourceKind::UserSettings)
        .and_then(|source| source.path.clone())
}

#[cfg(test)]
mod tests {
    use super::{SLACK_APP_URL, SlackAppUrlOpener, render_install_slack_app};
    use crate::CliContext;
    use poem_config::{
        ProjectConfig, ResolvedConfig, ResolvedSettingSourceKind, ResolvedSettingsSource,
    };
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

    impl SlackAppUrlOpener for RecordingOpener {
        fn open_url(&self, url: &str) -> Result<(), String> {
            self.calls.lock().unwrap().push(url.to_string());
            self.result.clone()
        }
    }

    #[test]
    fn install_slack_app_fails_closed_without_user_settings_path() {
        let mut context = CliContext::snapshot();
        let opener = RecordingOpener::default();

        let error = render_install_slack_app(&mut context, Some(&opener)).unwrap_err();
        let output = error.to_string();

        assert!(opener.calls.lock().unwrap().is_empty());
        assert_eq!(context.config.get("slackAppInstallCount"), None);
        assert!(output.contains("install-slack-app: fail-closed"));
        assert!(output.contains("config_persisted=false"));
        assert!(output.contains("browser_opened=false"));
        assert!(output.contains("will not mutate only context.config"));
    }

    #[test]
    fn install_slack_app_reports_url_when_browser_open_fails() {
        let dir = temp_dir("poem-cli-install-slack-browser-fail");
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"slackAppInstallCount":0}"#,
        )
        .unwrap();
        let mut context = context_with_user_settings_path(&settings_path);
        let opener = RecordingOpener {
            calls: Mutex::new(Vec::new()),
            result: Err("browser unavailable".to_string()),
        };

        let output = render_install_slack_app(&mut context, Some(&opener)).unwrap();

        assert!(output.contains("browser_opened=false"));
        assert!(output.contains("browser unavailable"));
        assert!(output.contains("Could not open browser"));
        assert!(output.contains(SLACK_APP_URL));
        assert!(output.contains("config_persisted=true"));
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["slackAppInstallCount"], 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn install_slack_app_persists_existing_user_settings_count() {
        let dir = std::env::temp_dir().join(format!(
            "poem-cli-install-slack-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"slackAppInstallCount":4}"#,
        )
        .unwrap();
        let mut context = context_with_user_settings_path(&settings_path);
        context
            .config
            .insert("slackAppInstallCount".to_string(), "4".to_string());
        let opener = RecordingOpener::default();

        let output = render_install_slack_app(&mut context, Some(&opener)).unwrap();

        assert!(output.contains("config_persisted=true"));
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["slackAppInstallCount"], 5);
        let _ = std::fs::remove_dir_all(&dir);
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

    fn temp_dir(prefix: &str) -> std::path::PathBuf {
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
