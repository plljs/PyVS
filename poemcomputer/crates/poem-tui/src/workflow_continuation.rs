use poem_session::{
    SessionError, SessionEventLog, WorkflowContinuationAction, WorkflowContinuationProjection,
    WorkflowContinuationStatus,
};

pub fn execute_workflow_continuation_action(
    event_log: &SessionEventLog,
    task_id: &str,
    checkpoint_sequence: u64,
    action: WorkflowContinuationAction,
) -> Result<(), SessionError> {
    poem_session::execute_workflow_continuation_action(
        event_log,
        task_id,
        checkpoint_sequence,
        action,
    )
    .map(|_| ())
}

pub fn render_workflow_continuation_summary(
    projection: &WorkflowContinuationProjection,
) -> Vec<String> {
    if projection.active.is_empty() {
        return vec![poem_i18n::t("tui.label.093fc0643ad1").to_string()];
    }
    projection
        .active
        .iter()
        .map(|item| {
            poem_i18n::t_with_params(
                "tui.text.d0383cfdd164",
                &[
                    ("p0", &format!("{}", item.task_id)),
                    (
                        "p1",
                        &format!(
                            "{}",
                            item.tool_name
                                .clone()
                                .unwrap_or_else(|| poem_i18n::t("tui.label.10f6f189c0cd"))
                        ),
                    ),
                    ("p2", &format!("{}", status_label(item.status))),
                    ("p3", &format!("{}", item.checkpoint_sequence)),
                    (
                        "p4",
                        &format!(
                            "{}",
                            item.actions()
                                .iter()
                                .map(|action| action_label(*action))
                                .collect::<Vec<_>>()
                                .join("/")
                        ),
                    ),
                ],
            )
        })
        .collect()
}

pub fn action_label(action: WorkflowContinuationAction) -> &'static str {
    match action {
        WorkflowContinuationAction::Resume => "resume",
        WorkflowContinuationAction::CancelWorkflow => "cancel",
        WorkflowContinuationAction::Discard => "discard",
    }
}

fn status_label(status: WorkflowContinuationStatus) -> &'static str {
    match status {
        WorkflowContinuationStatus::Suspended => "suspended",
        WorkflowContinuationStatus::ResumeRequested => "resume requested",
        WorkflowContinuationStatus::ResumeSucceeded => "resume succeeded",
        WorkflowContinuationStatus::ResumeFailed => "resume failed",
        WorkflowContinuationStatus::Resumed => "resumed",
        WorkflowContinuationStatus::Completed => "completed",
        WorkflowContinuationStatus::Cancelled => "cancelled",
        WorkflowContinuationStatus::Discarded => "discarded",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_session::WorkflowContinuationView;

    #[test]
    fn tui_renders_shared_projection_and_hitl_actions() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let projection = WorkflowContinuationProjection {
            active: vec![WorkflowContinuationView {
                task_id: "read".to_string(),
                status: WorkflowContinuationStatus::Suspended,
                provenance: "cli.read".to_string(),
                tool_name: Some("Read".to_string()),
                checkpoint_sequence: 7,
            }],
            transitions: Vec::new(),
            latest_checkpoint_sequence: Some(7),
        };
        let lines = render_workflow_continuation_summary(&projection);
        assert_eq!(
            lines,
            ["read · Read · suspended · checkpoint #7 · actions: resume/cancel/discard"]
        );
    }
}
