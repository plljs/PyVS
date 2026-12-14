//! 反馈命令。

use crate::{CliContext, CliError};
use poem_api::ModelProvider;
use poem_i18n::t;
use poem_protocol::{Message, MessageRole, QueryEvent, SessionId};

/// 渲染反馈命令输出。
///
/// `context` 是 CLI 上下文；`action` 是可选操作。
pub fn render_feedback(context: &CliContext, action: Option<&str>) -> Result<String, CliError> {
    let action = action.unwrap_or("open");
    let mut parts = action.splitn(2, char::is_whitespace);
    if parts.next() == Some("draft") {
        let description = parts.next().unwrap_or_default().trim();
        if description.is_empty() {
            return Err(CliError::InvalidInput {
                reason: t("cli.feedback.draftNeedsDescription"),
            });
        }
        let model = context
            .runtime_config
            .project
            .api
            .model
            .as_deref()
            .unwrap_or_else(|| poem_utils::model_registry::default_model_id());
        let provider = crate::runtime::build_http_provider_for_model(context, model)
            .ok_or_else(|| CliError::Config {
                reason: t("cli.feedback.draftNeedsProvider"),
            })?
            .with_network_guard(crate::runtime::model_api_network_guard(context));
        let facts = poem_agent::builtin_prompt_catalog::PromptContext::default()
            .fact("operation:feedback_draft");
        let guidance = poem_agent::builtin_prompt_catalog::scenario_with_context(
            provider.model(),
            "feedback_draft",
            &facts,
        );
        let role = &poem_agent::builtin_prompts::for_model(provider.model()).role;
        let input = serde_json::json!({"version":env!("CARGO_PKG_VERSION"),"description":poem_secrets::sanitize(description)});
        let request = poem_api::ModelRequest::new(SessionId::generated(), provider.model(),
            vec![Message::text(MessageRole::User, format!("Prepare a feedback draft from this supplied JSON data only:\n{input}"))])
            .map_err(|error| CliError::Config { reason:error.to_string() })?
            .with_system_prompt(format!("{role}\n\n{guidance}\n\nNative feedback output contract: return only the public draft. Use only the supplied description and version; do not infer other session context. No tools, collection, persistence, queue or submission is available."))
            .with_query_source("feedback_draft").with_non_interactive_session(true)
            .with_append_system_prompt(false).with_mcp_tools(Vec::new());
        let response = provider
            .stream_message(request)
            .map_err(|error| CliError::Config {
                reason: error.to_string(),
            })?;
        if matches!(
            response.stop_reason.as_deref(),
            Some("max_tokens" | "length" | "tool_use" | "tool_calls")
        ) {
            return Err(CliError::Config {
                reason: t("cli.feedback.draftIncomplete"),
            });
        }
        let mut draft = String::new();
        let mut deltas = String::new();
        for event in response.events {
            match event {
                QueryEvent::Message { message } if message.role == MessageRole::Assistant => {
                    draft.push_str(&message.text_content())
                }
                QueryEvent::AssistantDelta { text } => deltas.push_str(&text),
                QueryEvent::Error { message, .. } => {
                    return Err(CliError::Config { reason: message });
                }
                _ => {}
            }
        }
        if draft.is_empty() {
            draft = deltas;
        }
        if draft.trim().is_empty() {
            return Err(CliError::Config {
                reason: t("cli.feedback.draftNoText"),
            });
        }
        return Ok(format!(
            "feedback: draft only (not saved or submitted)\n\n{draft}"
        ));
    }
    match action {
        "status" => Err(CliError::Config {
            reason: t("cli.feedback.statusUnsupported"),
        }),
        description => Err(CliError::Config {
            reason: render_feedback_fail_closed(description),
        }),
    }
}

fn render_feedback_fail_closed(initial_description: &str) -> String {
    let initial_description = if initial_description == "open" {
        ""
    } else {
        initial_description
    };
    format!(
        "feedback: fail-closed\naction=open\nalias=bug\ninitial_description_present={}\nrequires=FeedbackReactComponent,policy_allow_product_feedback,privacy_level,OAuthAuthHeaders,feedback_api,redaction,transcript_collection,subagent_transcripts,github_issue_url,browser_open\nreason=TS /feedback and /bug render the interactive Feedback component and submit to https://api.anthropic.com/api/poemai_cli_feedback after policy/privacy/OAuth checks; Rust CLI will not fabricate a submitted feedback id, GitHub issue URL, browser open, transcript upload, or analytics event without that runtime",
        !initial_description.trim().is_empty()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_default_opens_component_fail_closed() {
        let context = CliContext::snapshot();
        let error = render_feedback(&context, None).unwrap_err();
        assert!(error.to_string().contains("action=open"));
        assert!(error.to_string().contains("FeedbackReactComponent"));
        assert!(error.to_string().contains("will not fabricate"));
    }

    #[test]
    fn feedback_report_text_is_initial_description_not_fake_submission() {
        let context = CliContext::snapshot();
        let error = render_feedback(&context, Some("report crash on enter")).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("action=open"));
        assert!(message.contains("initial_description_present=true"));
        assert!(message.contains("feedback_api"));
        assert!(
            render_feedback(&context, Some("draft "))
                .unwrap_err()
                .to_string()
                .contains("requires a description")
        );
        assert!(
            matches!(crate::parse_cli_args(["poem","feedback","draft","repro crash on enter"]).unwrap().command,
            crate::CliCommand::Feedback { action:Some(action) } if action == "draft repro crash on enter")
        );
    }

    #[test]
    fn feedback_draft_uses_actual_model_without_collecting_main_session_or_submitting() {
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "deepseek-v3"] {
            let payload = format!(
                "data: {}\n\ndata: [DONE]\n\n",
                serde_json::json!({
                "choices":[{"index":0,"delta":{"role":"assistant","content":"**What happened:** supplied crash on enter."},"finish_reason":"stop"}]})
            );
            let (endpoint, server) =
                crate::memos_openai_runtime::stream_http_tests::server(payload);
            let root = tempfile::tempdir().unwrap();
            std::fs::write(
                root.path().join("POEMAI.md"),
                "private-workspace-instruction-must-not-escape",
            )
            .unwrap();
            let mut context = CliContext::snapshot();
            context.workspace_root = root.path().to_path_buf();
            context.runtime_config.project.api.base_url = Some(endpoint);
            context.runtime_config.project.api.api_key = Some("feedback-fixture-key".into());
            context.runtime_config.project.api.model = Some(model.into());
            context.runtime_config.project.api.provider = Some("openai".into());
            context.runtime_config.project.api.format = "openai".into();
            context.runtime_config.project.api.retry_count = Some(0);
            context.runtime_config.project.api.timeout_ms = Some(5_000);
            context.runtime_config.project.session.system_prompt =
                Some("private-main-session-must-not-escape".into());
            let output = crate::command_kernel::execute_host(
                &mut context,
                "feedback",
                &["draft".into(), "repro crash on enter".into()],
            )
            .unwrap();
            let wire = server.join().unwrap();
            let body: serde_json::Value =
                serde_json::from_str(wire.split_once("\r\n\r\n").unwrap().1).unwrap();
            assert_eq!(body["model"], model);
            assert!(
                body.get("tools")
                    .is_none_or(|tools| tools.as_array().is_some_and(Vec::is_empty))
            );
            assert_eq!(
                wire.matches("tool-description-sendfeedback-drafting-guidance.md")
                    .count(),
                1
            );
            assert!(wire.contains("repro crash on enter"));
            assert!(!wire.contains("private-workspace-instruction-must-not-escape"));
            assert!(!wire.contains("private-main-session-must-not-escape"));
            assert!(!wire.contains("Observed host facts and candidate paths"));
            assert!(output.contains("draft only (not saved or submitted)"));
            assert_eq!(
                output
                    .matches("**What happened:** supplied crash on enter.")
                    .count(),
                1
            );
            assert!(
                poem_agent::builtin_prompt_catalog::scenario(model, "feedback_draft").is_empty()
            );
            assert!(
                !poem_config::cache_migration::workspace_state_directory(root.path())
                    .join("sessions")
                    .exists()
            );
            assert!(!root.path().join(".poemai/feedback").exists());
        }
    }

    #[test]
    fn feedback_status_is_audit_only_not_ts_subcommand() {
        let context = CliContext::snapshot();
        let error = render_feedback(&context, Some("status")).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("TS /feedback has no status subcommand")
        );
    }
}
