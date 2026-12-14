use crate::{CliContext, CliError, runtime};

const INIT_VERIFIERS_PROMPT: &str = r#"Create concise project-specific verifier skills for the user's requested scope.

Inspect the actual project manifests, existing skills, documented commands and available automation tools. Identify the relevant CLI, library, TUI, browser or service behavior before choosing a verification method. Reuse existing checks and build outputs; avoid duplicating unit tests or typechecking in a new wrapper.

Use verified commands and the actual shell syntax. Do not assume tmux, a browser driver, curl, credentials, a running server or a dedicated Verify agent exists. Ask only for missing information that changes the verifier's behavior; use AskUserQuestion only when advertised, otherwise ask in text. TodoWrite is optional when available.

Write only the requested verifier artifacts under .poem/skills/<verifier-name>/SKILL.md through advertised tools and existing permissions. Include verifier in the name as a naming convention, not a guarantee of automatic discovery or execution. Preserve existing skills and unrelated project files. Keep each skill focused on prerequisites, a small representative action, an observable expected outcome, relevant failure evidence and task-owned cleanup when needed. Do not invent successful output.

Do not install dependencies, change authentication, start unrelated services, create agent definitions or configure automatic scheduling merely to author a verifier. Document missing prerequisites and unresolved choices. Report the actual files written and checks performed; authoring a skill does not prove the application was verified."#;

/// 渲染 init-verifiers 命令输出。
///
/// 旧 TS `/init-verifiers` 是 prompt command：它让模型扫描项目、询问用户并创建 verifier
/// skills。Rust CLI 不能直接写入 `.poem/skills` 或安装验证工具来冒充该交互流程。
pub fn render_init_verifiers(
    context: &CliContext,
    instructions: Option<&str>,
) -> Result<String, CliError> {
    let instructions = instructions
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| format!("\n\n## Additional instructions from user\n\n{value}"))
        .unwrap_or_default();
    let prompt = format!("{INIT_VERIFIERS_PROMPT}{instructions}");
    runtime::run_restricted_prompt_operation(
        context,
        &prompt,
        None,
        &[],
        Some(crate::prompt_operation::PromptOperation::InitVerifiers),
    )
}
