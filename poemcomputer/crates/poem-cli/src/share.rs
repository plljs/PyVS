//! 分享会话命令。

use crate::{CliContext, CliError};
use poem_i18n::t_with_params;

/// 渲染分享命令输出。
///
/// `context` 是 CLI 上下文；`session_id` 是可选会话 ID。
pub fn render_share(_context: &CliContext, session_id: Option<&str>) -> Result<String, CliError> {
    let id = session_id.unwrap_or("current");
    Err(CliError::Config {
        reason: t_with_params("cli.share.disabledStub", &[("id", id)]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_default_current_fails_closed() {
        let context = CliContext::snapshot();
        let error = render_share(&context, None).unwrap_err();
        assert!(error.to_string().contains("hidden disabled stub"));
        assert!(error.to_string().contains("FeedbackSurvey"));
    }

    #[test]
    fn share_does_not_fabricate_url() {
        let context = CliContext::snapshot();
        let error = render_share(&context, Some("session-001")).unwrap_err();
        assert!(error.to_string().contains("session_id=session-001"));
        assert!(!error.to_string().contains("https://poemai.dev/share"));
    }
}
