//! Native MemoryUpdateHandler session-turn retrieval orchestration.
use crate::memos::TextualMemoryItem;
use crate::{memos_dispatcher::MessageHandler, memos_scheduler::ScheduleMessageItem};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub struct RetrievalIntent {
    pub trigger_retrieval: bool,
    pub missing_evidences: Vec<String>,
}
pub struct SessionTurn {
    pub current: Vec<TextualMemoryItem>,
    pub candidates: Vec<TextualMemoryItem>,
    pub triggered: bool,
}
pub trait SessionTurnServices {
    /// Naive memory returns an empty working set; tree adapters return authorized items.
    fn working_memory(&self, user: &str, cube: &str) -> Result<Vec<TextualMemoryItem>, String>;
    fn detect_intent(
        &self,
        queries: &[String],
        working_text: &[String],
    ) -> Result<RetrievalIntent, String>;
    fn timed_trigger(&self) -> Result<bool, String>;
    fn search(
        &self,
        user: &str,
        cube: &str,
        evidence: &str,
        limit: usize,
    ) -> Result<Vec<TextualMemoryItem>, String>;
}
pub trait MemoryUpdateServices: SessionTurnServices + Send + Sync {
    fn record_query(&self, message: &ScheduleMessageItem) -> Result<(), String>;
    fn sync_query_monitor(&self, user: &str, cube: &str) -> Result<(), String>;
    fn replace_working_memory(
        &self,
        user: &str,
        cube: &str,
        current: &[TextualMemoryItem],
        candidates: &[TextualMemoryItem],
    ) -> Result<Vec<TextualMemoryItem>, String>;
    fn update_activation_memory_periodically(&self, user: &str, cube: &str) -> Result<(), String>;
}
pub struct MemoryUpdateHandler {
    services: Arc<dyn MemoryUpdateServices>,
    top_k: usize,
    activation: bool,
}
impl MemoryUpdateHandler {
    pub fn new(
        services: Arc<dyn MemoryUpdateServices>,
        top_k: usize,
        activation: bool,
    ) -> Result<Self, String> {
        if top_k == 0 {
            return Err("memory update top_k must be positive".into());
        }
        Ok(Self {
            services,
            top_k,
            activation,
        })
    }
}
impl MessageHandler for MemoryUpdateHandler {
    fn handle(&self, messages: &[ScheduleMessageItem]) -> Result<Value, String> {
        let Some(first) = messages.first() else {
            return Ok(json!({"queries":0,"triggered":false}));
        };
        if messages.iter().any(|message| {
            message.label != "mem_update"
                || message.user_id != first.user_id
                || message.mem_cube_id != first.mem_cube_id
        }) {
            return Err("memory update batch mixes labels or ownership".into());
        }
        for message in messages {
            self.services.record_query(message)?;
        }
        self.services
            .sync_query_monitor(&first.user_id, &first.mem_cube_id)?;
        let queries = messages
            .iter()
            .map(|message| message.content.clone())
            .collect::<Vec<_>>();
        let turn = process_session_turn(
            self.services.as_ref(),
            &queries,
            &first.user_id,
            &first.mem_cube_id,
            self.top_k,
        )?;
        let working = if turn.triggered {
            self.services.replace_working_memory(
                &first.user_id,
                &first.mem_cube_id,
                &turn.current,
                &turn.candidates,
            )?
        } else {
            turn.current
        };
        if self.activation {
            self.services
                .update_activation_memory_periodically(&first.user_id, &first.mem_cube_id)?;
        }
        Ok(
            json!({"queries":messages.len(),"triggered":turn.triggered,"candidate_ids":turn.candidates.iter().map(|item|&item.id).collect::<Vec<_>>(),"working_ids":working.iter().map(|item|&item.id).collect::<Vec<_>>()}),
        )
    }
}
pub fn process_session_turn(
    services: &dyn SessionTurnServices,
    queries: &[String],
    user: &str,
    cube: &str,
    top_k: usize,
) -> Result<SessionTurn, String> {
    if user.is_empty() || cube.is_empty() || top_k == 0 {
        return Err("session turn requires user, cube and positive top_k".into());
    }
    let mut current = services.working_memory(user, cube)?;
    current.truncate(top_k);
    let text = current
        .iter()
        .map(|item| item.memory.clone())
        .collect::<Vec<_>>();
    let mut intent = services.detect_intent(queries, &text)?;
    let timed = services.timed_trigger()?;
    if !intent.trigger_retrieval && !timed {
        // Upstream returned None, crashing its tuple-unpacking caller. Preserve
        // the working set explicitly and never mistake a skipped turn for deletion.
        return Ok(SessionTurn {
            current,
            candidates: Vec::new(),
            triggered: false,
        });
    }
    if !intent.trigger_retrieval {
        intent.missing_evidences = queries.to_vec();
    }
    let per_evidence = (top_k / intent.missing_evidences.len().max(1)).max(1);
    let mut candidates = Vec::new();
    for evidence in &intent.missing_evidences {
        candidates.extend(services.search(user, cube, evidence, per_evidence)?);
    }
    // Retrieval can return the same item for multiple evidences. Retain the
    // first ranking position rather than multiply its working-memory weight.
    let mut ids = HashSet::new();
    candidates.retain(|item| ids.insert(item.id.clone()));
    Ok(SessionTurn {
        current,
        candidates,
        triggered: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    struct Services {
        intent: RetrievalIntent,
        timed: bool,
        searches: Mutex<Vec<(String, usize)>>,
    }
    impl SessionTurnServices for Services {
        fn working_memory(&self, user: &str, cube: &str) -> Result<Vec<TextualMemoryItem>, String> {
            if user != "alice" || cube != "cube" {
                return Err("denied".into());
            }
            Ok(vec![TextualMemoryItem::new("working")])
        }
        fn detect_intent(
            &self,
            _: &[String],
            working: &[String],
        ) -> Result<RetrievalIntent, String> {
            assert_eq!(working, ["working"]);
            Ok(self.intent.clone())
        }
        fn timed_trigger(&self) -> Result<bool, String> {
            Ok(self.timed)
        }
        fn search(
            &self,
            _: &str,
            _: &str,
            evidence: &str,
            limit: usize,
        ) -> Result<Vec<TextualMemoryItem>, String> {
            self.searches.lock().unwrap().push((evidence.into(), limit));
            let mut item = TextualMemoryItem::new("retrieved");
            item.id = "same".into();
            Ok(vec![item])
        }
    }
    impl MemoryUpdateServices for Services {
        fn record_query(&self, message: &ScheduleMessageItem) -> Result<(), String> {
            assert_eq!(message.label, "mem_update");
            Ok(())
        }
        fn sync_query_monitor(&self, user: &str, cube: &str) -> Result<(), String> {
            assert_eq!((user, cube), ("alice", "cube"));
            Ok(())
        }
        fn replace_working_memory(
            &self,
            _: &str,
            _: &str,
            _: &[TextualMemoryItem],
            candidates: &[TextualMemoryItem],
        ) -> Result<Vec<TextualMemoryItem>, String> {
            Ok(candidates.to_vec())
        }
        fn update_activation_memory_periodically(&self, _: &str, _: &str) -> Result<(), String> {
            Err("activation unavailable".into())
        }
    }
    #[test]
    fn handler_rejects_mixed_scope_and_reports_activation_failure() {
        let services = Arc::new(Services {
            intent: RetrievalIntent {
                trigger_retrieval: false,
                missing_evidences: vec![],
            },
            timed: false,
            searches: Mutex::new(Vec::new()),
        });
        let handler = MemoryUpdateHandler::new(services.clone(), 10, false).unwrap();
        let message: ScheduleMessageItem = serde_json::from_value(
            json!({"user_id":"alice","mem_cube_id":"cube","label":"mem_update","content":"tea"}),
        )
        .unwrap();
        let result = handler.handle(&[message.clone()]).unwrap();
        assert_eq!(result["triggered"], false);
        assert_eq!(result["working_ids"].as_array().unwrap().len(), 1);
        let mut other = message.clone();
        other.user_id = "stranger".into();
        assert!(handler.handle(&[message.clone(), other]).is_err());
        assert!(
            MemoryUpdateHandler::new(services, 10, true)
                .unwrap()
                .handle(&[message])
                .is_err()
        );
    }
    #[test]
    fn session_turn_retains_skipped_working_set_and_forces_timed_retrieval() {
        let mut service = Services {
            intent: RetrievalIntent {
                trigger_retrieval: false,
                missing_evidences: vec![],
            },
            timed: false,
            searches: Mutex::new(Vec::new()),
        };
        let queries = vec!["tea".into(), "coffee".into()];
        let result = process_session_turn(&service, &queries, "alice", "cube", 10).unwrap();
        assert!(!result.triggered);
        assert_eq!(result.current.len(), 1);
        assert!(service.searches.lock().unwrap().is_empty());
        service.timed = true;
        let result = process_session_turn(&service, &queries, "alice", "cube", 10).unwrap();
        assert!(result.triggered);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(
            *service.searches.lock().unwrap(),
            vec![("tea".into(), 5), ("coffee".into(), 5)]
        );
        service.intent = RetrievalIntent {
            trigger_retrieval: true,
            missing_evidences: vec!["missing".into()],
        };
        service.searches.lock().unwrap().clear();
        process_session_turn(&service, &queries, "alice", "cube", 3).unwrap();
        assert_eq!(
            *service.searches.lock().unwrap(),
            vec![("missing".into(), 3)]
        );
        assert!(process_session_turn(&service, &queries, "stranger", "cube", 3).is_err());
    }
}
