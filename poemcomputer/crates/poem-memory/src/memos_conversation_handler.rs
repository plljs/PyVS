//! Native MemOS query/answer handlers; follow-up submission is explicit.
use crate::{
    memos_add_handler::AddHandlerServices, memos_dispatcher::MessageHandler,
    memos_scheduler::ScheduleMessageItem,
};
use serde_json::{Value, json};
use std::sync::Arc;

pub trait QueryHandlerServices: AddHandlerServices {
    fn submit_messages(&self, messages: &[ScheduleMessageItem]) -> Result<(), String>;
}
pub struct AnswerMessageHandler {
    services: Arc<dyn AddHandlerServices>,
}
pub struct QueryMessageHandler {
    services: Arc<dyn QueryHandlerServices>,
}
impl AnswerMessageHandler {
    pub fn new(services: Arc<dyn AddHandlerServices>) -> Self {
        Self { services }
    }
}
impl QueryMessageHandler {
    pub fn new(services: Arc<dyn QueryHandlerServices>) -> Self {
        Self { services }
    }
    /// Durable consumers must retry log failures after idempotent follow-up submission.
    pub fn handle_durable(&self, messages: &[ScheduleMessageItem]) -> Result<Value, String> {
        let result = self.handle(messages)?;
        if result["log_failures"]
            .as_array()
            .is_some_and(|failures| !failures.is_empty())
        {
            return Err(format!(
                "query follow-up submitted; log persistence failed: {}",
                result["log_failures"]
            ));
        }
        Ok(result)
    }
}
fn event(message: &ScheduleMessageItem, assistant: bool) -> Value {
    json!({"item_id":uuid::Uuid::new_v4().to_string(),"task_id":message.task_id,
        "user_id":message.user_id,"mem_cube_id":message.mem_cube_id,"label":"addMessage",
        "from_memory_type":"UserInput","to_memory_type":"NotApplicable",
        "memcube_log_content":[{"content":format!("[{}] {}",if assistant{"Assistant"}else{"User"},message.content),"ref_id":message.item_id,"role":if assistant{"assistant"}else{"user"}}],
        "metadata":[],"memory_len":1,"timestamp":chrono::Utc::now().to_rfc3339()})
}
impl MessageHandler for AnswerMessageHandler {
    fn handle(&self, messages: &[ScheduleMessageItem]) -> Result<Value, String> {
        for message in messages {
            message.validate()?;
        }
        if messages.iter().any(|m| m.label != "answer") {
            return Err("answer handler received another task label".into());
        }
        for message in messages {
            self.services
                .submit_logs(message, &[event(message, true)])?;
        }
        Ok(json!({"logged":messages.len()}))
    }
}
impl MessageHandler for QueryMessageHandler {
    fn handle(&self, messages: &[ScheduleMessageItem]) -> Result<Value, String> {
        for message in messages {
            message.validate()?;
        }
        if messages.iter().any(|m| m.label != "query") {
            return Err("query handler received another task label".into());
        }
        let mut updates = Vec::new();
        let mut failures = Vec::new();
        for message in messages {
            // Upstream continues to memory-update submission on logging errors;
            // retain that behavior while making the failure visible to callers.
            if let Err(error) = self.services.submit_logs(message, &[event(message, false)]) {
                failures.push(json!({"item_id":message.item_id,"error":error}));
            }
            // A retry must submit the same durable follow-up identity and payload.
            let mut next = message.clone();
            next.item_id = format!("{}:mem_update", message.item_id);
            next.label = "mem_update".into();
            next.redis_message_id.clear();
            next.stream_key.clear();
            updates.push(next);
        }
        if !updates.is_empty() {
            self.services.submit_messages(&updates)?;
        }
        Ok(json!({"submitted_updates":updates.len(),"log_failures":failures}))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    #[derive(Default)]
    struct Services {
        logs: Mutex<Vec<Value>>,
        updates: Mutex<Vec<ScheduleMessageItem>>,
        fail_logs: std::sync::atomic::AtomicBool,
    }
    impl AddHandlerServices for Services {
        fn get(
            &self,
            _: &str,
            _: &str,
            _: &str,
        ) -> Result<Option<crate::memos::TextualMemoryItem>, String> {
            Ok(None)
        }
        fn submit_logs(&self, _: &ScheduleMessageItem, events: &[Value]) -> Result<(), String> {
            if self.fail_logs.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("injected log failure".into());
            }
            self.logs.lock().unwrap().extend_from_slice(events);
            Ok(())
        }
    }
    impl QueryHandlerServices for Services {
        fn submit_messages(&self, messages: &[ScheduleMessageItem]) -> Result<(), String> {
            self.updates.lock().unwrap().extend_from_slice(messages);
            Ok(())
        }
    }
    #[test]
    fn query_preserves_context_and_answer_records_actual_role() {
        let services = Arc::new(Services::default());
        let query = QueryMessageHandler::new(services.clone());
        let message:ScheduleMessageItem=serde_json::from_value(json!({"user_id":"alice","mem_cube_id":"cube","session_id":"session","label":"query","content":"tea?","task_id":"business","info":{"k":1},"chat_history":[]})).unwrap();
        assert_eq!(
            query.handle(&[message.clone()]).unwrap()["submitted_updates"],
            1
        );
        let updates = services.updates.lock().unwrap();
        assert_eq!(updates[0].label, "mem_update");
        assert_ne!(updates[0].item_id, message.item_id);
        assert_eq!(updates[0].task_id, message.task_id);
        assert_eq!(updates[0].session_id, message.session_id);
        assert_eq!(updates[0].info, message.info);
        drop(updates);
        let mut answer = message.clone();
        answer.label = "answer".into();
        answer.content = "yes".into();
        AnswerMessageHandler::new(services.clone())
            .handle(&[answer])
            .unwrap();
        let logs = services.logs.lock().unwrap();
        assert_eq!(logs[0]["memcube_log_content"][0]["content"], "[User] tea?");
        assert_eq!(logs[1]["memcube_log_content"][0]["role"], "assistant");
        drop(logs);
        assert!(
            AnswerMessageHandler::new(services)
                .handle(&[message])
                .is_err()
        );
    }
    #[test]
    fn query_retry_produces_identical_followup_and_invalid_batches_have_no_side_effects() {
        let services = Arc::new(Services::default());
        let handler = QueryMessageHandler::new(services.clone());
        let message: ScheduleMessageItem = serde_json::from_value(
            json!({"user_id":"alice","mem_cube_id":"cube","label":"query","content":"tea?"}),
        )
        .unwrap();
        handler.handle(&[message.clone()]).unwrap();
        handler.handle(&[message.clone()]).unwrap();
        let updates = services.updates.lock().unwrap();
        assert_eq!(
            serde_json::to_value(&updates[0]).unwrap(),
            serde_json::to_value(&updates[1]).unwrap()
        );
        drop(updates);
        let before = services.logs.lock().unwrap().len();
        let mut invalid = message.clone();
        invalid.user_id.clear();
        assert!(handler.handle(&[message.clone(), invalid.clone()]).is_err());
        assert_eq!(services.logs.lock().unwrap().len(), before);
        let mut answer = message;
        answer.label = "answer".into();
        invalid.label = "answer".into();
        assert!(
            AnswerMessageHandler::new(services.clone())
                .handle(&[answer, invalid])
                .is_err()
        );
        assert_eq!(services.logs.lock().unwrap().len(), before);
    }
    #[test]
    fn durable_query_reports_log_failure_after_submitting_followup() {
        let services = Arc::new(Services::default());
        services
            .fail_logs
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let handler = QueryMessageHandler::new(services.clone());
        let message: ScheduleMessageItem = serde_json::from_value(
            json!({"user_id":"alice","mem_cube_id":"cube","label":"query","content":"tea?"}),
        )
        .unwrap();
        assert!(
            handler
                .handle_durable(&[message.clone()])
                .unwrap_err()
                .contains("injected log failure")
        );
        assert_eq!(services.updates.lock().unwrap().len(), 1);
        services
            .fail_logs
            .store(false, std::sync::atomic::Ordering::Relaxed);
        handler.handle_durable(&[message]).unwrap();
        let updates = services.updates.lock().unwrap();
        assert_eq!(updates[0].item_id, updates[1].item_id);
        assert_eq!(services.logs.lock().unwrap().len(), 1);
    }
}
