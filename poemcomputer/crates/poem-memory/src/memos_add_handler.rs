//! Native AddMessageHandler knowledge-base change path.
use crate::{
    memos::TextualMemoryItem, memos_dispatcher::MessageHandler,
    memos_scheduler::ScheduleMessageItem,
};
use serde_json::{Value, json};
use std::sync::Arc;
pub trait AddHandlerServices: Send + Sync {
    /// Implementations must enforce user/cube ownership before returning an item.
    fn get(&self, user: &str, cube: &str, id: &str) -> Result<Option<TextualMemoryItem>, String>;
    fn submit_logs(&self, message: &ScheduleMessageItem, events: &[Value]) -> Result<(), String>;
}
#[derive(Clone, Copy)]
pub enum LogMode {
    KnowledgeBase,
    Playground,
}
pub struct AddMessageHandler {
    services: Arc<dyn AddHandlerServices>,
    mode: LogMode,
}
impl AddMessageHandler {
    pub fn new(services: Arc<dyn AddHandlerServices>) -> Self {
        Self {
            services,
            mode: LogMode::KnowledgeBase,
        }
    }
    pub fn with_mode(services: Arc<dyn AddHandlerServices>, mode: LogMode) -> Self {
        Self { services, mode }
    }
    pub fn process(&self, message: &ScheduleMessageItem) -> Result<Value, String> {
        message.validate()?;
        if message.label != "add" {
            return Err("add handler received another task label".into());
        }
        let ids: Vec<String> = serde_json::from_str(&message.content)
            .map_err(|error| format!("invalid add-task memory IDs: {error}"))?;
        if ids.iter().any(String::is_empty) {
            return Err("add-task memory ID is empty".into());
        }
        let mut added = Vec::new();
        let mut updated = Vec::new();
        let mut missing = Vec::new();
        let mut legacy_add = Vec::new();
        let mut legacy_update = Vec::new();
        let mut add_meta = Vec::new();
        let mut update_meta = Vec::new();
        for id in ids {
            let item = match self
                .services
                .get(&message.user_id, &message.mem_cube_id, &id)?
            {
                Some(item) => item,
                None => {
                    missing.push(id);
                    continue;
                }
            };
            let merged = &item.metadata["info"]["merged_from"];
            let original = match merged {
                Value::String(id) if !id.is_empty() => Some(id.clone()),
                Value::Array(ids) => ids.first().and_then(Value::as_str).map(str::to_string),
                _ => None,
            };
            let original_content = match original.as_ref() {
                Some(id) => self
                    .services
                    .get(&message.user_id, &message.mem_cube_id, id)?
                    .map(|item| item.memory),
                None => None,
            };
            let source_doc = item
                .metadata
                .get("file_ids")
                .and_then(Value::as_array)
                .and_then(|ids| ids.first())
                .cloned()
                .unwrap_or(Value::Null);
            let trigger = message
                .info
                .as_ref()
                .and_then(|info| info.get("trigger_source"))
                .cloned()
                .unwrap_or(json!("Messages"));
            let key = item.metadata["key"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    let filtered: String = item
                        .memory
                        .chars()
                        .filter(|c| c.is_alphanumeric() || *c == '_' || c.is_whitespace())
                        .collect();
                    filtered
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join("_")
                        .to_lowercase()
                });
            let legacy = json!({"content":format!("{key}: {}",item.memory),"ref_id":item.id});
            let metadata = json!({"ref_id":item.id,"id":item.id,"key":item.metadata["key"],"memory":item.memory,"memory_type":item.metadata["memory_type"],"status":item.metadata["status"],"confidence":item.metadata["confidence"],"tags":item.metadata["tags"],"updated_at":item.metadata.get("updated_at").filter(|v|!v.is_null()&&v.as_str()!=Some("")).or_else(||item.metadata.get("update_at"))});
            if original.is_some() {
                legacy_update.push(legacy);
                update_meta.push(metadata);
            } else {
                legacy_add.push(legacy);
                add_meta.push(metadata);
            }
            let change = json!({"log_source":"KNOWLEDGE_BASE_LOG","trigger_source":trigger,"operation":if original.is_some(){"UPDATE"}else{"ADD"},"memory_id":item.id,"content":item.memory,"original_content":original_content,"source_doc_id":source_doc});
            if original.is_some() {
                updated.push(change);
            } else {
                added.push(change);
            }
        }
        let added_count = added.len();
        let updated_count = updated.len();
        added.extend(updated);
        if matches!(self.mode, LogMode::Playground) {
            let mut events = Vec::new();
            for (label, from, content, metadata) in [
                ("addMemory", "UserInput", legacy_add, add_meta),
                ("updateMemory", "LongTermMemory", legacy_update, update_meta),
            ] {
                if content.is_empty() {
                    continue;
                }
                events.push(json!({"item_id":uuid::Uuid::new_v4().to_string(),"task_id":message.task_id,"user_id":message.user_id,"mem_cube_id":message.mem_cube_id,"label":label,"from_memory_type":from,"to_memory_type":"LongTermMemory","log_content":format!("{label}: {} memories.",content.len()),"memcube_log_content":content,"metadata":metadata,"memory_len":content.len(),"timestamp":chrono::Utc::now().to_rfc3339()}));
            }
            if !events.is_empty() {
                self.services.submit_logs(message, &events)?;
            }
        } else if !added.is_empty() {
            let event = json!({"item_id":uuid::Uuid::new_v4().to_string(),"task_id":message.task_id,"user_id":message.user_id,"mem_cube_id":message.mem_cube_id,"label":"knowledgeBaseUpdate","from_memory_type":"UserInput","to_memory_type":"LongTermMemory","log_content":format!("Knowledge Base Memory Update: {} changes.",added.len()),"memcube_log_content":added,"metadata":null,"memory_len":added.len(),"timestamp":chrono::Utc::now().to_rfc3339()});
            self.services.submit_logs(message, &[event])?;
        }
        Ok(json!({"added":added_count,"updated":updated_count,"missing_ids":missing}))
    }
}
impl MessageHandler for AddMessageHandler {
    fn handle(&self, messages: &[ScheduleMessageItem]) -> Result<Value, String> {
        let mut results = Vec::new();
        for message in messages {
            results.push(self.process(message)?);
        }
        Ok(json!(results))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, sync::Mutex};
    struct Services {
        items: BTreeMap<String, TextualMemoryItem>,
        logs: Mutex<Vec<Value>>,
    }
    impl AddHandlerServices for Services {
        fn get(
            &self,
            user: &str,
            cube: &str,
            id: &str,
        ) -> Result<Option<TextualMemoryItem>, String> {
            if user != "alice" || cube != "cube" {
                return Err("denied".into());
            }
            Ok(self.items.get(id).cloned())
        }
        fn submit_logs(&self, _: &ScheduleMessageItem, events: &[Value]) -> Result<(), String> {
            self.logs.lock().unwrap().extend_from_slice(events);
            Ok(())
        }
    }
    #[test]
    fn add_changes_preserve_original_source_and_missing_ids() {
        let mut original = TextualMemoryItem::new("before");
        original.id = "original".into();
        let mut merged = TextualMemoryItem::new("after");
        merged.id = "merged".into();
        merged.metadata = json!({"info":{"merged_from":["original"]},"file_ids":["doc"]});
        let mut new = TextualMemoryItem::new("new");
        new.id = "new".into();
        let services = Arc::new(Services {
            items: [original, merged, new]
                .into_iter()
                .map(|i| (i.id.clone(), i))
                .collect(),
            logs: Mutex::new(Vec::new()),
        });
        let handler = AddMessageHandler::new(services.clone());
        let message:ScheduleMessageItem=serde_json::from_value(json!({"user_id":"alice","mem_cube_id":"cube","label":"add","content":"[\"merged\",\"new\",\"missing\"]","task_id":"batch","info":{"trigger_source":"Document"}})).unwrap();
        let report = handler.process(&message).unwrap();
        assert_eq!(report["added"], 1);
        assert_eq!(report["updated"], 1);
        assert_eq!(report["missing_ids"], json!(["missing"]));
        let logs = services.logs.lock().unwrap();
        let changes = &logs[0]["memcube_log_content"];
        assert_eq!(changes[0]["operation"], "ADD");
        assert_eq!(changes[1]["original_content"], "before");
        assert_eq!(changes[1]["source_doc_id"], "doc");
        assert_eq!(changes[1]["trigger_source"], "Document");
        drop(logs);
        let mut invalid = message.clone();
        invalid.content = "bad JSON".into();
        assert!(handler.process(&invalid).is_err());
        assert_eq!(services.logs.lock().unwrap().len(), 1);
        invalid = message.clone();
        invalid.user_id = "stranger".into();
        assert!(handler.process(&invalid).unwrap_err().contains("denied"));
        assert_eq!(services.logs.lock().unwrap().len(), 1);
        invalid = message.clone();
        invalid.content = "[\"\"]".into();
        assert!(handler.process(&invalid).is_err());
        invalid.label = "query".into();
        assert!(handler.process(&invalid).is_err());
        let playground = AddMessageHandler::with_mode(services.clone(), LogMode::Playground);
        playground.process(&message).unwrap();
        let logs = services.logs.lock().unwrap();
        assert_eq!(logs.len(), 3);
        assert_eq!(logs[1]["label"], "addMemory");
        assert_eq!(logs[2]["label"], "updateMemory");
        assert_eq!(logs[2]["memcube_log_content"][0]["content"], "after: after");
    }
}
