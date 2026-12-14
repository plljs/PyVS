//! Dependency-injected preference memory, matching upstream SimplePreferenceTextMemory.
//!
//! Upstream inherits all operations from PreferenceTextMemory and only replaces
//! construction. Components own their model/embedder/reranker dependencies; this
//! facade does not construct a second provider or silently select naive algorithms.
use crate::memos::TextualMemoryItem;
use crate::memos_cube::{CubeExtraction, TextualMemoryBackend};
use serde_json::{Map, Value};
use std::sync::Arc;

pub trait PreferenceExtractor: Send + Sync {
    fn extract(
        &self,
        conversations: &[Vec<Value>],
        msg_type: &str,
        info: &Map<String, Value>,
        max_workers: usize,
    ) -> Result<CubeExtraction, String>;
}
pub trait PreferenceAdder: Send + Sync {
    fn add(&self, items: Vec<TextualMemoryItem>) -> Result<Vec<String>, String>;
}
pub trait PreferenceRetriever: Send + Sync {
    fn retrieve(
        &self,
        query: &str,
        top_k: usize,
        info: Option<&Map<String, Value>>,
        search_filter: &Map<String, Value>,
    ) -> Result<Vec<TextualMemoryItem>, String>;
}
pub struct SimplePreferenceTextMemory {
    extractor: Arc<dyn PreferenceExtractor>,
    adder: Arc<dyn PreferenceAdder>,
    retriever: Arc<dyn PreferenceRetriever>,
    storage: Arc<dyn TextualMemoryBackend>,
}
impl SimplePreferenceTextMemory {
    pub fn new(
        extractor: Arc<dyn PreferenceExtractor>,
        adder: Arc<dyn PreferenceAdder>,
        retriever: Arc<dyn PreferenceRetriever>,
        storage: Arc<dyn TextualMemoryBackend>,
    ) -> Self {
        Self {
            extractor,
            adder,
            retriever,
            storage,
        }
    }
    /// PreferenceTextMemory.search always overwrites status with activated.
    /// Clone the input rather than mutating caller-owned JSON as Python does.
    pub fn search_with_filter(
        &self,
        query: &str,
        top_k: usize,
        info: Option<&Map<String, Value>>,
        search_filter: Option<&Value>,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        let mut filter = search_filter
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        filter.insert("status".into(), Value::String("activated".into()));
        self.retriever.retrieve(query, top_k, info, &filter)
    }
}
impl TextualMemoryBackend for SimplePreferenceTextMemory {
    fn get(&self, id: &str) -> Result<Option<TextualMemoryItem>, String> {
        self.storage.get(id)
    }
    fn delete(&self, ids: &[String]) -> Result<(), String> {
        self.storage.delete(ids)
    }
    fn initialize(&self) -> Result<(), String> {
        self.storage.initialize()
    }
    fn add(&self, items: Vec<TextualMemoryItem>) -> Result<(), String> {
        self.adder.add(items).map(|_| ())
    }
    fn add_with_ids(&self, items: Vec<TextualMemoryItem>) -> Result<Vec<String>, String> {
        self.adder.add(items)
    }
    fn get_memory(
        &self,
        conversations: &[Vec<Value>],
        msg_type: &str,
        info: &Map<String, Value>,
        max_workers: usize,
    ) -> Result<CubeExtraction, String> {
        self.extractor
            .extract(conversations, msg_type, info, max_workers)
    }
    fn update(&self, _: &str, _: TextualMemoryItem) -> Result<(), String> {
        Err(
            "SimplePreferenceTextMemory inherits unimplemented upstream update; use add/merge"
                .into(),
        )
    }
    fn get_all(&self) -> Result<Vec<TextualMemoryItem>, String> {
        self.storage.get_all()
    }
    fn search(&self, query: &str, top_k: usize) -> Result<Vec<TextualMemoryItem>, String> {
        self.search_with_filter(query, top_k, None, None)
    }
    fn search_context(
        &self,
        query: &str,
        top_k: usize,
        mode: &str,
        search: &crate::memos_cube::SearchContext,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        search.validate()?;
        if !matches!(mode, "fast" | "fine") {
            return Err("invalid preference search mode".into());
        }
        if search.search_priority.is_some() {
            return Err("preference search does not support search_priority".into());
        }
        self.search_with_filter(
            query,
            top_k,
            Some(&search.info),
            search.search_filter.as_ref(),
        )
    }
    fn export_snapshot(&self) -> Result<Value, String> {
        self.storage.export_snapshot()
    }
    fn import_snapshot(&self, snapshot: Value) -> Result<(), String> {
        self.storage.import_snapshot(snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;
    #[derive(Default)]
    struct Components {
        calls: Mutex<Vec<Value>>,
    }
    impl PreferenceExtractor for Components {
        fn extract(
            &self,
            messages: &[Vec<Value>],
            kind: &str,
            info: &Map<String, Value>,
            max_workers: usize,
        ) -> Result<CubeExtraction, String> {
            self.calls.lock().unwrap().push(json!({"operation":"extract","messages":messages,"kind":kind,"info":info,"max_workers":max_workers}));
            Ok(CubeExtraction {
                memories: vec![TextualMemoryItem::new("extracted")],
                failures: vec![],
            })
        }
    }
    impl PreferenceAdder for Components {
        fn add(&self, items: Vec<TextualMemoryItem>) -> Result<Vec<String>, String> {
            let memories = items
                .iter()
                .map(|item| json!({"id":item.id,"memory":item.memory}))
                .collect::<Vec<_>>();
            self.calls
                .lock()
                .unwrap()
                .push(json!({"operation":"add","memories":memories}));
            Ok(vec!["merged-existing-id".into()])
        }
    }
    impl PreferenceRetriever for Components {
        fn retrieve(
            &self,
            query: &str,
            top_k: usize,
            info: Option<&Map<String, Value>>,
            filter: &Map<String, Value>,
        ) -> Result<Vec<TextualMemoryItem>, String> {
            self.calls.lock().unwrap().push(json!({"operation":"retrieve","query":query,"top_k":top_k,"info":info,"filter":filter}));
            Ok(vec![])
        }
    }
    impl TextualMemoryBackend for Components {
        fn add(&self, _: Vec<TextualMemoryItem>) -> Result<(), String> {
            Err("storage must not replace injected adder".into())
        }
        fn update(&self, _: &str, _: TextualMemoryItem) -> Result<(), String> {
            Err("storage update must not run".into())
        }
        fn get_all(&self) -> Result<Vec<TextualMemoryItem>, String> {
            Ok(vec![])
        }
        fn search(&self, _: &str, _: usize) -> Result<Vec<TextualMemoryItem>, String> {
            Err("storage must not replace injected retriever".into())
        }
        fn export_snapshot(&self) -> Result<Value, String> {
            Ok(json!({"custom":[]}))
        }
        fn import_snapshot(&self, value: Value) -> Result<(), String> {
            if value == json!({"custom":[]}) {
                Ok(())
            } else {
                Err("bad snapshot".into())
            }
        }
    }
    #[test]
    fn simple_preference_matches_actual_upstream_injected_component_calls() {
        let reference: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-simple-preference-reference.json"
        ))
        .unwrap();
        assert_eq!(reference["inherits_operations"], true);
        assert_eq!(reference["injected_dependencies"], 7);
        assert_eq!(reference["upstream_simple_has_config"], false);
        assert_eq!(reference["config_factory_registers_simple"], false);
        assert_eq!(reference["memory_factory_registers_simple"], true);
        let components = Arc::new(Components::default());
        let memory = SimplePreferenceTextMemory::new(
            components.clone(),
            components.clone(),
            components.clone(),
            components.clone(),
        );
        let info = json!({"user_id":"alice"});
        let extracted = memory
            .get_memory(
                &[vec![json!({"role":"user","content":"tea"})]],
                "conversation",
                info.as_object().unwrap(),
                3,
            )
            .unwrap();
        assert_eq!(extracted.memories[0].memory, "extracted");
        let mut item = TextualMemoryItem::new("tea");
        item.id = "original-id".into();
        assert_eq!(
            memory.add_with_ids(vec![item]).unwrap(),
            vec!["merged-existing-id"]
        );
        for filter in [
            Value::Null,
            json!([]),
            json!({"topic":"tea","status":"deleted"}),
        ] {
            memory
                .search_with_filter("tea", 2, info.as_object(), Some(&filter))
                .unwrap();
            if filter.is_object() {
                assert_eq!(filter["status"], "deleted");
            }
        }
        assert_eq!(
            json!(*components.calls.lock().unwrap()),
            reference["events"]
        );
        assert!(
            memory
                .update("id", TextualMemoryItem::new("x"))
                .unwrap_err()
                .contains("unimplemented")
        );
        let snapshot = memory.export_snapshot().unwrap();
        memory.import_snapshot(snapshot).unwrap();
    }
    #[test]
    fn simple_preference_preserves_component_failure_without_storage_fallback() {
        struct Failed;
        impl PreferenceAdder for Failed {
            fn add(&self, _: Vec<TextualMemoryItem>) -> Result<Vec<String>, String> {
                Err("custom merge failed".into())
            }
        }
        let components = Arc::new(Components::default());
        let memory = SimplePreferenceTextMemory::new(
            components.clone(),
            Arc::new(Failed),
            components.clone(),
            components.clone(),
        );
        assert_eq!(
            memory.add_with_ids(vec![]).unwrap_err(),
            "custom merge failed"
        );
        assert!(components.calls.lock().unwrap().is_empty());
    }
}
