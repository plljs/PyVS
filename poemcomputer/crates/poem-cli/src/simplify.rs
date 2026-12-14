//! Scoped cleanup command, using the native model/tool loop.
use crate::{CliContext, CliError, prompt_operation::PromptOperation, runtime};

pub fn render_simplify(context: &CliContext, scope: Option<&str>) -> Result<String, CliError> {
    let input = serde_json::json!({"operation":"simplify","requested_scope":scope,
        "default_scope":"current local changed code; inspect staged and unstaged diffs and relevant untracked files"});
    let prompt = format!(
        "Run the native simplify workflow for this explicit command. Use the supplied scope or the default changed-code scope. Verify the actual repository, refs and relevant files before forming findings; do not assume HEAD, a parent commit or a main branch exists. Review reuse, simplification, efficiency and abstraction level; apply only justified cleanup that preserves intended behavior. Preserve unrelated changes. Use native tools and permissions; do not claim a diff, delegation, edit or check happened before observing its result. Command parameters:\n{input}"
    );
    runtime::run_restricted_prompt_operation(
        context,
        &prompt,
        None,
        &[],
        Some(PromptOperation::Simplify),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prompt_simplify_shared_command_reaches_native_model_without_permission_expansion() {
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "deepseek-v3"] {
            let root = tempfile::tempdir().unwrap();
            let payload = format!(
                "data: {}\n\ndata: [DONE]\n\n",
                json!({"choices":[{"index":0,"delta":{"role":"assistant","content":"native simplify reply"},"finish_reason":"stop"}]})
            );
            let (endpoint, server) =
                crate::memos_openai_runtime::stream_http_tests::server(payload);
            let mut context =
                CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
                    .with_workspace_root(root.path());
            crate::memos_openai_runtime::tests::select_api(&mut context, &endpoint, model);
            context.capability_policy = Some(crate::command::AgentCapabilityPolicy {
                allowed_tools: Some(vec![
                    "Read".into(),
                    "Grep".into(),
                    "Glob".into(),
                    "Edit".into(),
                ]),
                disallowed_tools: Vec::new(),
                allowed_skills: None,
                allowed_mcp_servers: None,
            });
            let rules = context.runtime_config.project.permissions.allow.clone();
            let output = crate::command_kernel::execute_host(
                &mut context,
                "simplify",
                &["src/main.rs".into()],
            )
            .unwrap();
            assert!(output.contains("native simplify reply"));
            let wire = server.join().unwrap();
            let body: serde_json::Value =
                serde_json::from_str(wire.rsplit("\r\n\r\n").next().unwrap()).unwrap();
            assert_eq!(body["model"], model);
            assert!(wire.contains("agent-prompt-simplify-unavailable-agent-inline-mode.md"));
            assert!(!wire.contains("agent-prompt-simplify-slash-command.md"));
            assert!(wire.contains("src/main.rs"));
            assert_eq!(context.runtime_config.project.permissions.allow, rules);
        }
    }
}
