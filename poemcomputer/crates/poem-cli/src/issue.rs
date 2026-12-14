//! Issue 管理命令。

use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};

/// 渲染 Issue 列表命令输出。
///
/// `context` 是 CLI 上下文。
pub fn render_issue_list(context: &CliContext) -> Result<String, CliError> {
    Err(CliError::Config {
        reason: t_with_params(
            "cli.issue.listFailClosed",
            &[("workspace", &context.workspace_root.display().to_string())],
        ),
    })
}

/// 渲染 Issue 创建命令输出。
///
/// `context` 是 CLI 上下文；`title` 是 Issue 标题。
pub fn render_issue_create(context: &CliContext, title: &str) -> Result<String, CliError> {
    if title.is_empty() {
        return Err(CliError::Config {
            reason: t("issue.titleRequired"),
        });
    }
    Err(CliError::Config {
        reason: t_with_params(
            "cli.issue.createFailClosed",
            &[
                ("title", title),
                ("workspace", &context.workspace_root.display().to_string()),
            ],
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_list_renders() {
        let context = CliContext::snapshot();
        let error = render_issue_list(&context).unwrap_err();
        assert!(error.to_string().contains("hidden disabled stub"));
        assert!(error.to_string().contains("will not fabricate"));
    }

    #[test]
    fn issue_create_rejects_empty() {
        let context = CliContext::snapshot();
        assert!(render_issue_create(&context, "").is_err());
    }

    #[test]
    fn issue_create_fails_closed_for_valid_title() {
        let context = CliContext::snapshot();
        let error = render_issue_create(&context, "Bug: something broke").unwrap_err();
        assert!(error.to_string().contains("title=Bug: something broke"));
        assert!(error.to_string().contains("FeedbackSurvey"));
        assert!(error.to_string().contains("will not fabricate"));
    }
}
