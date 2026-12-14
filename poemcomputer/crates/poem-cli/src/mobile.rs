//! 移动应用命令。

use crate::{CliContext, CliError};

const IOS_APP_STORE_URL: &str = "https://apps.apple.com/app/poem-by-poemai/id6473753684";
const ANDROID_PLAY_STORE_URL: &str =
    "https://play.google.com/store/apps/details?id=com.poemai.poem";

/// 渲染移动应用命令输出。
///
/// `context` 是 CLI 上下文；`action` 是解析器保留下来的额外参数。旧版 TS
/// `/mobile`、`/ios`、`/android` 是 `MobileQRCode` React/Ink 面板，`call(onDone)`
/// 不读取参数；它不是移动端连接或配对 API。
pub fn render_mobile(_context: &CliContext, action: Option<&str>) -> Result<String, CliError> {
    let ignored_args = action.unwrap_or("<none>");
    Ok(format!(
        "mobile: app-links\naliases=ios,android\nview=headless\nignored_args={ignored_args}\nios_url={IOS_APP_STORE_URL}\nandroid_url={ANDROID_PLAY_STORE_URL}\nresult=ok"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_default_status() {
        let context = CliContext::snapshot();
        let output = render_mobile(&context, None).unwrap();
        assert!(output.contains("ignored_args=<none>"));
        assert!(output.contains("view=headless"));
        assert!(output.contains(IOS_APP_STORE_URL));
        assert!(output.contains(ANDROID_PLAY_STORE_URL));
        assert!(output.contains("result=ok"));
    }

    #[test]
    fn mobile_ignores_pair_argument_like_ts_call_signature() {
        let context = CliContext::snapshot();
        let output = render_mobile(&context, Some("pair")).unwrap();
        assert!(output.contains("ignored_args=pair"));
        assert!(!output.contains("paired=true"));
    }

    #[test]
    fn mobile_ignores_unknown_argument_like_ts() {
        let context = CliContext::snapshot();
        let output = render_mobile(&context, Some("unknown")).unwrap();
        assert!(output.contains("ignored_args=unknown"));
        assert!(output.contains("mobile: app-links"));
    }
}
