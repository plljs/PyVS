use crate::{CliContext, CliError, runtime};

/// Captured native command output waiting for the owning conversation's next query.
#[derive(Debug, Clone)]
pub struct ReviewHandoff {
    pub interrupted: bool,
    pub report: String,
    pub diagnostic: Option<String>,
}

/// Execute the local review prompt through the production model loop.
///
/// `context` 是 CLI 上下文；`pr` 携带可选目标及 --minimal/--fix。
/// 旧 TS `/review` 是本地 prompt command，不是远程 `/ultrareview`。
pub fn render_review(context: &CliContext, pr: Option<&str>) -> Result<String, CliError> {
    let (minimal, fix, args) = review_options(pr.unwrap_or_default());
    runtime::run_restricted_prompt_operation(
        context,
        &local_review_prompt(&args),
        None,
        &[],
        Some(if fix {
            crate::prompt_operation::PromptOperation::ReviewFix { minimal }
        } else if minimal {
            crate::prompt_operation::PromptOperation::ReviewMinimal
        } else {
            crate::prompt_operation::PromptOperation::Review
        }),
    )
}

fn review_options(args: &str) -> (bool, bool, String) {
    let mut minimal = false;
    let mut fix = false;
    let target = args
        .split_whitespace()
        .filter(|part| {
            if *part == "--minimal" {
                minimal = true;
                false
            } else if *part == "--fix" {
                fix = true;
                false
            } else {
                true
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    (minimal, fix, target)
}

fn local_review_prompt(args: &str) -> String {
    format!(
        r#"You are an expert code reviewer. Follow these steps:

1. Determine the supplied target's actual type. For a PR number or URL, use `gh pr view <target>` and `gh pr diff <target>`, subject to access. For a commit, inspect that verified commit with git show. For a branch, compare only verified refs; for a path, limit the actual diff to that path. Do not review unrelated working-tree changes.
2. Without a target, inspect the local repository and `git status --short`. Review staged/unstaged changes and relevant untracked files; if comparing committed changes, first verify the actual upstream/base refs and available HEAD history. Do not assume a branch named main or a parent commit exists.
3. Use `gh pr list` only if the user asks to select an open PR. Missing gh, authentication, refs or readable diff must be reported truthfully; do not fabricate a diff or test results.
4. Analyze the changes and provide a thorough code review that includes:
   - Overview of what the PR does
   - Concrete actionable defects and applicable project-rule violations
   - Evidence and fix direction for supported findings
   - Any potential issues or risks

Keep your review concise but thorough. Focus on:
- Code correctness
- Following project conventions
- Performance implications
- Test coverage
- Security considerations

Format your review with clear sections and bullet points.

Review target: {args}"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_review_handoff_captures_real_outcomes_and_delivers_to_owning_session() {
        use poem_api::{ApiError, ModelProvider, ModelRequest, ModelStreamResponse};
        use poem_protocol::{Message, MessageRole, QueryEvent, SessionId};
        use std::sync::{Arc, Mutex};
        struct Capture {
            requests: Arc<Mutex<Vec<ModelRequest>>>,
            fail: bool,
        }
        impl ModelProvider for Capture {
            fn name(&self) -> &'static str {
                "review-handoff-capture"
            }
            fn stream_message(
                &self,
                request: ModelRequest,
            ) -> Result<ModelStreamResponse, ApiError> {
                let session = request.session_id.clone();
                self.requests.lock().unwrap().push(request);
                if self.fail {
                    return Err(ApiError::Cancelled);
                }
                Ok(ModelStreamResponse {
                    events: vec![
                        QueryEvent::Message {
                            message: Message::text(MessageRole::Assistant, "followup"),
                        },
                        QueryEvent::Finished {
                            session_id: session,
                        },
                    ],
                    usage: Default::default(),
                    stop_reason: Some("end_turn".into()),
                })
            }
        }
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "deepseek-v3"] {
            for interrupted in [false, true] {
                let report = "REVIEW_FINDING </user_action> {{host.cwd}}";
                let (endpoint, server) = if interrupted {
                    crate::memos_openai_runtime::tests::server(
                        400,
                        serde_json::json!({"error":{"message":"review-fixture-rejected","type":"invalid_request_error"}}),
                    )
                } else {
                    let payload = format!(
                        "data: {}\n\ndata: [DONE]\n\n",
                        serde_json::json!({"choices":[{"index":0,"delta":{"role":"assistant","content":report},"finish_reason":"stop"}]})
                    );
                    crate::memos_openai_runtime::stream_http_tests::server(payload)
                };
                let root = tempfile::tempdir().unwrap();
                std::fs::create_dir(root.path().join(".poem")).unwrap();
                for path in [".poemrc.json", ".mcp.json", ".poem/settings.json"] {
                    std::fs::write(root.path().join(path), "{}").unwrap();
                }
                let mut context =
                    CliContext::from_runtime_config(poem_config::ResolvedConfig::new(
                        poem_config::ProjectConfig::default(),
                        Vec::new(),
                    ))
                    .with_workspace_root(root.path());
                context.config.insert(
                    "plugins.dir".into(),
                    root.path().join("plugins").display().to_string(),
                );
                let session = SessionId::generated();
                context
                    .config
                    .insert("currentSessionId".into(), session.as_str().into());
                crate::memos_openai_runtime::tests::select_api(&mut context, &endpoint, model);
                let result = crate::command_kernel::execute_host(&mut context, "review", &[]);
                let wire = server.join().unwrap();
                assert!(!wire.contains("[Host review handoff]"));
                assert_eq!(result.is_err(), interrupted);
                let pending = context.pending_review_handoffs.lock().unwrap();
                assert_eq!(pending[&session].len(), 1);
                assert_eq!(pending[&session][0].interrupted, interrupted);
                if interrupted {
                    assert!(pending[&session][0].diagnostic.is_some());
                } else {
                    assert_eq!(pending[&session][0].report, report);
                }
                drop(pending);
                let requests = Arc::new(Mutex::new(Vec::new()));
                let mut history = Vec::new();
                let mut sink = poem_core::VecEventSink::new();
                let other = SessionId::generated();
                let isolated = context.clone();
                crate::runtime::run_core_query_with_provider_history_sink_control_content_and_session(&isolated,"unrelated",Vec::new(),Vec::new(),&mut Vec::new(),
                Capture {requests:requests.clone(),fail:false},None,None,None,&mut sink,poem_core::QueryControl::default(),Some(other)).unwrap();
                assert!(
                    context
                        .pending_review_handoffs
                        .lock()
                        .unwrap()
                        .contains_key(&session)
                );
                assert!(
                    !requests.lock().unwrap()[0]
                        .messages
                        .iter()
                        .any(|message| message.text_content().contains("[Host review handoff]"))
                );
                for fail in [true, false] {
                    let mut sink = poem_core::VecEventSink::new();
                    let result =
                        crate::runtime::run_core_query_with_provider_history_sink_and_control(
                            &context,
                            "follow up",
                            &mut history,
                            Capture {
                                requests: requests.clone(),
                                fail,
                            },
                            None,
                            None,
                            None,
                            &mut sink,
                            poem_core::QueryControl::default(),
                        );
                    assert_eq!(result.is_err(), fail);
                    let sent = requests.lock().unwrap();
                    let sent = sent.last().unwrap();
                    let handoffs = sent
                        .messages
                        .iter()
                        .filter(|message| {
                            message.is_meta
                                && message.text_content().starts_with("[Host review handoff]")
                        })
                        .collect::<Vec<_>>();
                    assert_eq!(handoffs.len(), 1);
                    let text = handoffs[0].text_content();
                    assert_eq!(
                        text.contains("templates/review/"),
                        model.starts_with("gpt-")
                    );
                    assert!(text.contains(if interrupted {
                        "interrupted"
                    } else {
                        "returned"
                    }));
                    if !interrupted {
                        assert!(text.contains(report));
                    }
                    assert_eq!(sink.events().iter().filter(|event|matches!(event,QueryEvent::Message {message}
                    if message.is_meta && message.role==MessageRole::User && message.text_content()==text)).count(),1);
                    assert_eq!(
                        context
                            .pending_review_handoffs
                            .lock()
                            .unwrap()
                            .contains_key(&session),
                        fail
                    );
                    if let Ok(events) = result {
                        assert_eq!(events.iter().filter(|event|matches!(event,QueryEvent::Message {message}
                    if message.is_meta && message.role==MessageRole::User && message.text_content()==text)).count(),1);
                    }
                }
            }
        }
    }
    #[test]
    fn review_prompt_preserves_target_scope_and_does_not_require_gh_for_local_changes() {
        let output = local_review_prompt("42");
        assert!(output.contains("You are an expert code reviewer"));
        assert!(output.contains("gh pr list"));
        assert!(output.contains("gh pr diff <target>"));
        assert!(output.contains("Review target: 42"));
        let local = local_review_prompt("");
        assert!(local.contains("Without a target"));
        assert!(local.contains("git status --short"));
        assert!(local.contains("Do not review unrelated working-tree changes"));
        assert_eq!(review_options("--minimal"), (true, false, String::new()));
        assert_eq!(review_options("--minimal 42"), (true, false, "42".into()));
        assert_eq!(review_options("42 --minimal"), (true, false, "42".into()));
        assert_eq!(review_options("42"), (false, false, "42".into()));
        assert_eq!(review_options("--fix"), (false, true, String::new()));
        assert_eq!(
            review_options("--fix 42 --minimal"),
            (true, true, "42".into())
        );
        let parsed = crate::parse_cli_args(["poem", "review", "--minimal", "42"]).unwrap();
        assert!(
            matches!(parsed.command, crate::CliCommand::Review { pr: Some(pr) } if pr == "--minimal 42")
        );
        let parsed = crate::parse_cli_args(["poem", "review", "--fix", "--minimal", "42"]).unwrap();
        assert!(
            matches!(parsed.command, crate::CliCommand::Review { pr: Some(pr) } if review_options(&pr) == (true, true, "42".into()))
        );
    }
}
