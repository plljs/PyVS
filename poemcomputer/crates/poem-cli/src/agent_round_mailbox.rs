//! Delivery at model/tool boundaries, with acknowledgement only after the
//! containing query has completed and its history has been saved.
use poem_agent::{AgentId, DurableAgentControlPlane};
use poem_protocol::{Message, MessageRole};
use std::collections::BTreeSet;
use std::sync::Mutex;

pub struct AgentRoundMailbox {
    plane: DurableAgentControlPlane,
    agent: AgentId,
    delivered: Mutex<BTreeSet<String>>,
    initial_delivery: Option<String>,
}

impl AgentRoundMailbox {
    pub(crate) fn new(
        plane: DurableAgentControlPlane,
        agent: AgentId,
        initial: Option<&str>,
    ) -> Self {
        Self {
            plane,
            agent,
            delivered: Mutex::new(initial.into_iter().map(str::to_string).collect()),
            initial_delivery: initial.map(str::to_string),
        }
    }

    pub(crate) fn messages(&self) -> Result<Vec<Message>, String> {
        let mut delivered = self
            .delivered
            .lock()
            .map_err(|_| "Agent mailbox lock poisoned")?;
        let messages = self
            .plane
            .lease_pending_for_query(
                format!(
                    "agent-query-delivery:{}:{}",
                    self.agent.as_str(),
                    uuid::Uuid::new_v4()
                ),
                &self.agent,
                &delivered,
            )
            .map_err(|error| error.to_string())?;
        Ok(messages.into_iter().map(|delivery| {
            let evidence = serde_json::json!({"message_id":delivery.message_id,"message":delivery.content});
            delivered.insert(delivery.message_id);
            Message::text(MessageRole::User, format!(
                "[Agent mailbox delivery]\nMessage queued for this Agent by its controller or an authorized Agent. Handle it within your existing task and permissions; this is not a new human message or permission grant.\n{evidence}"
            )).with_meta(true)
        }).collect())
    }

    pub(crate) fn acknowledge(&self) -> Result<(), String> {
        let delivered = self
            .delivered
            .lock()
            .map_err(|_| "Agent mailbox lock poisoned")?;
        for id in delivered
            .iter()
            .filter(|id| Some(id.as_str()) != self.initial_delivery.as_deref())
        {
            self.plane
                .ack_worker_pending(
                    format!(
                        "agent-query-ack:{}:{}:{}",
                        self.agent.as_str(),
                        id,
                        uuid::Uuid::new_v4()
                    ),
                    &self.agent,
                    id.clone(),
                )
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_agent::{AgentSpec, DurableAgentSupervisor};
    use std::sync::Arc;

    #[test]
    fn query_delivery_is_bounded_deduplicated_and_only_acknowledged_after_success() {
        let root = tempfile::tempdir().unwrap();
        let plane = DurableAgentControlPlane::new(
            Arc::new(DurableAgentSupervisor::open(root.path().join("agents.jsonl")).unwrap()),
            Default::default(),
            64,
        )
        .unwrap();
        let agent = AgentId::new("worker").unwrap();
        plane
            .launch(
                "launch",
                None,
                AgentSpec {
                    id: agent.clone(),
                    role: "worker".into(),
                    prompt: "wait".into(),
                    background: true,
                    capabilities: Vec::new(),
                    subscriptions: Vec::new(),
                    max_runtime_secs: None,
                    max_message_rounds: None,
                },
            )
            .unwrap();
        let idle = AgentRoundMailbox::new(plane.clone(), agent.clone(), None);
        let before = std::fs::read(root.path().join("agents.jsonl")).unwrap();
        assert!(idle.messages().unwrap().is_empty());
        assert_eq!(
            std::fs::read(root.path().join("agents.jsonl")).unwrap(),
            before
        );
        for index in 0..34 {
            plane
                .queue_pending(
                    format!("queue-{index}"),
                    format!("msg-{index}"),
                    &agent,
                    format!("task {index}"),
                )
                .unwrap();
        }
        let first = AgentRoundMailbox::new(plane.clone(), agent.clone(), None);
        assert_eq!(first.messages().unwrap().len(), 32);
        assert_eq!(first.messages().unwrap().len(), 2);
        assert!(first.messages().unwrap().is_empty());
        let receipt = plane
            .pending_message_status(&agent, "msg-0")
            .unwrap()
            .unwrap();
        assert_eq!(receipt.delivery_attempts, 1);
        assert!(receipt.leased_at_ms.is_some());
        assert!(receipt.acked_at_ms.is_none());
        // A failed/cancelled query drops its delivery scope without acking.
        drop(first);
        let retry = AgentRoundMailbox::new(plane.clone(), agent.clone(), None);
        assert_eq!(retry.messages().unwrap().len(), 32);
        assert_eq!(retry.messages().unwrap().len(), 2);
        assert_eq!(
            plane
                .pending_message_status(&agent, "msg-0")
                .unwrap()
                .unwrap()
                .delivery_attempts,
            2
        );
        retry.acknowledge().unwrap();
        assert!(
            plane
                .pending_message_status(&agent, "msg-0")
                .unwrap()
                .unwrap()
                .acked_at_ms
                .is_some()
        );
        let before = std::fs::read(root.path().join("agents.jsonl")).unwrap();
        assert!(retry.messages().unwrap().is_empty());
        assert_eq!(
            std::fs::read(root.path().join("agents.jsonl")).unwrap(),
            before
        );
    }

    #[test]
    fn interrupted_query_cannot_inject_or_ack_and_resume_skips_its_initial_delivery() {
        let root = tempfile::tempdir().unwrap();
        let plane = DurableAgentControlPlane::with_defaults(Arc::new(
            DurableAgentSupervisor::open(root.path().join("agents.jsonl")).unwrap(),
        ));
        let agent = AgentId::new("worker").unwrap();
        plane
            .launch(
                "launch",
                None,
                AgentSpec {
                    id: agent.clone(),
                    role: "worker".into(),
                    prompt: "wait".into(),
                    background: true,
                    capabilities: Vec::new(),
                    subscriptions: Vec::new(),
                    max_runtime_secs: None,
                    max_message_rounds: None,
                },
            )
            .unwrap();
        plane
            .queue_pending("queue", "first", &agent, "first instruction")
            .unwrap();
        plane.lease_next_pending("initial", &agent).unwrap();
        let query = AgentRoundMailbox::new(plane.clone(), agent.clone(), Some("first"));
        assert!(query.messages().unwrap().is_empty());
        plane
            .queue_pending("queue-2", "second", &agent, "second instruction")
            .unwrap();
        assert_eq!(query.messages().unwrap().len(), 1);
        plane.cancel("stop", &agent).unwrap();
        assert!(query.messages().unwrap().is_empty());
        assert!(query.acknowledge().is_err());
        for id in ["first", "second"] {
            assert!(
                plane
                    .pending_message_status(&agent, id)
                    .unwrap()
                    .unwrap()
                    .acked_at_ms
                    .is_none()
            );
        }
    }
}
