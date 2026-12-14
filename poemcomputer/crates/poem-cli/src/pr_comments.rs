use crate::{CliContext, CliError};

/// 渲染 pr_comments 命令输出。
///
/// `context` 是 CLI 上下文；`pr` 是可选 PR 编号。
/// 返回值展示 PR 评论。
pub fn render_pr_comments(_context: &CliContext, pr: Option<&str>) -> Result<String, CliError> {
    let suffix = pr
        .filter(|value| !value.trim().is_empty())
        .map(|value| format!(" requested_pr={}", value.trim()))
        .unwrap_or_default();
    Err(CliError::Config {
        reason: format!(
            "pr-comments command has moved to the pr-comments plugin in the legacy TS runtime; Rust CLI will not fabricate GitHub review comments.{suffix}\ninstall_hint=poem plugin install pr-comments"
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliContext;

    #[test]
    fn pr_comments_fails_closed_as_moved_to_plugin() {
        let context = CliContext::snapshot();
        let error = render_pr_comments(&context, None).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("moved to the pr-comments plugin")
        );
        assert!(
            error
                .to_string()
                .contains("install_hint=poem plugin install pr-comments")
        );
    }

    #[test]
    fn pr_comments_preserves_requested_pr_in_error_boundary() {
        let context = CliContext::snapshot();
        let error = render_pr_comments(&context, Some("123")).unwrap_err();
        assert!(error.to_string().contains("requested_pr=123"));
    }
}
