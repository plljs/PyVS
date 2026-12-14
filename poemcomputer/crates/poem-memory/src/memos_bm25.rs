//! Native numeric core for MemOS EnhancedBM25. Tokenization is supplied by the caller.
use std::collections::{BTreeMap, HashSet};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

pub struct GraphRecallRequest<'a> {
    pub query: &'a str,
    pub goal: &'a crate::memos_structured_recall::ParsedTaskGoal,
    pub memory_scope: &'a str,
    pub user_name: Option<&'a str>,
    pub search_filter: Option<&'a serde_json::Value>,
    pub top_k: usize,
    pub include_embedding: bool,
}
/// GraphMemoryRetriever._bm25_recall: constrain candidates before BM25 ranking.
pub fn recall_from_graph(
    store: &dyn crate::memos_structured_recall::StructuredGraphStore,
    retriever: Option<&NodeSearcher>,
    request: &GraphRecallRequest<'_>,
) -> Result<Vec<crate::memos::TextualMemoryItem>, String> {
    use serde_json::json;
    let Some(retriever) = retriever else {
        return Ok(vec![]);
    };
    let mut filters = vec![json!({"field":"memory_type","op":"=","value":request.memory_scope})];
    let mut name = request.user_name.unwrap_or("").to_owned();
    if let Some(filter) = request.search_filter {
        for (key, value) in filter
            .as_object()
            .ok_or("BM25 recall filter must be an object")?
        {
            name.push_str(
                value
                    .as_str()
                    .ok_or("BM25 corpus filter values must be strings")?,
            );
            filters.push(json!({"field":key,"op":"=","value":value}));
        }
    }
    let ids = store.ids_by_metadata(&json!(filters), request.user_name, Some("activated"))?;
    let nodes = store.get_nodes(&ids, request.include_embedding, request.user_name)?;
    let mut query = vec![request.query.to_owned()];
    for key in &request.goal.keys {
        if !query.contains(key) {
            query.push(key.clone());
        }
    }
    // Upstream EnhancedBM25.search degrades malformed/empty corpora to no hits.
    let selected = retriever
        .search_nodes(&query.join(" "), &nodes, &name, request.top_k, false)
        .unwrap_or_default();
    selected
        .into_iter()
        .map(|node| serde_json::from_value(node).map_err(|error| error.to_string()))
        .collect()
}

struct CachedCorpus {
    tokenizer_settings: (bool, bool),
    name: String,
    documents: Vec<String>,
    index: Arc<EnhancedBm25>,
}
/// Bounded process-local corpus cache. The lock is released before scoring.
pub struct NodeSearcher {
    pub tokenizer: crate::memos_fast_tokenizer::FastTokenizer,
    cache: Mutex<VecDeque<CachedCorpus>>,
}
impl Default for NodeSearcher {
    fn default() -> Self {
        Self {
            tokenizer: Default::default(),
            cache: Mutex::new(VecDeque::new()),
        }
    }
}
impl NodeSearcher {
    pub fn clear_cache(&self, name: Option<&str>) -> Result<(), String> {
        let mut cache = self.cache.lock().map_err(|_| "BM25 cache lock poisoned")?;
        if let Some(name) = name {
            cache.retain(|entry| entry.name != name);
        } else {
            cache.clear();
        }
        Ok(())
    }
    pub fn cache_names(&self) -> Result<Vec<String>, String> {
        Ok(self
            .cache
            .lock()
            .map_err(|_| "BM25 cache lock poisoned")?
            .iter()
            .map(|entry| entry.name.clone())
            .collect())
    }
    pub fn search_nodes(
        &self,
        query: &str,
        nodes: &[serde_json::Value],
        corpus_name: &str,
        top_k: usize,
        use_tfidf: bool,
    ) -> Result<Vec<serde_json::Value>, String> {
        if nodes.is_empty() || top_k == 0 {
            return Ok(vec![]);
        }
        let documents = nodes
            .iter()
            .map(|node| {
                let key = node["metadata"]["key"]
                    .as_str()
                    .ok_or("BM25 node metadata.key must be text")?;
                let tags = node["metadata"]["tags"]
                    .as_array()
                    .ok_or("BM25 node metadata.tags must be an array")?;
                let mut parts = vec![key];
                for tag in tags {
                    parts.push(tag.as_str().ok_or("BM25 tags must be strings")?);
                }
                Ok(parts.join(" "))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let cached = {
            let mut cache = self.cache.lock().map_err(|_| "BM25 cache lock poisoned")?;
            cache
                .iter()
                .position(|entry| {
                    entry.name == corpus_name
                        && entry.documents == documents
                        && entry.tokenizer_settings
                            == (self.tokenizer.use_jieba, self.tokenizer.use_stopwords)
                })
                .map(|position| {
                    let entry = cache.remove(position).unwrap();
                    let index = entry.index.clone();
                    cache.push_back(entry);
                    index
                })
        };
        let index = match cached {
            Some(index) => index,
            None => {
                let corpus = documents
                    .iter()
                    .map(|document| self.tokenizer.tokenize(document))
                    .collect::<Vec<_>>();
                let index = Arc::new(EnhancedBm25::new(&corpus)?);
                let mut cache = self.cache.lock().map_err(|_| "BM25 cache lock poisoned")?;
                cache.retain(|entry| entry.name != corpus_name);
                while cache.len() >= 100 {
                    cache.pop_front();
                }
                cache.push_back(CachedCorpus {
                    tokenizer_settings: (self.tokenizer.use_jieba, self.tokenizer.use_stopwords),
                    name: corpus_name.into(),
                    documents,
                    index: index.clone(),
                });
                index
            }
        };
        Ok(index
            .search(&self.tokenizer.tokenize(query), top_k, use_tfidf, 2)
            .into_iter()
            .map(|hit| nodes[hit.doc_index].clone())
            .collect())
    }
}

pub struct EnhancedBm25 {
    counts: Vec<BTreeMap<String, usize>>,
    lengths: Vec<usize>,
    idf: BTreeMap<String, f64>,
    tfidf_idf: BTreeMap<String, f64>,
    avgdl: f64,
}
#[derive(Debug, Clone)]
pub struct SearchHit {
    pub doc_index: usize,
    pub bm25_score: f64,
    pub tfidf_score: f64,
    pub combined_score: f64,
    pub rank: usize,
}
impl EnhancedBm25 {
    pub fn new(corpus: &[Vec<String>]) -> Result<Self, String> {
        if corpus.is_empty() {
            return Err("BM25 corpus is empty".into());
        }
        let mut frequencies = BTreeMap::<String, usize>::new();
        let mut counts = Vec::new();
        for doc in corpus {
            let mut count = BTreeMap::new();
            for token in doc {
                *count.entry(token.clone()).or_insert(0usize) += 1;
            }
            for token in count.keys() {
                *frequencies.entry(token.clone()).or_default() += 1;
            }
            counts.push(count);
        }
        if frequencies.is_empty() {
            return Err("BM25 vocabulary is empty".into());
        }
        let n = corpus.len() as f64;
        let mut idf = frequencies
            .iter()
            .map(|(token, &df)| {
                (
                    token.clone(),
                    (n - df as f64 + 0.5).ln() - (df as f64 + 0.5).ln(),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let floor = 0.25 * idf.values().sum::<f64>() / idf.len() as f64;
        for value in idf.values_mut() {
            if *value < 0.0 {
                *value = floor;
            }
        }
        let tfidf_idf = frequencies
            .iter()
            .map(|(token, &df)| (token.clone(), ((1.0 + n) / (1.0 + df as f64)).ln() + 1.0))
            .collect();
        let lengths = corpus.iter().map(Vec::len).collect::<Vec<_>>();
        let avgdl = lengths.iter().sum::<usize>() as f64 / n;
        Ok(Self {
            counts,
            lengths,
            idf,
            tfidf_idf,
            avgdl,
        })
    }
    pub fn scores(&self, query: &[String]) -> Vec<f64> {
        let mut seen = HashSet::new();
        let query = query
            .iter()
            .filter(|token| seen.insert(token.as_str()))
            .collect::<Vec<_>>();
        self.counts
            .iter()
            .zip(&self.lengths)
            .map(|(counts, &length)| {
                query
                    .iter()
                    .map(|token| {
                        let frequency = counts.get(token.as_str()).copied().unwrap_or(0) as f64;
                        self.idf.get(token.as_str()).copied().unwrap_or(0.0) * frequency * 2.5
                            / (frequency + 1.5 * (1.0 - 0.75 + 0.75 * length as f64 / self.avgdl))
                    })
                    .sum()
            })
            .collect()
    }
    pub fn tfidf_scores(&self, query: &[String]) -> Vec<f64> {
        let mut query_counts = BTreeMap::<&str, f64>::new();
        for token in query {
            if self.tfidf_idf.contains_key(token) {
                *query_counts.entry(token).or_default() += 1.0;
            }
        }
        let qnorm = query_counts
            .iter()
            .map(|(token, count)| (count * self.tfidf_idf[*token]).powi(2))
            .sum::<f64>()
            .sqrt();
        self.counts
            .iter()
            .map(|doc| {
                let norm = doc
                    .iter()
                    .map(|(token, &count)| (count as f64 * self.tfidf_idf[token]).powi(2))
                    .sum::<f64>()
                    .sqrt();
                if norm == 0.0 || qnorm == 0.0 {
                    return 0.0;
                }
                query_counts
                    .iter()
                    .map(|(token, count)| {
                        count
                            * doc.get(*token).copied().unwrap_or(0) as f64
                            * self.tfidf_idf[*token].powi(2)
                    })
                    .sum::<f64>()
                    / (norm * qnorm)
            })
            .collect()
    }
    pub fn search(
        &self,
        query: &[String],
        top_k: usize,
        use_tfidf: bool,
        multiplier: usize,
    ) -> Vec<SearchHit> {
        if top_k == 0 || multiplier == 0 {
            return vec![];
        }
        let scores = self.scores(query);
        let mut indices = (0..scores.len()).collect::<Vec<_>>();
        indices.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then_with(|| b.cmp(&a)));
        indices.truncate(top_k.saturating_mul(multiplier));
        let tfidf = if use_tfidf {
            self.tfidf_scores(query)
        } else {
            vec![0.0; scores.len()]
        };
        let mut hits = indices
            .into_iter()
            .map(|i| SearchHit {
                doc_index: i,
                bm25_score: scores[i],
                tfidf_score: tfidf[i],
                combined_score: if use_tfidf {
                    0.7 * scores[i] + 0.3 * tfidf[i]
                } else {
                    scores[i]
                },
                rank: 0,
            })
            .collect::<Vec<_>>();
        hits.sort_by(|a, b| {
            b.combined_score
                .total_cmp(&a.combined_score)
                .then_with(|| a.doc_index.cmp(&b.doc_index))
        });
        hits.truncate(top_k);
        for (i, hit) in hits.iter_mut().enumerate() {
            hit.rank = i + 1;
        }
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_recall_and_invalid_corpus_filter_do_not_query_graph() {
        use crate::memos_structured_recall::{ParsedTaskGoal, StructuredGraphStore};
        struct Never;
        impl StructuredGraphStore for Never {
            fn ids_by_metadata(
                &self,
                _: &serde_json::Value,
                _: Option<&str>,
                _: Option<&str>,
            ) -> Result<Vec<String>, String> {
                panic!("unexpected graph query")
            }
            fn get_nodes(
                &self,
                _: &[String],
                _: bool,
                _: Option<&str>,
            ) -> Result<Vec<serde_json::Value>, String> {
                panic!("unexpected node query")
            }
        }
        let goal = ParsedTaskGoal::default();
        let invalid = serde_json::json!({"session_id":123});
        let request = GraphRecallRequest {
            query: "query",
            goal: &goal,
            memory_scope: "LongTermMemory",
            user_name: None,
            search_filter: Some(&invalid),
            top_k: 5,
            include_embedding: false,
        };
        assert!(
            recall_from_graph(&Never, None, &request)
                .unwrap()
                .is_empty()
        );
        assert!(recall_from_graph(&Never, Some(&NodeSearcher::default()), &request).is_err());
    }
    #[test]
    fn node_search_rebuilds_changed_corpus_and_bounds_cache() {
        use serde_json::json;
        let searcher = NodeSearcher::default();
        let a = json!({"id":"a","metadata":{"key":"orchid","tags":["flowers"]}});
        let b = json!({"id":"b","metadata":{"key":"mountain","tags":["travel"]}});
        assert_eq!(
            searcher
                .search_nodes("orchid", &[a.clone(), b.clone()], "same", 1, true)
                .unwrap()[0]["id"],
            "a"
        );
        assert_eq!(
            searcher
                .search_nodes("orchid", &[b.clone(), a.clone()], "same", 1, true)
                .unwrap()[0]["id"],
            "a"
        );
        for i in 0..101 {
            searcher
                .search_nodes(
                    "orchid",
                    &[a.clone(), b.clone()],
                    &format!("corpus-{i}"),
                    1,
                    true,
                )
                .unwrap();
        }
        let names = searcher.cache_names().unwrap();
        assert_eq!(names.len(), 100);
        assert!(!names.contains(&"corpus-0".to_owned()));
        searcher.clear_cache(Some("corpus-1")).unwrap();
        assert_eq!(searcher.cache_names().unwrap().len(), 99);
        searcher.clear_cache(None).unwrap();
        assert!(searcher.cache_names().unwrap().is_empty());
        assert!(
            searcher
                .search_nodes(
                    "q",
                    &[json!({"metadata":{"key":"x","tags":[1]}})],
                    "invalid",
                    1,
                    false
                )
                .is_err()
        );
    }
    #[test]
    fn python_numeric_reference() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/memos-bm25-reference.json"))
                .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let corpus: Vec<Vec<String>> = serde_json::from_value(case["corpus"].clone()).unwrap();
            let query: Vec<String> = serde_json::from_value(case["query"].clone()).unwrap();
            let index = EnhancedBm25::new(&corpus).unwrap();
            for (key, actual) in [
                ("bm25", index.scores(&query)),
                ("tfidf", index.tfidf_scores(&query)),
            ] {
                for (got, expected) in actual.iter().zip(case[key].as_array().unwrap()) {
                    assert!(
                        (got - expected.as_f64().unwrap()).abs() < 1e-12,
                        "{key}: {case}"
                    );
                }
            }
            let hits = index.search(&query, 3, true, 2);
            assert_eq!(hits.len(), case["hits"].as_array().unwrap().len());
            for (hit, expected) in hits.iter().zip(case["hits"].as_array().unwrap()) {
                assert!(
                    (hit.combined_score - expected["combined_score"].as_f64().unwrap()).abs()
                        < 1e-12
                );
            }
            assert!(
                hits.windows(2)
                    .all(|pair| pair[0].combined_score >= pair[1].combined_score)
            );
        }
    }
}
