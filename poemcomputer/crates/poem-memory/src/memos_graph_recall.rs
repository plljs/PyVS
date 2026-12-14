//! GraphMemoryRetriever hybrid orchestration (MemOS Apache-2.0 adaptation).
use crate::memos::TextualMemoryItem;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecallBranch {
    Working,
    Graph,
    Vector,
    Bm25,
    Fulltext,
}
#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecallRequest {
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub parsed_goal: Value,
    pub top_k: usize,
    pub memory_scope: String,
    #[serde(default)]
    pub query_embedding: Vec<Vec<f64>>,
    #[serde(default)]
    pub search_filter: Option<Value>,
    #[serde(default)]
    pub search_priority: Option<Value>,
    #[serde(default)]
    pub user_name: Option<String>,
    #[serde(default)]
    pub id_filter: Option<Value>,
    #[serde(default)]
    pub use_fast_graph: bool,
    #[serde(default)]
    pub include_embedding: bool,
}
/// Backends must enforce their user/cube visibility before returning candidates.
/// BM25 uses id_filter, while vector/fulltext use search_filter/search_priority.
pub trait RecallBackend: Sync {
    fn recall(
        &self,
        branch: RecallBranch,
        request: &RecallRequest,
    ) -> Result<Vec<TextualMemoryItem>, String>;
}

/// Expand a bounded local graph when a native graph backend is unavailable.
/// The callback returns outgoing IDs; callers apply their own visibility rules.
pub fn expand_ids(
    seeds: &[String],
    max_hops: usize,
    neighbors: impl Fn(&str) -> Result<Vec<String>, String>,
) -> Result<Vec<String>, String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut frontier = seeds.to_vec();
    for seed in seeds {
        seen.insert(seed.clone());
    }
    for _ in 0..max_hops {
        let mut next = Vec::new();
        for id in frontier {
            for neighbor in neighbors(&id)? {
                if seen.insert(neighbor.clone()) {
                    next.push(neighbor);
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    Ok(seen.into_iter().collect())
}

pub fn retrieve(
    backend: &dyn RecallBackend,
    request: &RecallRequest,
    use_bm25: bool,
) -> Result<Vec<TextualMemoryItem>, String> {
    if !matches!(
        request.memory_scope.as_str(),
        "WorkingMemory"
            | "LongTermMemory"
            | "UserMemory"
            | "ToolSchemaMemory"
            | "ToolTrajectoryMemory"
            | "RawFileMemory"
            | "SkillMemory"
            | "PreferenceMemory"
    ) {
        return Err(format!(
            "Unsupported memory scope: {}",
            request.memory_scope
        ));
    }
    if request.memory_scope == "WorkingMemory" {
        let mut items = backend.recall(RecallBranch::Working, request)?;
        items.truncate(request.top_k);
        return Ok(items);
    }
    std::thread::scope(|scope| {
        // Three workers including this calling thread; join all jobs even on error.
        let graph_budget = crate::memos_operation_budget::BudgetScope::capture();
        let vector_budget = graph_budget.clone();
        let graph = scope.spawn(move || match graph_budget {
            Some(budget) => budget.run(|| backend.recall(RecallBranch::Graph, request)),
            None => backend.recall(RecallBranch::Graph, request),
        });
        let vector = scope.spawn(move || match vector_budget {
            Some(budget) => budget.run(|| backend.recall(RecallBranch::Vector, request)),
            None => backend.recall(RecallBranch::Vector, request),
        });
        let bm25 = if use_bm25 {
            backend.recall(RecallBranch::Bm25, request)
        } else {
            Ok(vec![])
        };
        let fulltext = if request.use_fast_graph {
            backend.recall(RecallBranch::Fulltext, request)
        } else {
            Ok(vec![])
        };
        let graph = graph
            .join()
            .map_err(|_| "graph recall worker panicked".to_owned());
        let vector = vector
            .join()
            .map_err(|_| "vector recall worker panicked".to_owned());
        merge_branches([graph??, vector??, bm25?, fulltext?])
    })
}

/// Python dict semantics: first insertion fixes position, last duplicate replaces value.
pub fn merge_branches(
    branches: impl IntoIterator<Item = Vec<TextualMemoryItem>>,
) -> Result<Vec<TextualMemoryItem>, String> {
    let mut positions = std::collections::HashMap::new();
    let mut output = Vec::new();
    for item in branches.into_iter().flatten() {
        if let Some(&position) = positions.get(&item.id) {
            output[position] = item;
        } else {
            positions.insert(item.id.clone(), output.len());
            output.push(item);
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    #[test]
    fn upstream_python_hybrid_reference() {
        struct FixtureBackend(serde_json::Value);
        impl RecallBackend for FixtureBackend {
            fn recall(
                &self,
                branch: RecallBranch,
                _: &RecallRequest,
            ) -> Result<Vec<TextualMemoryItem>, String> {
                let key = match branch {
                    RecallBranch::Working => "working",
                    RecallBranch::Graph => "graph",
                    RecallBranch::Vector => "vector",
                    RecallBranch::Bm25 => "bm25",
                    RecallBranch::Fulltext => "fulltext",
                };
                serde_json::from_value(self.0[key].clone()).map_err(|e| e.to_string())
            }
        }
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-hybrid-recall-reference.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let mut request = request();
            request.memory_scope = case["scope"].as_str().unwrap().into();
            request.top_k = case["top_k"].as_u64().unwrap() as usize;
            request.use_fast_graph = case["fast_graph"].as_bool().unwrap();
            let output = retrieve(
                &FixtureBackend(case["branches"].clone()),
                &request,
                case["use_bm25"].as_bool().unwrap(),
            )
            .unwrap();
            let actual = output
                .iter()
                .map(|item| serde_json::json!({"id":item.id,"memory":item.memory}))
                .collect::<Vec<_>>();
            let expected = case["expected"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| serde_json::json!({"id":item["id"],"memory":item["memory"]}))
                .collect::<Vec<_>>();
            assert_eq!(actual, expected);
        }
    }
    struct Backend {
        calls: Mutex<Vec<RecallBranch>>,
    }
    impl RecallBackend for Backend {
        fn recall(
            &self,
            branch: RecallBranch,
            _: &RecallRequest,
        ) -> Result<Vec<TextualMemoryItem>, String> {
            self.calls.lock().unwrap().push(branch);
            let ids = match branch {
                RecallBranch::Working => vec!["w1", "w2"],
                RecallBranch::Graph => vec!["shared", "graph"],
                RecallBranch::Vector => vec!["shared", "vector"],
                RecallBranch::Bm25 => vec!["bm25", "shared"],
                RecallBranch::Fulltext => vec!["fulltext", "shared"],
            };
            Ok(ids
                .into_iter()
                .map(|id| {
                    let mut item = TextualMemoryItem::new(format!("{branch:?}"));
                    item.id = id.into();
                    item
                })
                .collect())
        }
    }
    fn request() -> RecallRequest {
        RecallRequest {
            query: "q".into(),
            parsed_goal: serde_json::json!({"keys":["q"]}),
            top_k: 1,
            memory_scope: "LongTermMemory".into(),
            query_embedding: vec![],
            search_filter: None,
            search_priority: None,
            user_name: Some("cube".into()),
            id_filter: None,
            use_fast_graph: true,
            include_embedding: false,
        }
    }
    #[test]
    fn hybrid_merge_keeps_first_position_and_last_value_without_global_truncation() {
        let backend = Backend {
            calls: Mutex::new(vec![]),
        };
        let items = retrieve(&backend, &request(), true).unwrap();
        assert_eq!(
            items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            vec!["shared", "graph", "vector", "bm25", "fulltext"]
        );
        assert_eq!(items[0].memory, "Fulltext");
        assert_eq!(backend.calls.lock().unwrap().len(), 4);
    }
    #[test]
    fn working_short_circuits_and_unsupported_scope_never_calls_backend() {
        let backend = Backend {
            calls: Mutex::new(vec![]),
        };
        let mut request = request();
        request.memory_scope = "WorkingMemory".into();
        assert_eq!(retrieve(&backend, &request, true).unwrap().len(), 1);
        assert_eq!(*backend.calls.lock().unwrap(), vec![RecallBranch::Working]);
        request.memory_scope = "OuterMemory".into();
        assert!(retrieve(&backend, &request, true).is_err());
        assert_eq!(backend.calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn bounded_graph_expansion_reaches_three_hops_without_cycles() {
        let result = expand_ids(&["a".into()], 3, |id| {
            Ok(match id {
                "a" => vec!["b".into()],
                "b" => vec!["c".into()],
                "c" => vec!["d".into(), "a".into()],
                _ => vec![],
            })
        })
        .unwrap();
        assert_eq!(result, vec!["a", "b", "c", "d"]);
    }
}
