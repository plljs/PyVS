use crate::{CliContext, CliError};

pub const GITHUB_APP_INSTALL_URL: &str = "https://github.com/apps/poem";
pub const GITHUB_ACTION_SETUP_DOCS_URL: &str =
    "https://github.com/poemais/poem-code-action/blob/main/docs/setup.md";
pub const DEFAULT_SECRET_NAME: &str = "POEMAI_API_KEY";
pub const OAUTH_SECRET_NAME: &str = "POEM_CODE_OAUTH_TOKEN";

/// 渲染旧版的 `install-github-app` 安装程序边界。  
/// TS 命令是一个本地 JSX 向导。它检查 `gh --version`、`gh auth status -a`、令牌作用域、
/// 当前 GitHub 仓库、仓库管理员权限、现有工作流文件/密钥，打开 GitHub App 安装 URL，
/// 并最终通过 `gh api` 写入密钥/工作流文件，然后打开一个比较 PR URL。Rust 暴露该真实状态机，
/// 并且在没有交互式 GitHub/浏览器/写入运行时的情况下拒绝将安装标记为完成。
pub fn render_install_github_app(
    context: &CliContext,
    args: &[String],
) -> Result<String, CliError> {
    let disabled = context
        .config
        .get("DISABLE_INSTALL_GITHUB_APP_COMMAND")
        .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"));
    let existing_api_key = context
        .config
        .get("ANTHROPIC_API_KEY")
        .or_else(|| context.config.get("POEMAI_API_KEY"))
        .is_some_and(|value| !value.trim().is_empty());
    let anthropic_auth_enabled = context
        .config
        .get("ANTHROPIC_AUTH_ENABLED")
        .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"));
    let selected_api_key_option = if existing_api_key {
        "existing"
    } else if anthropic_auth_enabled {
        "oauth"
    } else {
        "new"
    };

    let mut lines = vec![
        "install-github-app".to_string(),
        "legacy_type=local-jsx".to_string(),
        format!("enabled={}", !disabled),
        "initial_step=check-gh".to_string(),
        "selectedRepoName=".to_string(),
        "currentRepo=".to_string(),
        "useCurrentRepo=false".to_string(),
        format!("useExistingKey={existing_api_key}"),
        format!("selectedApiKeyOption={selected_api_key_option}"),
        format!("secretName={DEFAULT_SECRET_NAME}"),
        "useExistingSecret=true".to_string(),
        "workflowExists=false".to_string(),
        "selectedWorkflows=poem,poem-review".to_string(),
        "authType=api_key".to_string(),
        format!("install_url={GITHUB_APP_INSTALL_URL}"),
        format!("manual_setup_url={GITHUB_ACTION_SETUP_DOCS_URL}"),
        "required_check=gh --version".to_string(),
        "required_check=gh auth status -a".to_string(),
        "required_scope=repo".to_string(),
        "required_scope=workflow".to_string(),
        "required_repo_permission=admin".to_string(),
        format!("default_secret={DEFAULT_SECRET_NAME}"),
        format!("oauth_secret={OAUTH_SECRET_NAME}"),
        "workflow_file=.github/workflows/poem.yml".to_string(),
        "workflow_file=.github/workflows/poem-code-review.yml".to_string(),
        "branch_name_template=add-poem-github-actions-<timestamp>".to_string(),
        "compare_pr_url=https://github.com/<repo>/compare/<default>...<branch>?quick_pull=1&title=<encoded>&body=<encoded>".to_string(),
        "global_config_counter=githubActionSetupCount".to_string(),
        "analytics_event=tengu_install_github_app_started".to_string(),
        "analytics_event=tengu_install_github_app_step_completed".to_string(),
        "analytics_event=tengu_setup_github_actions_started".to_string(),
        "analytics_event=tengu_setup_github_actions_completed".to_string(),
    ];
    if !args.is_empty() {
        lines.push(format!("args={}", args.join(" ")));
    }
    if disabled {
        lines.push("result=disabled".to_string());
        lines.push(
            "reason=legacy isEnabled returned false because DISABLE_INSTALL_GITHUB_APP_COMMAND is truthy"
                .to_string(),
        );
    } else {
        lines.push("result=fail-closed".to_string());
        lines.push(format!(
            "reason={}",
            poem_i18n::t("cli.installGithubApp.failClosedReason")
        ));
    }

    Err(CliError::Config {
        reason: lines.join("\n"),
    })
}

#[cfg(test)]
mod tests {
    use super::render_install_github_app;
    use crate::CliContext;

    #[test]
    fn install_github_app_models_legacy_initial_state_without_fake_success() {
        let context = CliContext::snapshot();
        let message = render_install_github_app(&context, &[])
            .unwrap_err()
            .to_string();

        assert!(message.contains("install-github-app"));
        assert!(message.contains("initial_step=check-gh"));
        assert!(message.contains("install_url=https://github.com/apps/poem"));
        assert!(message.contains("selectedWorkflows=poem,poem-review"));
        assert!(message.contains("required_scope=repo"));
        assert!(message.contains("required_scope=workflow"));
        assert!(message.contains("workflow_file=.github/workflows/poem.yml"));
        assert!(message.contains("branch_name_template=add-poem-github-actions-<timestamp>"));
        assert!(message.contains("global_config_counter=githubActionSetupCount"));
        assert!(message.contains("compare PR URL opening"));
        assert!(message.contains("result=fail-closed"));
        assert!(message.contains("will not report GitHub App installation"));
    }

    #[test]
    fn install_github_app_honors_legacy_disable_env_boundary() {
        let mut context = CliContext::snapshot();
        context.config.insert(
            "DISABLE_INSTALL_GITHUB_APP_COMMAND".to_string(),
            "true".to_string(),
        );

        let message = render_install_github_app(&context, &[])
            .unwrap_err()
            .to_string();

        assert!(message.contains("enabled=false"));
        assert!(message.contains("result=disabled"));
        assert!(message.contains("legacy isEnabled returned false"));
    }
}
