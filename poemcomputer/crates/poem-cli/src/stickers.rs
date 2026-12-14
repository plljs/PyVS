//! 贴纸命令。

use crate::browser::{ExternalOpenResult, open_browser};
use crate::{CliContext, CliError};

const STICKERS_URL: &str = "https://www.stickermule.com/claudecode";

/// 贴纸 URL 打开器。
pub trait StickersUrlOpener {
    /// 打开贴纸页面。
    fn open_url(&self, url: &str) -> Result<(), String>;
}

/// 系统浏览器贴纸 URL 打开器。
#[derive(Debug, Default)]
pub struct SystemStickersUrlOpener;

impl StickersUrlOpener for SystemStickersUrlOpener {
    fn open_url(&self, url: &str) -> Result<(), String> {
        let result = open_browser(url)?;
        if result.success() {
            Ok(())
        } else {
            Err(render_open_failure(&result))
        }
    }
}

/// 渲染贴纸命令输出。
///
/// `context` 是 CLI 上下文；`action` 是可选操作。
pub fn render_stickers(context: &CliContext, action: Option<&str>) -> Result<String, CliError> {
    render_stickers_with_opener(context, action, &SystemStickersUrlOpener)
}

/// 使用注入 opener 渲染贴纸命令输出。
pub fn render_stickers_with_opener(
    _context: &CliContext,
    action: Option<&str>,
    opener: &dyn StickersUrlOpener,
) -> Result<String, CliError> {
    render_open_stickers(action, opener)
}

fn render_open_stickers(
    action: Option<&str>,
    opener: &dyn StickersUrlOpener,
) -> Result<String, CliError> {
    let ignored_args = action.unwrap_or("<none>");
    match opener.open_url(STICKERS_URL) {
        Ok(()) => Ok(format!(
            "stickers\nlegacy_type=local\nsupports_non_interactive=false\nignored_args={ignored_args}\nurl={STICKERS_URL}\nbrowser_opened=true\nmessage=Opening sticker page..."
        )),
        Err(error) => Ok(format!(
            "stickers\nlegacy_type=local\nsupports_non_interactive=false\nignored_args={ignored_args}\nurl={STICKERS_URL}\nbrowser_opened=false\nbrowser_error={error}\nmessage=Failed to open browser. Visit {STICKERS_URL}"
        )),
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

    impl StickersUrlOpener for RecordingOpener {
        fn open_url(&self, url: &str) -> Result<(), String> {
            self.calls.lock().unwrap().push(url.to_string());
            self.result.clone()
        }
    }

    #[test]
    fn stickers_default_opens_sticker_page() {
        let context = CliContext::snapshot();
        let opener = RecordingOpener::default();

        let output = render_stickers_with_opener(&context, None, &opener).unwrap();

        assert!(output.contains("legacy_type=local"));
        assert!(output.contains("supports_non_interactive=false"));
        assert!(output.contains("ignored_args=<none>"));
        assert!(output.contains("browser_opened=true"));
        assert!(output.contains("Opening sticker page"));
        assert_eq!(
            opener.calls.lock().unwrap().as_slice(),
            &[STICKERS_URL.to_string()]
        );
    }

    #[test]
    fn stickers_ignores_arguments_like_ts_call_signature() {
        let context = CliContext::snapshot();
        let opener = RecordingOpener::default();

        let output = render_stickers_with_opener(&context, Some("random"), &opener).unwrap();

        assert!(output.contains("ignored_args=random"));
        assert!(output.contains(STICKERS_URL));
    }

    #[test]
    fn stickers_unknown_argument_is_ignored_like_ts() {
        let context = CliContext::snapshot();
        let opener = RecordingOpener::default();
        let output = render_stickers_with_opener(&context, Some("unknown"), &opener).unwrap();
        assert!(output.contains("ignored_args=unknown"));
        assert_eq!(
            opener.calls.lock().unwrap().as_slice(),
            &[STICKERS_URL.to_string()]
        );
    }

    #[test]
    fn stickers_reports_browser_failure_with_url() {
        let context = CliContext::snapshot();
        let opener = RecordingOpener {
            calls: Mutex::new(Vec::new()),
            result: Err("browser unavailable".to_string()),
        };

        let output = render_stickers_with_opener(&context, None, &opener).unwrap();

        assert!(output.contains("browser_opened=false"));
        assert!(output.contains("browser unavailable"));
        assert!(output.contains(STICKERS_URL));
    }
}
