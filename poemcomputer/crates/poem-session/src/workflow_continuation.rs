use crate::{CanonicalSessionEvent, SessionError, SessionEventLog};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowContinuationStatus {
    Suspended,
    ResumeRequested,
    ResumeSucceeded,
    ResumeFailed,
    Resumed,
    Completed,
    Cancelled,
    Discarded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowContinuationAction {
    Resume,
    CancelWorkflow,
    Discard,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowContinuationView {
    pub task_id: String,
    pub status: WorkflowContinuationStatus,
    pub provenance: String,
    pub tool_name: Option<String>,
    pub checkpoint_sequence: u64,
}

impl WorkflowContinuationView {
    pub fn actions(&self) -> Vec<WorkflowContinuationAction> {
        if self.status == WorkflowContinuationStatus::Suspended {
            vec![
                WorkflowContinuationAction::Resume,
                WorkflowContinuationAction::CancelWorkflow,
                WorkflowContinuationAction::Discard,
            ]
        } else {
            Vec::new()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowContinuationProjection {
    pub active: Vec<WorkflowContinuationView>,
    pub transitions: Vec<WorkflowContinuationView>,
    pub latest_checkpoint_sequence: Option<u64>,
}

pub fn load_workflow_continuation_projection(
    event_log: &SessionEventLog,
) -> Result<WorkflowContinuationProjection, SessionError> {
    project_workflow_continuations(&event_log.load_verified()?)
}

pub fn execute_workflow_continuation_action(
    event_log: &SessionEventLog,
    task_id: &str,
    checkpoint_sequence: u64,
    action: WorkflowContinuationAction,
) -> Result<CanonicalSessionEvent, SessionError> {
    let projection = load_workflow_continuation_projection(event_log)?;
    let active = projection
        .active
        .iter()
        .find(|item| item.task_id == task_id)
        .ok_or_else(|| SessionError::InvalidInput {
            reason: format!("workflow task {task_id} has no active continuation"),
        })?;
    if active.checkpoint_sequence != checkpoint_sequence {
        return Err(SessionError::InvalidInput {
            reason: format!("stale workflow continuation action for {task_id}"),
        });
    }
    if action == WorkflowContinuationAction::Resume
        && projection.transitions.iter().rev().any(|transition| {
            transition.task_id == task_id
                && transition.checkpoint_sequence == checkpoint_sequence
                && transition.status == WorkflowContinuationStatus::ResumeRequested
        })
    {
        return Err(SessionError::InvalidInput {
            reason: format!("workflow task {task_id} already has a pending resume request"),
        });
    }
    event_log.append(
        "workflow_continuation_action",
        serde_json::json!({
            "task_id": task_id,
            "checkpoint_sequence": checkpoint_sequence,
            "action": action,
        }),
    )
}

pub fn record_workflow_continuation_resume_result(
    event_log: &SessionEventLog,
    task_id: &str,
    checkpoint_sequence: u64,
    success: bool,
    error: Option<&str>,
) -> Result<CanonicalSessionEvent, SessionError> {
    let projection = load_workflow_continuation_projection(event_log)?;
    if !projection.transitions.iter().any(|transition| {
        transition.task_id == task_id
            && transition.checkpoint_sequence == checkpoint_sequence
            && transition.status == WorkflowContinuationStatus::ResumeRequested
    }) {
        return Err(SessionError::InvalidInput {
            reason: format!("workflow task {task_id} has no matching resume request"),
        });
    }
    if projection.transitions.iter().any(|transition| {
        transition.task_id == task_id
            && transition.checkpoint_sequence == checkpoint_sequence
            && matches!(
                transition.status,
                WorkflowContinuationStatus::ResumeSucceeded
                    | WorkflowContinuationStatus::ResumeFailed
            )
    }) {
        return Err(SessionError::InvalidInput {
            reason: format!("workflow task {task_id} resume result already recorded"),
        });
    }
    event_log.append(
        "workflow_continuation_action_result",
        serde_json::json!({
            "task_id": task_id,
            "checkpoint_sequence": checkpoint_sequence,
            "action": "resume",
            "success": success,
            "error": error,
        }),
    )
}

pub fn project_workflow_continuations(
    events: &[CanonicalSessionEvent],
) -> Result<WorkflowContinuationProjection, SessionError> {
    let mut previous = BTreeMap::<String, (String, Option<String>)>::new();
    let mut transitions = Vec::<WorkflowContinuationView>::new();
    let mut latest_checkpoint_sequence = None;

    for event in events.iter().filter(|event| {
        event.kind == "workflow_checkpoint_saved"
            || event.kind == "workflow_continuation_action"
            || event.kind == "workflow_continuation_action_result"
    }) {
        if event.kind == "workflow_continuation_action_result" {
            let task_id =
                event.payload["task_id"]
                    .as_str()
                    .ok_or_else(|| SessionError::InvalidInput {
                        reason: "workflow continuation result missing task_id".to_string(),
                    })?;
            let checkpoint_sequence =
                event.payload["checkpoint_sequence"]
                    .as_u64()
                    .ok_or_else(|| SessionError::InvalidInput {
                        reason: "workflow continuation result missing checkpoint_sequence"
                            .to_string(),
                    })?;
            let requested = transitions
                .iter()
                .rev()
                .find(|transition| {
                    transition.task_id == task_id
                        && transition.checkpoint_sequence == checkpoint_sequence
                        && transition.status == WorkflowContinuationStatus::ResumeRequested
                })
                .cloned()
                .ok_or_else(|| SessionError::InvalidInput {
                    reason: format!("workflow continuation result has no request for {task_id}"),
                })?;
            if transitions.iter().any(|transition| {
                transition.task_id == task_id
                    && transition.checkpoint_sequence == checkpoint_sequence
                    && matches!(
                        transition.status,
                        WorkflowContinuationStatus::ResumeSucceeded
                            | WorkflowContinuationStatus::ResumeFailed
                    )
            }) {
                return Err(SessionError::InvalidInput {
                    reason: format!("duplicate workflow continuation result for {task_id}"),
                });
            }
            transitions.push(WorkflowContinuationView {
                task_id: task_id.to_string(),
                status: if event.payload["success"].as_bool() == Some(true) {
                    WorkflowContinuationStatus::ResumeSucceeded
                } else {
                    WorkflowContinuationStatus::ResumeFailed
                },
                provenance: requested.provenance,
                tool_name: requested.tool_name,
                checkpoint_sequence,
            });
            continue;
        }
        if event.kind == "workflow_continuation_action" {
            let task_id =
                event.payload["task_id"]
                    .as_str()
                    .ok_or_else(|| SessionError::InvalidInput {
                        reason: "workflow continuation action missing task_id".to_string(),
                    })?;
            let checkpoint_sequence =
                event.payload["checkpoint_sequence"]
                    .as_u64()
                    .ok_or_else(|| SessionError::InvalidInput {
                        reason: "workflow continuation action missing checkpoint_sequence"
                            .to_string(),
                    })?;
            if latest_checkpoint_sequence != Some(checkpoint_sequence) {
                return Err(SessionError::InvalidInput {
                    reason: format!("stale workflow continuation action for {task_id}"),
                });
            }
            let (provenance, tool_name) =
                previous
                    .get(task_id)
                    .cloned()
                    .ok_or_else(|| SessionError::InvalidInput {
                        reason: format!(
                            "workflow continuation action references inactive task {task_id}"
                        ),
                    })?;
            let action: WorkflowContinuationAction =
                serde_json::from_value(event.payload["action"].clone()).map_err(|error| {
                    SessionError::InvalidInput {
                        reason: format!("invalid workflow continuation action: {error}"),
                    }
                })?;
            let status = match action {
                WorkflowContinuationAction::Resume => WorkflowContinuationStatus::ResumeRequested,
                WorkflowContinuationAction::CancelWorkflow => {
                    previous.remove(task_id);
                    WorkflowContinuationStatus::Cancelled
                }
                WorkflowContinuationAction::Discard => {
                    previous.remove(task_id);
                    WorkflowContinuationStatus::Discarded
                }
            };
            transitions.push(WorkflowContinuationView {
                task_id: task_id.to_string(),
                status,
                provenance,
                tool_name,
                checkpoint_sequence,
            });
            continue;
        }
        let checkpoint =
            event
                .payload
                .get("checkpoint")
                .ok_or_else(|| SessionError::InvalidInput {
                    reason: "workflow checkpoint event missing checkpoint".to_string(),
                })?;
        let continuations = checkpoint
            .get("continuations")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| SessionError::InvalidInput {
                reason: "workflow checkpoint continuations must be an object".to_string(),
            })?;
        let completed = checkpoint
            .get("state")
            .and_then(|state| state.get("task_results"))
            .and_then(serde_json::Value::as_object)
            .map(|results| results.keys().cloned().collect::<BTreeSet<_>>())
            .unwrap_or_default();
        let mut current = BTreeMap::new();
        for (task_id, value) in continuations {
            let provenance = value
                .get("provenance")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| SessionError::InvalidInput {
                    reason: format!("workflow continuation {task_id} missing provenance"),
                })?
                .to_string();
            let tool_name = value
                .get("payload")
                .and_then(|payload| payload.get("tool_name"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            current.insert(task_id.clone(), (provenance.clone(), tool_name.clone()));
            if previous.get(task_id) != Some(&(provenance.clone(), tool_name.clone())) {
                transitions.push(WorkflowContinuationView {
                    task_id: task_id.clone(),
                    status: WorkflowContinuationStatus::Suspended,
                    provenance,
                    tool_name,
                    checkpoint_sequence: event.sequence,
                });
            }
        }
        for (task_id, (provenance, tool_name)) in &previous {
            if !current.contains_key(task_id) {
                transitions.push(WorkflowContinuationView {
                    task_id: task_id.clone(),
                    status: if completed.contains(task_id) {
                        WorkflowContinuationStatus::Completed
                    } else {
                        WorkflowContinuationStatus::Resumed
                    },
                    provenance: provenance.clone(),
                    tool_name: tool_name.clone(),
                    checkpoint_sequence: event.sequence,
                });
            }
        }
        previous = current;
        latest_checkpoint_sequence = Some(event.sequence);
    }

    let active = previous
        .into_iter()
        .map(
            |(task_id, (provenance, tool_name))| WorkflowContinuationView {
                task_id,
                status: WorkflowContinuationStatus::Suspended,
                provenance,
                tool_name,
                checkpoint_sequence: latest_checkpoint_sequence.unwrap_or_default(),
            },
        )
        .collect();
    Ok(WorkflowContinuationProjection {
        active,
        transitions,
        latest_checkpoint_sequence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(
        sequence: u64,
        continuations: serde_json::Value,
        completed: serde_json::Value,
    ) -> CanonicalSessionEvent {
        CanonicalSessionEvent {
            schema_version: 1,
            sequence,
            timestamp_ms: sequence,
            kind: "workflow_checkpoint_saved".to_string(),
            payload: serde_json::json!({
                "document_version": 1,
                "checkpoint": {"continuations": continuations, "state": {"task_results": completed}}
            }),
            previous_checksum: String::new(),
            checksum: String::new(),
        }
    }

    #[test]
    fn projection_tracks_suspended_resumed_and_completed_transitions() {
        let suspended = serde_json::json!({
            "read": {"provenance": "cli.read", "payload": {"tool_name": "Read"}}
        });
        let projection = project_workflow_continuations(&[
            event(1, suspended.clone(), serde_json::json!({})),
            event(2, serde_json::json!({}), serde_json::json!({})),
            event(3, suspended, serde_json::json!({})),
            event(4, serde_json::json!({}), serde_json::json!({"read": {}})),
        ])
        .unwrap();
        assert!(projection.active.is_empty());
        assert_eq!(projection.transitions.len(), 4);
        assert_eq!(
            projection.transitions[0].status,
            WorkflowContinuationStatus::Suspended
        );
        assert_eq!(
            projection.transitions[1].status,
            WorkflowContinuationStatus::Resumed
        );
        assert_eq!(
            projection.transitions[3].status,
            WorkflowContinuationStatus::Completed
        );
    }

    #[test]
    fn action_executor_rejects_stale_and_duplicate_terminal_actions() {
        let root = tempfile::tempdir().unwrap();
        let log = SessionEventLog::new(root.path().join("events.jsonl"));
        let checkpoint = log
            .append(
                "workflow_checkpoint_saved",
                serde_json::json!({
                    "checkpoint": {
                        "continuations": {
                            "read": {"provenance": "cli.read", "payload": {"tool_name": "Read"}}
                        },
                        "state": {"task_results": {}}
                    }
                }),
            )
            .unwrap();
        assert!(
            execute_workflow_continuation_action(
                &log,
                "read",
                checkpoint.sequence + 1,
                WorkflowContinuationAction::Discard,
            )
            .is_err()
        );
        execute_workflow_continuation_action(
            &log,
            "read",
            checkpoint.sequence,
            WorkflowContinuationAction::Discard,
        )
        .unwrap();
        assert!(
            execute_workflow_continuation_action(
                &log,
                "read",
                checkpoint.sequence,
                WorkflowContinuationAction::Discard,
            )
            .is_err()
        );
        let projection = load_workflow_continuation_projection(&log).unwrap();
        assert!(projection.active.is_empty());
        assert_eq!(
            projection.transitions.last().unwrap().status,
            WorkflowContinuationStatus::Discarded
        );
    }
}
