//! GraphMemoryRetriever fulltext recall, with canonical score-ordered hydration.
use crate::memos::TextualMemoryItem;
use serde_json::Value;

pub struct FulltextRecallRequest {
    pub query_words: Vec<String>,
    pub memory_scope: String,
    pub top_k: usize,
    pub max_num: usize,
    pub status: String,
    pub cube_name: Option<String>,
    pub user_name: Option<String>,
    pub search_filter: Option<Value>,
    pub search_priority: Option<Value>,
    pub include_embedding: bool,
}
pub trait FulltextRecallStore {
    fn search(&self, request: &FulltextRecallRequest) -> Result<Vec<Value>, String>;
    fn get_nodes(
        &self,
        ids: &[String],
        request: &FulltextRecallRequest,
    ) -> Result<Vec<Value>, String>;
}
pub fn retrieve(
    store: &dyn FulltextRecallStore,
    request: &FulltextRecallRequest,
) -> Result<Vec<TextualMemoryItem>, String> {
    if request.query_words.is_empty() {
        return Ok(vec![]);
    }
    // The upstream signature contains max_num but forwards every query word.
    let ranked = crate::memos_vector_recall::merge_hits(&store.search(request)?)?;
    if ranked.is_empty() {
        return Ok(vec![]);
    }
    let ids = ranked
        .iter()
        .map(|hit| hit["id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    crate::memos_vector_recall::hydrate_ranked_hits(&ranked, store.get_nodes(&ids, request)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn upstream_python_fulltext_reference() {
        struct Fixture(Value);
        impl FulltextRecallStore for Fixture {
            fn search(&self, request: &FulltextRecallRequest) -> Result<Vec<Value>, String> {
                assert_eq!(
                    serde_json::to_value(&request.query_words).unwrap(),
                    self.0["words"]
                );
                assert_eq!(request.search_filter, Some(json!({"user_id":"u"})));
                assert_eq!(request.search_priority, Some(json!({"session_id":"s"})));
                serde_json::from_value(self.0["hits"].clone()).map_err(|e| e.to_string())
            }
            fn get_nodes(
                &self,
                _: &[String],
                _: &FulltextRecallRequest,
            ) -> Result<Vec<Value>, String> {
                serde_json::from_value(self.0["nodes"].clone()).map_err(|e| e.to_string())
            }
        }
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-vector-recall-reference.json"
        ))
        .unwrap();
        for case in fixture["fulltext"].as_array().unwrap() {
            let request = FulltextRecallRequest {
                query_words: serde_json::from_value(case["words"].clone()).unwrap(),
                memory_scope: "LongTermMemory".into(),
                top_k: 3,
                max_num: 1,
                status: "activated".into(),
                cube_name: None,
                user_name: Some("cube".into()),
                search_filter: Some(json!({"user_id":"u"})),
                search_priority: Some(json!({"session_id":"s"})),
                include_embedding: false,
            };
            let output=retrieve(&Fixture(case.clone()),&request).unwrap().iter().map(|item|json!({"id":item.id,"memory":item.memory,"score":item.metadata["relativity"]})).collect::<Vec<_>>();
            assert_eq!(serde_json::to_value(output).unwrap(), case["expected"]);
        }
    }
    struct Store;
    impl FulltextRecallStore for Store {
        fn search(&self, request: &FulltextRecallRequest) -> Result<Vec<Value>, String> {
            assert_eq!(request.query_words.len(), 3);
            Ok(vec![
                json!({"id":"00000000-0000-0000-0000-000000000001","score":0.2}),
                json!({"id":"\"00000000-0000-0000-0000-000000000001\"","score":0.9}),
                json!({"id":"00000000-0000-0000-0000-000000000002","score":0.8}),
            ])
        }
        fn get_nodes(
            &self,
            ids: &[String],
            _: &FulltextRecallRequest,
        ) -> Result<Vec<Value>, String> {
            assert_eq!(ids.len(), 2);
            Ok(vec![json!({"id":ids[0],"memory":"original","metadata":{}})])
        }
    }
    #[test]
    fn duplicate_max_score_missing_nodes_and_unused_max_num_match_upstream() {
        let mut request = FulltextRecallRequest {
            query_words: vec!["a".into(), "b".into(), "c".into()],
            memory_scope: "LongTermMemory".into(),
            top_k: 5,
            max_num: 1,
            status: "activated".into(),
            cube_name: None,
            user_name: None,
            search_filter: None,
            search_priority: None,
            include_embedding: false,
        };
        let output = retrieve(&Store, &request).unwrap();
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].metadata["relativity"], 0.9);
        request.query_words.clear();
        assert!(retrieve(&Store, &request).unwrap().is_empty());
    }
}
