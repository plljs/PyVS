//! Incremental control of recoverable native background Agents.
use super::{AgentToolScope, SessionAgentHandles};
use poem_agent::AgentId;
use poem_protocol::{ToolResult, ToolUse};
use poem_tools::{Tool, ToolError, ToolExecution, ToolExecutionControl};
use std::sync::Arc;

pub(crate) struct InterruptAgentTool(pub SessionAgentHandles, pub AgentToolScope);
pub(crate) struct ResumeAgentTool(
    pub SessionAgentHandles,
    pub AgentToolScope,
    pub Arc<crate::CliContext>,
);

fn invalid(reason: impl ToString) -> ToolError {
    ToolError::InvalidInput {
        reason: reason.to_string(),
    }
}

fn input(call: &ToolUse) -> Result<AgentId, ToolError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        agent_id: String,
    }
    let value: Input = serde_json::from_str(&call.input_json).map_err(invalid)?;
    AgentId::new(value.agent_id).map_err(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_control_event_identity_separates_main_named_main_and_embedded_delimiters() {
        let id = AgentId::new("worker").unwrap();
        let main = AgentToolScope { caller: None };
        let named_main = AgentToolScope {
            caller: Some(AgentId::new("main").unwrap()),
        };
        let call = |id: &str| {
            ToolUse::new(
                poem_protocol::ToolUseId::new(id).unwrap(),
                "InterruptAgent",
                "{}",
            )
            .unwrap()
        };
        assert_ne!(
            event_id("InterruptAgent", &main, &call("call"), &id),
            event_id("InterruptAgent", &named_main, &call("call"), &id)
        );
        let a = AgentToolScope {
            caller: Some(AgentId::new("a\0b").unwrap()),
        };
        let b = AgentToolScope {
            caller: Some(AgentId::new("a").unwrap()),
        };
        assert_ne!(
            event_id("InterruptAgent", &a, &call("c"), &id),
            event_id("InterruptAgent", &b, &call("b\0c"), &id)
        );
        assert_ne!(
            event_id("InterruptAgent", &main, &call("call"), &id),
            event_id("ResumeAgent", &main, &call("call"), &id)
        );
    }
}

fn schema() -> serde_json::Value {
    serde_json::json!({"type":"object","properties":{"agent_id":{"type":"string","minLength":1}},"required":["agent_id"],"additionalProperties":false})
}

fn check_control(name: &str, control: &ToolExecutionControl) -> Result<(), ToolError> {
    if control.is_timed_out() {
        return Err(ToolError::TimedOut {
            tool_name: name.into(),
        });
    }
    if control.is_cancelled() {
        return Err(ToolError::Cancelled);
    }
    Ok(())
}

fn authorize(
    handles: &SessionAgentHandles,
    scope: &AgentToolScope,
    id: &AgentId,
) -> Result<(), ToolError> {
    if !handles.is_current() {
        return Err(invalid("stale session generation"));
    }
    let snapshot = handles.supervisor.snapshot().map_err(invalid)?;
    if scope.caller.as_ref().is_some_and(|caller| {
        !snapshot
            .runs
            .iter()
            .any(|run| run.spec.id == *caller && !run.is_terminal())
    }) || !scope.visible_ids_in_snapshot(&snapshot).contains(id)
    {
        return Err(invalid(
            "worker target is outside the active caller's Agent subtree",
        ));
    }
    Ok(())
}

fn event_id(operation: &str, scope: &AgentToolScope, call: &ToolUse, id: &AgentId) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"poem.worker-control.v1\0");
    hash.update([u8::from(scope.caller.is_some())]);
    for part in [
        operation,
        scope.caller.as_ref().map_or("", AgentId::as_str),
        call.id.as_str(),
        id.as_str(),
    ] {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    format!("agent-worker-control:{:x}", hash.finalize())
}

fn response(
    handles: &SessionAgentHandles,
    call: &ToolUse,
    id: &AgentId,
    scheduled: Option<bool>,
) -> Result<ToolExecution, ToolError> {
    let snapshot = handles.control_plane.snapshot(id).map_err(invalid)?;
    let status = crate::agent_runtime::list_agents_state_label(snapshot.state);
    Ok(ToolExecution::new(ToolResult::new(call.id.clone(), serde_json::json!({
        "agent_id":id.as_str(),"status":status,"recovery_requested":scheduled,
        "observation": if scheduled.is_some() {"Recorded state and recovery request; this does not prove provider execution or task completion."}
            else {"Interrupt requested for this Agent only. Its query may still be stopping; waiting is nonterminal. Retry ResumeAgent after the old worker exits. Descendants are unchanged."}
    }).to_string(),false),Vec::new()))
}

impl Tool for InterruptAgentTool {
    fn name(&self) -> &str {
        "InterruptAgent"
    }
    fn description(&self) -> &str {
        "Interrupt one recoverable native background Agent in your subtree (all session Agents for the main conversation). Preserves its conversation, queued messages, budgets and descendants. Waiting is nonterminal; use ResumeAgent after its worker exits. Requires stored background launch metadata; foreground Agents are unsupported. Does not cancel descendants. Use TaskStop for permanent subtree cancellation. Requires permission."
    }
    fn input_schema(&self) -> serde_json::Value {
        schema()
    }
    fn is_read_only(&self, _: &ToolUse) -> bool {
        false
    }
    fn requires_permission(&self, _: &ToolUse) -> bool {
        true
    }
    fn execute(&self, call: &ToolUse) -> Result<ToolExecution, ToolError> {
        self.execute_with_control(call, &ToolExecutionControl::new())
    }
    fn execute_with_control(
        &self,
        call: &ToolUse,
        control: &ToolExecutionControl,
    ) -> Result<ToolExecution, ToolError> {
        let id = input(call)?;
        check_control(self.name(), control)?;
        authorize(&self.0, &self.1, &id)?;
        crate::agent_runtime::interrupt_agent_in_session_with_event(
            &self.0,
            self.1.caller.as_ref(),
            &id,
            &event_id(self.name(), &self.1, call, &id),
            Some(control),
        )?;
        response(&self.0, call, &id, None)
    }
}

impl Tool for ResumeAgentTool {
    fn name(&self) -> &str {
        "ResumeAgent"
    }
    fn description(&self) -> &str {
        "Resume one interrupted or recoverable native background Agent in your subtree, using its retained conversation and next queued instruction. Rejects while its old worker is stopping; retry later. Preserves cumulative usage and the original wall-time deadline. Does not revive terminal Agents, reset budgets or resume descendants. Repeating an earlier resume never undoes a later interrupt. Requires permission."
    }
    fn input_schema(&self) -> serde_json::Value {
        schema()
    }
    fn is_read_only(&self, _: &ToolUse) -> bool {
        false
    }
    fn requires_permission(&self, _: &ToolUse) -> bool {
        true
    }
    fn execute(&self, call: &ToolUse) -> Result<ToolExecution, ToolError> {
        self.execute_with_control(call, &ToolExecutionControl::new())
    }
    fn execute_with_control(
        &self,
        call: &ToolUse,
        control: &ToolExecutionControl,
    ) -> Result<ToolExecution, ToolError> {
        let id = input(call)?;
        check_control(self.name(), control)?;
        authorize(&self.0, &self.1, &id)?;
        let requested = crate::agent_runtime::resume_agent_in_session_with_event(
            self.2.clone(),
            &self.0,
            self.1.caller.as_ref(),
            &id,
            &event_id(self.name(), &self.1, call, &id),
            Some(control),
        );
        if requested.is_err() {
            check_control(self.name(), control)?;
        }
        let requested = requested.map_err(invalid)?;
        response(&self.0, call, &id, Some(requested))
    }
}
