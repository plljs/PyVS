use poem_app_server::memos_retrieval::{MemoryRetriever, SearchOptions};
use poem_app_server::*;
use poem_db::MemoryEntry;
use serde_json::json;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Semantic {
    seen: Mutex<Vec<Vec<String>>>,
}
impl MemoryRetriever for Semantic {
    fn scores(&self, _: &str, entries: &[MemoryEntry]) -> Result<Vec<(String, f64)>, String> {
        self.seen
            .lock()
            .unwrap()
            .push(entries.iter().map(|e| e.value.clone()).collect());
        let mut scores = entries
            .iter()
            .map(|e| (e.id.clone(), 0.9))
            .collect::<Vec<_>>();
        scores.push(("foreign-record".into(), 1.0));
        Ok(scores)
    }
    fn rerank(
        &self,
        _: &str,
        entries: &[MemoryEntry],
    ) -> Result<Option<Vec<(String, f64)>>, String> {
        self.seen.lock().unwrap().push(
            entries
                .iter()
                .map(|e| format!("rerank:{}", e.value))
                .collect(),
        );
        let mut scores = entries
            .iter()
            .map(|e| (e.id.clone(), if e.key == "2" { 0.99 } else { 0.1 }))
            .collect::<Vec<_>>();
        scores.push(("foreign-record".into(), 1.0));
        Ok(Some(scores))
    }
}
fn identity(cube: &str) -> MemoryIdentity {
    serde_json::from_value(json!({"workspaceId":"w","cubeId":cube,"userId":"u","sessionId":"s"}))
        .unwrap()
}

#[tokio::test]
async fn metadata_and_cube_filters_precede_semantic_ranking_and_top_k() {
    let dir = tempfile::tempdir().unwrap();
    let model = Arc::new(Semantic::default());
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap()
        .with_retriever(model.clone());
    for (cube, key, text, kind) in [
        ("a", "1", "orchid flower", "allowed"),
        ("a", "2", "rose flower", "excluded"),
        ("b", "3", "foreign flower", "allowed"),
    ] {
        api.add(AddMemoryRequest {
            identity: identity(cube),
            key: key.into(),
            value: text.into(),
            scope: Default::default(),
            metadata: Some(json!({"category":kind})),
        })
        .await
        .unwrap();
    }
    let response = api
        .search_with_options(
            SearchMemoryRequest {
                identity: identity("a"),
                query: "botanical specimen".into(),
                limit: 1,
            },
            SearchOptions {
                filter: Some(json!({"and":[{"category":"allowed"},{"key":{"in":["1","3"]}}]})),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(response.memories.len(), 1);
    assert_eq!(response.memories[0].value, "orchid flower");
    assert_eq!(model.seen.lock().unwrap()[0], vec!["orchid flower"]);
    assert_eq!(model.seen.lock().unwrap()[1], vec!["rerank:orchid flower"]);
}

#[tokio::test]
async fn embedding_mmr_filters_near_duplicate_text() {
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap()
        .with_retriever(Arc::new(Semantic::default()));
    for (key, text, embedding) in [
        (
            "1",
            "The user prefers orchid flowers in their home garden.",
            json!([1.0, 0.0]),
        ),
        (
            "2",
            "The user prefers orchid flowers in their home garden!",
            json!([1.0, 0.0]),
        ),
        (
            "3",
            "A completely distinct memory about mountain travel.",
            json!([0.0, 1.0]),
        ),
    ] {
        api.add(AddMemoryRequest {
            identity: identity("a"),
            key: key.into(),
            value: text.into(),
            scope: Default::default(),
            metadata: Some(json!({"embedding":embedding})),
        })
        .await
        .unwrap();
    }
    let output = api
        .search_with_options(
            SearchMemoryRequest {
                identity: identity("a"),
                query: "query".into(),
                limit: 3,
            },
            SearchOptions {
                dedup: "mmr".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(output.memories.len(), 2);
    assert!(output.memories.iter().any(|e| e.key == "2"));
    assert!(output.memories.iter().any(|e| e.key == "3"));
}

#[tokio::test]
async fn rerank_changes_top_k_and_can_be_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let model = Arc::new(Semantic::default());
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap()
        .with_retriever(model.clone());
    for (key, value) in [("1", "first"), ("2", "second")] {
        api.add(AddMemoryRequest {
            identity: identity("a"),
            key: key.into(),
            value: value.into(),
            scope: Default::default(),
            metadata: None,
        })
        .await
        .unwrap();
    }
    let request = SearchMemoryRequest {
        identity: identity("a"),
        query: "query".into(),
        limit: 1,
    };
    let result = api
        .search_with_options(request.clone(), SearchOptions::default())
        .await
        .unwrap();
    assert_eq!(result.memories[0].key, "2");
    assert_eq!(model.seen.lock().unwrap()[1].len(), 2);
    model.seen.lock().unwrap().clear();
    api.search_with_options(
        request,
        SearchOptions {
            rerank: false,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(model.seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn local_ranking_dedup_and_filter_errors_have_defined_behavior() {
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap();
    for (key, text) in [
        ("1", "red orchid flower"),
        ("2", "red orchid flower"),
        ("3", "blue orchid plant"),
    ] {
        api.add(AddMemoryRequest {
            identity: identity("a"),
            key: key.into(),
            value: text.into(),
            scope: Default::default(),
            metadata: None,
        })
        .await
        .unwrap();
    }
    let request = SearchMemoryRequest {
        identity: identity("a"),
        query: "orchid unknown".into(),
        limit: 10,
    };
    let result = api
        .search_with_options(
            request.clone(),
            SearchOptions {
                dedup: "mmr".into(),
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(
        result,
        Err(poem_app_server::memory_api::MemoryApiError::Unsupported(_))
    ));
    assert!(
        api.search_with_options(
            request.clone(),
            SearchOptions {
                filter: Some(json!({"key":{"unknown_operator":1}})),
                ..Default::default()
            }
        )
        .await
        .is_err()
    );
    assert!(
        api.search_with_options(
            request,
            SearchOptions {
                mode: "fine".into(),
                ..Default::default()
            }
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn sqlite_graph_neighbors_enter_search_and_hops_are_configurable() {
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("graph-search.sqlite"))
        .await
        .unwrap();
    let mut rows = Vec::new();
    for (key, text) in [
        ("1", "orchid anchor"),
        ("2", "tropical climate"),
        ("3", "humidity care"),
        ("4", "watering schedule"),
    ] {
        rows.push(
            api.add(AddMemoryRequest {
                identity: identity("a"),
                key: key.into(),
                value: text.into(),
                scope: Default::default(),
                metadata: None,
            })
            .await
            .unwrap()
            .memory,
        );
    }
    let store = api.sqlite_store();
    for pair in rows.windows(2) {
        store
            .add_memory_edge(
                &poem_db::MemoryAccessContext::system(),
                &pair[0].id,
                &pair[1].id,
                "RELATED",
            )
            .await
            .unwrap();
    }
    for (hops, count) in [(0, 1), (1, 2), (3, 4)] {
        let response = api
            .search_with_options(
                SearchMemoryRequest {
                    identity: identity("a"),
                    query: "orchid".into(),
                    limit: 10,
                },
                SearchOptions {
                    graph_max_hops: hops,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(response.memories.len(), count, "hops={hops}");
        assert_eq!(response.memories[0].id, rows[0].id);
    }
}

#[tokio::test]
async fn exhausted_model_budget_falls_back_and_records_metrics() {
    struct Exhaust;
    impl MemoryRetriever for Exhaust {
        fn scores(
            &self,
            query: &str,
            entries: &[MemoryEntry],
        ) -> Result<Vec<(String, f64)>, String> {
            Ok(poem_app_server::memos_retrieval::lexical_scores(
                query, entries,
            ))
        }
        fn task_queries(&self, query: &str) -> Result<Option<Vec<String>>, String> {
            for _ in 0..9 {
                poem_memory::memos_operation_budget::reserve_current(1)?;
            }
            Ok(Some(vec![query.into()]))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("budget.sqlite"))
        .await
        .unwrap()
        .with_retriever(Arc::new(Exhaust));
    api.add(AddMemoryRequest {
        identity: identity("a"),
        key: "1".into(),
        value: "orchid evidence".into(),
        scope: Default::default(),
        metadata: None,
    })
    .await
    .unwrap();
    let response = api
        .search_with_options(
            SearchMemoryRequest {
                identity: identity("a"),
                query: "orchid".into(),
                limit: 10,
            },
            SearchOptions {
                mode: "fine".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(response.memories.len(), 1);
    let value: f64 = sqlx::query_scalar(
        "SELECT value FROM metrics WHERE metric_type='memos.search.budget_exceeded'",
    )
    .fetch_one(api.sqlite_store().pool())
    .await
    .unwrap();
    assert_eq!(value, 1.0);
}
