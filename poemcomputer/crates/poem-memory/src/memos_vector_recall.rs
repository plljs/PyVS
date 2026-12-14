//! GraphMemoryRetriever vector recall paths, deduplication and hydration.
use crate::memos::TextualMemoryItem;
use serde_json::{Value, json};

pub struct VectorRecallRequest {
    pub vectors: Vec<Vec<f64>>,
    pub memory_scope: String,
    pub top_k: usize,
    pub max_num: usize,
    pub status: String,
    pub cube_name: Option<String>,
    pub user_name: Option<String>,
    pub search_filter: Option<Value>,
    pub search_priority: Option<Value>,
    pub include_embedding: bool,
    pub lightweight: bool,
}
pub trait VectorRecallStore: Sync {
    /// Implementations must enforce scope, status and user visibility before returning hits.
    fn search(
        &self,
        vector: &[f64],
        request: &VectorRecallRequest,
        priority: Option<&Value>,
    ) -> Result<Vec<Value>, String>;
    fn get_nodes(
        &self,
        ids: &[String],
        request: &VectorRecallRequest,
    ) -> Result<Vec<Value>, String>;
    fn supports_lightweight(&self) -> bool {
        false
    }
}

/// Python `GraphMemoryRetriever.retrieve_from_cube` is a vector-only path that
/// validates the supported scopes, searches a named cube, then labels returned
/// memories as `OuterMemory`. Keep this separate from ordinary in-cube recall:
/// callers often rely on the label to distinguish imported memories.
pub fn retrieve_from_cube(
    store: &dyn VectorRecallStore,
    vectors: Vec<Vec<f64>>,
    memory_scope: &str,
    top_k: usize,
    cube_name: &str,
    user_name: Option<String>,
    include_embedding: bool,
    lightweight: bool,
) -> Result<Vec<TextualMemoryItem>, String> {
    if !matches!(
        memory_scope,
        "WorkingMemory" | "LongTermMemory" | "UserMemory"
    ) {
        return Err(format!("Unsupported memory scope: {memory_scope}"));
    }
    let mut items = retrieve(
        store,
        &VectorRecallRequest {
            vectors,
            memory_scope: memory_scope.to_owned(),
            top_k,
            max_num: 20,
            status: "activated".into(),
            cube_name: Some(cube_name.to_owned()),
            user_name,
            search_filter: None,
            search_priority: None,
            include_embedding,
            lightweight,
        },
    )?;
    for item in &mut items {
        if !item.metadata.is_object() {
            return Err("vector result metadata must be an object".into());
        }
        item.metadata["memory_type"] = Value::String("OuterMemory".into());
    }
    Ok(items)
}
fn search_path(
    store: &dyn VectorRecallStore,
    request: &VectorRecallRequest,
    priority: Option<&Value>,
) -> Result<Vec<Value>, String> {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    };
    let vectors = &request.vectors[..request.vectors.len().min(request.max_num)];
    if vectors.is_empty() {
        return Ok(vec![]);
    }
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .saturating_add(4)
        .min(32)
        .min(vectors.len());
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let (sender, receiver) = mpsc::channel();
        for _ in 0..workers {
            let sender = sender.clone();
            let next = &next;
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= vectors.len() {
                        break;
                    }
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        store.search(&vectors[index], request, priority)
                    }))
                    .unwrap_or_else(|_| Err("vector query worker panicked".into()));
                    if sender.send(result).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);
        let mut output = Vec::new();
        let mut error = None;
        for result in receiver {
            match result {
                Ok(hits) => output.extend(hits),
                Err(failure) => {
                    if error.is_none() {
                        error = Some(failure)
                    }
                }
            }
        }
        match error {
            Some(error) => Err(error),
            None => Ok(output),
        }
    })
}
pub fn retrieve(
    store: &dyn VectorRecallStore,
    request: &VectorRecallRequest,
) -> Result<Vec<TextualMemoryItem>, String> {
    if request.vectors.is_empty() {
        return Ok(vec![]);
    }
    let priority = request
        .search_priority
        .as_ref()
        .filter(|v| v.as_object().is_some_and(|m| !m.is_empty()));
    let hits = std::thread::scope(|scope| {
        let normal = scope.spawn(|| search_path(store, request, None));
        let preferred = if priority.is_some() {
            search_path(store, request, priority)
        } else {
            Ok(vec![])
        };
        let normal = normal
            .join()
            .map_err(|_| "vector recall worker panicked".to_owned())?;
        let mut output = normal?;
        output.extend(preferred?);
        Ok::<_, String>(output)
    })?;
    let ranked = merge_hits(&hits)?;
    if ranked.is_empty() {
        return Ok(vec![]);
    }
    if request.lightweight
        && store.supports_lightweight()
        && ranked
            .iter()
            .all(|hit| !hit["memory"].is_null() && !hit["memory_type"].is_null())
    {
        return ranked
            .into_iter()
            .map(|hit| {
                let mut metadata = hit.as_object().ok_or("invalid vector hit")?.clone();
                metadata.retain(|key, value| {
                    !matches!(key.as_str(), "id" | "memory" | "score") && !value.is_null()
                });
                metadata.insert("relativity".into(), hit["score"].clone());
                serde_json::from_value(
                    json!({"id":hit["id"],"memory":hit["memory"],"metadata":metadata}),
                )
                .map_err(|e| e.to_string())
            })
            .collect();
    }
    let ids = ranked
        .iter()
        .filter_map(|hit| hit["id"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    hydrate_ranked_hits(&ranked, store.get_nodes(&ids, request)?)
}
/// Restore hit order after an unordered canonical node fetch and attach relevance.
pub fn hydrate_ranked_hits(
    ranked: &[Value],
    records: Vec<Value>,
) -> Result<Vec<TextualMemoryItem>, String> {
    let mut nodes = std::collections::HashMap::new();
    for node in records {
        if let Some(id) = node.get("id").and_then(normalize_id) {
            nodes.insert(id, node);
        }
    }
    let mut output = Vec::new();
    for hit in ranked {
        if let Some(mut node) = nodes.remove(hit["id"].as_str().unwrap()) {
            if node.get("metadata").is_none() {
                node["metadata"] = json!({});
            }
            if !node["metadata"].is_object() {
                return Err("invalid vector node metadata".into());
            }
            node["metadata"]["relativity"] = hit["score"].clone();
            output.push(serde_json::from_value(node).map_err(|e| e.to_string())?);
        }
    }
    Ok(output)
}
fn normalize_id(id: &Value) -> Option<String> {
    let id = match id {
        Value::String(s) if !s.is_empty() => s.clone(),
        Value::Number(n) if n.as_f64() != Some(0.0) => n.to_string(),
        _ => return None,
    };
    Some(id.trim_matches(['\'', '"']).to_owned())
}
/// Highest score wins, ties retain the earliest hit; final equal-score order is stable.
pub fn merge_hits(hits: &[Value]) -> Result<Vec<Value>, String> {
    let mut output = Vec::<Value>::new();
    let mut positions = std::collections::HashMap::<String, usize>::new();
    for hit in hits {
        let Some(id) = hit.get("id").and_then(normalize_id) else {
            continue;
        };
        let score = hit
            .get("score")
            .map_or(Some(0.0), Value::as_f64)
            .filter(|n| n.is_finite())
            .ok_or("invalid vector score")?;
        let mut hit = hit.clone();
        hit["id"] = id.clone().into();
        hit["score"] = score.into();
        if let Some(&position) = positions.get(&id) {
            if score > output[position]["score"].as_f64().unwrap() {
                output[position] = hit;
            }
        } else {
            positions.insert(id, output.len());
            output.push(hit);
        }
    }
    output.sort_by(|a, b| {
        b["score"]
            .as_f64()
            .unwrap()
            .total_cmp(&a["score"].as_f64().unwrap())
    });
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    #[test]
    fn queries_overlap_and_failures_wait_for_all_queries() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc,
        };
        struct ConcurrentStore {
            sender: mpsc::Sender<()>,
            receiver: Mutex<mpsc::Receiver<()>>,
            calls: AtomicUsize,
            fail: bool,
        }
        impl VectorRecallStore for ConcurrentStore {
            fn search(
                &self,
                vector: &[f64],
                _: &VectorRecallRequest,
                _: Option<&Value>,
            ) -> Result<Vec<Value>, String> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                if vector[0] == 0.0 {
                    if self.fail {
                        return Err("query failure".into());
                    }
                    self.receiver
                        .lock()
                        .unwrap()
                        .recv_timeout(std::time::Duration::from_secs(3))
                        .map_err(|_| "queries did not overlap")?;
                } else {
                    self.sender.send(()).map_err(|_| "query receiver closed")?;
                }
                Ok(vec![
                    json!({"id":format!("{}",vector[0]),"score":vector[0]}),
                ])
            }
            fn get_nodes(
                &self,
                _: &[String],
                _: &VectorRecallRequest,
            ) -> Result<Vec<Value>, String> {
                unreachable!()
            }
        }
        let request = VectorRecallRequest {
            vectors: vec![vec![0.0], vec![1.0], vec![2.0]],
            memory_scope: "LongTermMemory".into(),
            top_k: 1,
            max_num: 2,
            status: "activated".into(),
            cube_name: None,
            user_name: None,
            search_filter: None,
            search_priority: None,
            include_embedding: false,
            lightweight: false,
        };
        for fail in [false, true] {
            let (sender, receiver) = mpsc::channel();
            let store = ConcurrentStore {
                sender,
                receiver: Mutex::new(receiver),
                calls: AtomicUsize::new(0),
                fail,
            };
            let result = search_path(&store, &request, None);
            assert_eq!(result.is_err(), fail);
            if fail {
                assert_eq!(result.unwrap_err(), "query failure");
            } else {
                assert_eq!(result.unwrap().len(), 2);
            }
            assert_eq!(store.calls.load(Ordering::SeqCst), 2);
        }
    }
    #[test]
    fn upstream_python_vector_reference() {
        struct Fixture(Value);
        impl VectorRecallStore for Fixture {
            fn search(
                &self,
                vector: &[f64],
                _: &VectorRecallRequest,
                priority: Option<&Value>,
            ) -> Result<Vec<Value>, String> {
                serde_json::from_value(
                    self.0["hits"]
                        [format!("{}:{}", vector[0] as usize, usize::from(priority.is_some()))]
                    .clone(),
                )
                .map_err(|e| e.to_string())
            }
            fn get_nodes(
                &self,
                _: &[String],
                _: &VectorRecallRequest,
            ) -> Result<Vec<Value>, String> {
                serde_json::from_value(self.0["nodes"].clone()).map_err(|e| e.to_string())
            }
            fn supports_lightweight(&self) -> bool {
                true
            }
        }
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-vector-recall-reference.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let request = VectorRecallRequest {
                vectors: serde_json::from_value(case["vectors"].clone()).unwrap(),
                memory_scope: "LongTermMemory".into(),
                top_k: 3,
                max_num: 2,
                status: "activated".into(),
                cube_name: None,
                user_name: None,
                search_filter: None,
                search_priority: case["preferred"]
                    .as_bool()
                    .unwrap()
                    .then(|| json!({"user_id":"u"})),
                include_embedding: false,
                lightweight: case["lightweight"].as_bool().unwrap(),
            };
            let output=retrieve(&Fixture(case.clone()),&request).unwrap().iter().map(|item|json!({"id":item.id,"memory":item.memory,"score":item.metadata["relativity"]})).collect::<Vec<_>>();
            assert_eq!(serde_json::to_value(output).unwrap(), case["expected"]);
        }
    }

    #[test]
    fn cube_recall_uses_named_cube_and_marks_outer_memory() {
        struct CubeStore;
        impl VectorRecallStore for CubeStore {
            fn search(
                &self,
                _: &[f64],
                request: &VectorRecallRequest,
                _: Option<&Value>,
            ) -> Result<Vec<Value>, String> {
                assert_eq!(request.cube_name.as_deref(), Some("archive"));
                assert_eq!(request.memory_scope, "LongTermMemory");
                assert_eq!(request.status, "activated");
                Ok(vec![
                    json!({"id":"00000000-0000-0000-0000-000000000001","score":0.75}),
                ])
            }
            fn get_nodes(
                &self,
                _: &[String],
                _: &VectorRecallRequest,
            ) -> Result<Vec<Value>, String> {
                Ok(vec![
                    json!({"id":"00000000-0000-0000-0000-000000000001","memory":"archived","metadata":{"memory_type":"LongTermMemory","key":"x"}}),
                ])
            }
        }
        let items = retrieve_from_cube(
            &CubeStore,
            vec![vec![0.2, 0.8]],
            "LongTermMemory",
            5,
            "archive",
            Some("alice".into()),
            false,
            false,
        )
        .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].metadata["memory_type"], "OuterMemory");
        assert_eq!(items[0].metadata["relativity"], 0.75);
        assert!(
            retrieve_from_cube(
                &CubeStore,
                vec![],
                "PreferenceMemory",
                5,
                "archive",
                None,
                false,
                false
            )
            .is_err()
        );
    }
    struct Store {
        calls: Mutex<Vec<bool>>,
        hydrations: Mutex<usize>,
    }
    impl VectorRecallStore for Store {
        fn search(
            &self,
            _: &[f64],
            _: &VectorRecallRequest,
            priority: Option<&Value>,
        ) -> Result<Vec<Value>, String> {
            self.calls.lock().unwrap().push(priority.is_some());
            Ok(vec![
                json!({"id":"00000000-0000-0000-0000-000000000001","score":if priority.is_some(){0.9}else{0.2},"memory":"light","memory_type":"LongTermMemory"}),
            ])
        }
        fn get_nodes(&self, ids: &[String], _: &VectorRecallRequest) -> Result<Vec<Value>, String> {
            *self.hydrations.lock().unwrap() += 1;
            Ok(vec![json!({"id":ids[0],"memory":"hydrated","metadata":{}})])
        }
        fn supports_lightweight(&self) -> bool {
            true
        }
    }
    #[test]
    fn priority_max_vector_limit_and_hydration() {
        let store = Store {
            calls: Mutex::new(vec![]),
            hydrations: Mutex::new(0),
        };
        let mut request = VectorRecallRequest {
            vectors: vec![vec![1.0]; 3],
            memory_scope: "LongTermMemory".into(),
            top_k: 1,
            max_num: 2,
            status: "activated".into(),
            cube_name: None,
            user_name: None,
            search_filter: None,
            search_priority: Some(json!({"user_id":"u"})),
            include_embedding: false,
            lightweight: false,
        };
        let result = retrieve(&store, &request).unwrap();
        assert_eq!(result[0].memory, "hydrated");
        assert_eq!(result[0].metadata["relativity"], 0.9);
        assert_eq!(store.calls.lock().unwrap().len(), 4);
        request.lightweight = true;
        let result = retrieve(&store, &request).unwrap();
        assert_eq!(result[0].memory, "light");
        assert_eq!(*store.hydrations.lock().unwrap(), 1);
    }
}
