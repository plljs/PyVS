//! Executable assembly of the GraphMemoryRetriever branches and their providers.
use crate::{
    memos::TextualMemoryItem,
    memos_bm25::NodeSearcher,
    memos_fulltext_recall::FulltextRecallStore,
    memos_graph_recall::{RecallBackend, RecallBranch, RecallRequest},
    memos_structured_recall::{ParsedTaskGoal, StructuredGraphStore},
    memos_vector_recall::VectorRecallStore,
};

pub trait WorkingMemoryStore: Sync {
    /// Return activated WorkingMemory in the bound user/cube, applying search_filter.
    fn working_memories(&self, request: &RecallRequest) -> Result<Vec<TextualMemoryItem>, String>;
}
pub struct BoundRetriever<'a> {
    pub graph: &'a (dyn StructuredGraphStore + Sync),
    pub vectors: &'a dyn VectorRecallStore,
    pub fulltext: &'a (dyn FulltextRecallStore + Sync),
    pub working: &'a dyn WorkingMemoryStore,
    pub bm25: Option<&'a NodeSearcher>,
    pub lightweight_vectors: bool,
}
impl BoundRetriever<'_> {
    pub fn retrieve(&self, request: &RecallRequest) -> Result<Vec<TextualMemoryItem>, String> {
        if request.memory_scope != "WorkingMemory" {
            serde_json::from_value::<ParsedTaskGoal>(request.parsed_goal.clone())
                .map_err(|e| format!("invalid parsed task goal: {e}"))?;
        }
        crate::memos_graph_recall::retrieve(self, request, self.bm25.is_some())
    }

    /// Retrieve vector matches from a named external Cube through the same
    /// provider binding used by hybrid recall. Upstream exposes this as
    /// `GraphMemoryRetriever.retrieve_from_cube`; it intentionally remains a
    /// vector-only path and labels the results `OuterMemory`.
    pub fn retrieve_from_cube(
        &self,
        vectors: Vec<Vec<f64>>,
        memory_scope: &str,
        top_k: usize,
        cube_name: &str,
        user_name: Option<String>,
        include_embedding: bool,
        lightweight: bool,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        crate::memos_vector_recall::retrieve_from_cube(
            self.vectors,
            vectors,
            memory_scope,
            top_k,
            cube_name,
            user_name,
            include_embedding,
            lightweight,
        )
    }
}
impl RecallBackend for BoundRetriever<'_> {
    fn recall(
        &self,
        branch: RecallBranch,
        request: &RecallRequest,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        let goal = || {
            serde_json::from_value::<ParsedTaskGoal>(request.parsed_goal.clone())
                .map_err(|e| format!("invalid parsed task goal: {e}"))
        };
        match branch {
            RecallBranch::Working => self.working.working_memories(request),
            RecallBranch::Graph => crate::memos_structured_recall::retrieve(
                self.graph,
                &goal()?,
                &request.memory_scope,
                request.user_name.as_deref(),
                request.include_embedding,
                request.use_fast_graph,
            ),
            RecallBranch::Vector => crate::memos_vector_recall::retrieve(
                self.vectors,
                &crate::memos_vector_recall::VectorRecallRequest {
                    vectors: request.query_embedding.clone(),
                    memory_scope: request.memory_scope.clone(),
                    top_k: request.top_k,
                    max_num: 20,
                    status: "activated".into(),
                    cube_name: None,
                    user_name: request.user_name.clone(),
                    search_filter: request.search_filter.clone(),
                    search_priority: request.search_priority.clone(),
                    include_embedding: request.include_embedding,
                    lightweight: self.lightweight_vectors,
                },
            ),
            RecallBranch::Bm25 => crate::memos_bm25::recall_from_graph(
                self.graph,
                self.bm25,
                &crate::memos_bm25::GraphRecallRequest {
                    query: &request.query,
                    goal: &goal()?,
                    memory_scope: &request.memory_scope,
                    user_name: request.user_name.as_deref(),
                    search_filter: request.id_filter.as_ref(),
                    top_k: request.top_k,
                    include_embedding: request.include_embedding,
                },
            ),
            RecallBranch::Fulltext => crate::memos_fulltext_recall::retrieve(
                self.fulltext,
                &crate::memos_fulltext_recall::FulltextRecallRequest {
                    query_words: goal()?.keys,
                    memory_scope: request.memory_scope.clone(),
                    top_k: request.top_k,
                    max_num: 5,
                    status: "activated".into(),
                    cube_name: None,
                    user_name: request.user_name.clone(),
                    search_filter: request.search_filter.clone(),
                    search_priority: request.search_priority.clone(),
                    include_embedding: request.include_embedding,
                },
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    struct Store;
    fn id() -> String {
        "00000000-0000-0000-0000-000000000001".into()
    }
    fn node() -> Value {
        json!({"id":id(),"memory":"orchid fact","metadata":{"key":"orchid","tags":["garden"],"memory_type":"LongTermMemory"}})
    }
    impl StructuredGraphStore for Store {
        fn ids_by_metadata(
            &self,
            filters: &Value,
            _: Option<&str>,
            _: Option<&str>,
        ) -> Result<Vec<String>, String> {
            assert!(
                filters
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|filter| filter["field"] == "memory_type")
            );
            Ok(vec![id()])
        }
        fn get_nodes(&self, _: &[String], _: bool, _: Option<&str>) -> Result<Vec<Value>, String> {
            Ok(vec![node()])
        }
    }
    impl VectorRecallStore for Store {
        fn search(
            &self,
            _: &[f64],
            request: &crate::memos_vector_recall::VectorRecallRequest,
            _: Option<&Value>,
        ) -> Result<Vec<Value>, String> {
            assert_eq!(request.search_filter, Some(json!({"status":"visible"})));
            Ok(vec![json!({"id":id(),"score":0.8})])
        }
        fn get_nodes(
            &self,
            _: &[String],
            _: &crate::memos_vector_recall::VectorRecallRequest,
        ) -> Result<Vec<Value>, String> {
            Ok(vec![node()])
        }
    }
    impl FulltextRecallStore for Store {
        fn search(
            &self,
            request: &crate::memos_fulltext_recall::FulltextRecallRequest,
        ) -> Result<Vec<Value>, String> {
            assert_eq!(request.query_words, vec!["orchid"]);
            assert_eq!(request.search_priority, Some(json!({"user_id":"u"})));
            Ok(vec![json!({"id":id(),"score":0.9})])
        }
        fn get_nodes(
            &self,
            _: &[String],
            _: &crate::memos_fulltext_recall::FulltextRecallRequest,
        ) -> Result<Vec<Value>, String> {
            Ok(vec![node()])
        }
    }
    impl WorkingMemoryStore for Store {
        fn working_memories(&self, _: &RecallRequest) -> Result<Vec<TextualMemoryItem>, String> {
            Ok(vec![serde_json::from_value(node()).unwrap()])
        }
    }
    #[test]
    fn assembled_branches_execute_and_fulltext_wins_last_duplicate() {
        let store = Store;
        let bm25 = NodeSearcher::default();
        let retriever = BoundRetriever {
            graph: &store,
            vectors: &store,
            fulltext: &store,
            working: &store,
            bm25: Some(&bm25),
            lightweight_vectors: false,
        };
        let mut request = RecallRequest {
            query: "orchid".into(),
            parsed_goal: json!({"keys":["orchid"]}),
            top_k: 5,
            memory_scope: "LongTermMemory".into(),
            query_embedding: vec![vec![1.0, 0.0]],
            search_filter: Some(json!({"status":"visible"})),
            search_priority: Some(json!({"user_id":"u"})),
            user_name: Some("cube".into()),
            id_filter: Some(json!({"session_id":"s"})),
            use_fast_graph: true,
            include_embedding: false,
        };
        let output = retriever.retrieve(&request).unwrap();
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].metadata["relativity"], 0.9);
        assert_eq!(bm25.cache_names().unwrap(), vec!["cubes"]);
        request.memory_scope = "WorkingMemory".into();
        request.parsed_goal = json!("unused invalid goal");
        assert_eq!(retriever.retrieve(&request).unwrap().len(), 1);
        request.memory_scope = "LongTermMemory".into();
        assert!(
            retriever
                .retrieve(&request)
                .unwrap_err()
                .starts_with("invalid parsed task goal:")
        );
    }

    #[test]
    fn bound_retriever_exposes_named_cube_vector_path() {
        struct CubeStore;
        impl VectorRecallStore for CubeStore {
            fn search(
                &self,
                _: &[f64],
                request: &crate::memos_vector_recall::VectorRecallRequest,
                _: Option<&Value>,
            ) -> Result<Vec<Value>, String> {
                assert_eq!(request.cube_name.as_deref(), Some("external-cube"));
                assert_eq!(request.memory_scope, "LongTermMemory");
                assert_eq!(request.user_name.as_deref(), Some("owner"));
                Ok(vec![json!({"id":id(),"score":0.75})])
            }
            fn get_nodes(
                &self,
                _: &[String],
                request: &crate::memos_vector_recall::VectorRecallRequest,
            ) -> Result<Vec<Value>, String> {
                assert_eq!(request.cube_name.as_deref(), Some("external-cube"));
                Ok(vec![node()])
            }
        }
        let graph = Store;
        let cube = CubeStore;
        let retriever = BoundRetriever {
            graph: &graph,
            vectors: &cube,
            fulltext: &graph,
            working: &graph,
            bm25: None,
            lightweight_vectors: false,
        };
        let items = retriever
            .retrieve_from_cube(
                vec![vec![1.0, 0.0]],
                "LongTermMemory",
                4,
                "external-cube",
                Some("owner".into()),
                false,
                false,
            )
            .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].metadata["memory_type"], "OuterMemory");
        assert_eq!(items[0].metadata["relativity"], 0.75);
    }
}
