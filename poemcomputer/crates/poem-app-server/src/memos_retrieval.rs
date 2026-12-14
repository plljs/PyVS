//! Common canonical-record ranking used by search, chat and agent adapters.
use crate::memory_api::MemoryApiError;
use poem_db::MemoryEntry;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

pub trait MemoryRetriever: Send + Sync {
    fn uses_native_graph(&self) -> bool {
        false
    }
    fn has_remote_cube(&self, _identity: &crate::memory_api::MemoryIdentity) -> bool {
        false
    }
    /// Return a request-bound remote snapshot and ranker. The ranker owns the
    /// original backend records out of band; response metadata is never authority.
    fn bind_remote(
        self: std::sync::Arc<Self>,
        _identity: &crate::memory_api::MemoryIdentity,
    ) -> Result<Option<(Vec<MemoryEntry>, std::sync::Arc<dyn MemoryRetriever>)>, String> {
        Ok(None)
    }
    /// AdvancedSearcher is an explicit deep operation, separate from fine parsing.
    fn supports_deep_search(&self) -> bool {
        false
    }
    fn advanced_generate(&self, _prompt: &str) -> Result<String, String> {
        Err("AdvancedSearcher model is not bound".into())
    }

    fn scores(&self, query: &str, entries: &[MemoryEntry]) -> Result<Vec<(String, f64)>, String>;
    /// TaskGoalParser queries for fine/mixture retrieval. None means no reasoner is bound.
    fn task_queries(&self, _query: &str) -> Result<Option<Vec<String>>, String> {
        Ok(None)
    }
    fn embeddings(&self, _entries: &[MemoryEntry]) -> Result<Option<Vec<Vec<f64>>>, String> {
        Ok(None)
    }
    /// Optional second-stage scores; receives only filtered recall candidates.
    fn rerank(
        &self,
        _query: &str,
        _entries: &[MemoryEntry],
    ) -> Result<Option<Vec<(String, f64)>>, String> {
        Ok(None)
    }
}

/// Request-bound graph priors augment the same ranker used by ordinary search.
pub(crate) struct GraphExpandedRetriever {
    pub inner: Option<std::sync::Arc<dyn MemoryRetriever>>,
    pub priors: std::collections::HashMap<String, f64>,
}
impl MemoryRetriever for GraphExpandedRetriever {
    fn supports_deep_search(&self) -> bool {
        self.inner
            .as_ref()
            .is_some_and(|r| r.supports_deep_search())
    }
    fn advanced_generate(&self, prompt: &str) -> Result<String, String> {
        self.inner
            .as_ref()
            .ok_or("no advanced model")?
            .advanced_generate(prompt)
    }
    fn task_queries(&self, query: &str) -> Result<Option<Vec<String>>, String> {
        self.inner
            .as_ref()
            .map(|r| r.task_queries(query))
            .unwrap_or(Ok(None))
    }
    fn embeddings(&self, entries: &[MemoryEntry]) -> Result<Option<Vec<Vec<f64>>>, String> {
        self.inner
            .as_ref()
            .map(|r| r.embeddings(entries))
            .unwrap_or(Ok(None))
    }
    fn rerank(
        &self,
        query: &str,
        entries: &[MemoryEntry],
    ) -> Result<Option<Vec<(String, f64)>>, String> {
        self.inner
            .as_ref()
            .map(|r| r.rerank(query, entries))
            .unwrap_or(Ok(None))
    }
    fn scores(&self, query: &str, entries: &[MemoryEntry]) -> Result<Vec<(String, f64)>, String> {
        let mut scores = match &self.inner {
            Some(inner) => inner.scores(query, entries)?,
            None => lexical_scores(query, entries),
        };
        for entry in entries {
            if let Some(prior) = self.priors.get(&entry.id) {
                if let Some((_, score)) = scores.iter_mut().find(|(id, _)| id == &entry.id) {
                    *score = score.max(*prior);
                } else {
                    scores.push((entry.id.clone(), *prior));
                }
            }
        }
        Ok(scores)
    }
}

pub fn lexical_scores(query: &str, entries: &[MemoryEntry]) -> Vec<(String, f64)> {
    let query = query.trim().to_lowercase();
    let terms = tokens(&query);
    entries
        .iter()
        .map(|e| {
            let text = format!("{} {}", e.key, e.value).to_lowercase();
            let score = if query.is_empty() || text.contains(&query) {
                1.0
            } else {
                terms.iter().filter(|t| text.contains(t.as_str())).count() as f64
                    / terms.len().max(1) as f64
            };
            (e.id.clone(), score)
        })
        .collect()
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchOptions {
    pub filter: Option<Value>,
    #[serde(deserialize_with = "deserialize_dedup")]
    pub dedup: String,
    pub relativity: f64,
    pub mode: String,
    pub deep: bool,
    /// Local SQLite traversal depth; zero disables expansion.
    pub graph_max_hops: u32,
    pub include_preference: bool,
    pub pref_top_k: usize,
    pub rerank: bool,
}
fn deserialize_dedup<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_else(|| "exact".into()))
}
impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            filter: None,
            dedup: "none".into(),
            relativity: 0.0,
            mode: "fast".into(),
            deep: false,
            graph_max_hops: 3,
            include_preference: true,
            pref_top_k: 6,
            rerank: true,
        }
    }
}

fn invalid(message: &str) -> MemoryApiError {
    MemoryApiError::Validation(message.into())
}
impl SearchOptions {
    pub fn validate(&self) -> Result<(), MemoryApiError> {
        // Execution checks that fine/mixture have a bound task parser.
        if !matches!(self.mode.as_str(), "fast" | "fine" | "mixture") {
            return Err(invalid("unsupported search mode"));
        }
        if !matches!(self.dedup.as_str(), "none" | "no" | "exact" | "sim" | "mmr")
            || !self.relativity.is_finite()
            || !(0.0..=1.0).contains(&self.relativity)
            || self.graph_max_hops > 3
            || self.pref_top_k > 1000
        {
            return Err(invalid("invalid search options"));
        }
        if let Some(filter) = &self.filter {
            validate_filter(filter, 0)?;
        }
        Ok(())
    }
}
fn validate_filter(filter: &Value, depth: usize) -> Result<(), MemoryApiError> {
    if depth > 16 {
        return Err(invalid("filter nesting exceeds limit"));
    }
    let fields = filter
        .as_object()
        .ok_or_else(|| invalid("filter must be an object"))?;
    if fields.len() > 128 {
        return Err(invalid("too many filter fields"));
    }
    for (field, value) in fields {
        if matches!(field.as_str(), "and" | "or") {
            let children = value
                .as_array()
                .filter(|a| a.len() <= 128)
                .ok_or_else(|| invalid("filter and/or must be an array"))?;
            for child in children {
                validate_filter(child, depth + 1)?;
            }
        } else if let Some(ops) = value.as_object() {
            if ops.is_empty() {
                return Err(invalid("filter comparison must not be empty"));
            }
            for (op, value) in ops {
                if !matches!(
                    op.as_str(),
                    "eq" | "ne" | "gt" | "gte" | "lt" | "lte" | "in"
                ) {
                    return Err(invalid("unsupported filter operator"));
                }
                if op == "in" && !value.is_array() {
                    return Err(invalid("filter in requires an array"));
                }
            }
        }
    }
    Ok(())
}

fn field_value(entry: &MemoryEntry, key: &str) -> Value {
    match key {
        "id" => entry.id.clone().into(),
        "key" => entry.key.clone().into(),
        "created_at" => entry.created_at.into(),
        "updated_at" => entry.updated_at.into(),
        "memory" => entry.value.clone().into(),
        "scope" => entry.scope.as_str().into(),
        _ => {
            let mut v = &entry.metadata;
            for key in key.strip_prefix("metadata.").unwrap_or(key).split('.') {
                v = &v[key];
            }
            v.clone()
        }
    }
}
pub(crate) fn matches_filter(e: &MemoryEntry, filter: &Value) -> bool {
    filter.as_object().is_some_and(|fields| {
        fields.iter().all(|(field, expected)| {
            if field == "and" {
                return expected
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|f| matches_filter(e, f));
            }
            if field == "or" {
                return expected
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|f| matches_filter(e, f));
            }
            let actual = field_value(e, field);
            let Some(ops) = expected.as_object() else {
                return actual == *expected;
            };
            ops.iter().all(|(op, value)| {
                let order = match (actual.as_f64(), value.as_f64()) {
                    (Some(a), Some(b)) => a.partial_cmp(&b),
                    _ => actual.as_str().zip(value.as_str()).map(|(a, b)| a.cmp(b)),
                };
                match op.as_str() {
                    "eq" => actual == *value,
                    "ne" => actual != *value,
                    "in" => value.as_array().unwrap().contains(&actual),
                    "gt" => order.is_some_and(|o| o.is_gt()),
                    "gte" => order.is_some_and(|o| o.is_ge()),
                    "lt" => order.is_some_and(|o| o.is_lt()),
                    "lte" => order.is_some_and(|o| o.is_le()),
                    _ => false,
                }
            })
        })
    })
}
fn tokens(s: &str) -> HashSet<String> {
    let lower = s.to_lowercase();
    let mut tokens = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect::<HashSet<_>>();
    let c = lower
        .chars()
        .filter(|c| !c.is_ascii() && !c.is_whitespace())
        .collect::<Vec<_>>();
    tokens.extend(c.windows(2).map(|w| w.iter().collect::<String>()));
    tokens
}
/// Capture the exact model/second-stage scores used by the canonical ranker.
/// This preserves metric values through AdvancedSearcher's cross-query merges.
fn rank_scored_entries(
    query: &str,
    entries: Vec<MemoryEntry>,
    limit: usize,
    options: &SearchOptions,
    retriever: &dyn MemoryRetriever,
) -> Result<(Vec<MemoryEntry>, std::collections::HashMap<String, f64>), MemoryApiError> {
    struct Capture<'a> {
        inner: &'a dyn MemoryRetriever,
        scores: std::sync::Mutex<std::collections::HashMap<String, f64>>,
    }
    impl MemoryRetriever for Capture<'_> {
        fn scores(
            &self,
            query: &str,
            entries: &[MemoryEntry],
        ) -> Result<Vec<(String, f64)>, String> {
            let values = self.inner.scores(query, entries)?;
            self.scores
                .lock()
                .map_err(|_| "score capture lock poisoned")?
                .extend(values.iter().cloned());
            Ok(values)
        }
        fn rerank(
            &self,
            query: &str,
            entries: &[MemoryEntry],
        ) -> Result<Option<Vec<(String, f64)>>, String> {
            let values = self.inner.rerank(query, entries)?;
            if let Some(values) = &values {
                self.scores
                    .lock()
                    .map_err(|_| "score capture lock poisoned")?
                    .extend(values.iter().cloned());
            }
            Ok(values)
        }
        fn embeddings(&self, entries: &[MemoryEntry]) -> Result<Option<Vec<Vec<f64>>>, String> {
            self.inner.embeddings(entries)
        }
    }
    let capture = Capture {
        inner: retriever,
        scores: Default::default(),
    };
    let entries = rank_entries(query, entries, limit, options, Some(&capture))?;
    let scores = capture
        .scores
        .into_inner()
        .map_err(|_| MemoryApiError::ServiceUnavailable("score capture lock poisoned".into()))?;
    Ok((entries, scores))
}
/// Runtime provenance is separate from metadata; stored flags cannot authorize synthesis.
pub(crate) struct RetrievedEntries {
    pub memories: Vec<MemoryEntry>,
    pub synthesis_sources: std::collections::HashMap<String, std::sync::Arc<Vec<MemoryEntry>>>,
}
impl RetrievedEntries {
    pub fn revalidate(self, current: &[MemoryEntry]) -> Vec<MemoryEntry> {
        let current = current
            .iter()
            .map(|entry| (entry.id.as_str(), entry))
            .collect::<std::collections::HashMap<_, _>>();
        self.memories
            .into_iter()
            .filter(|entry| {
                if let Some(sources) = self.synthesis_sources.get(&entry.id) {
                    !sources.is_empty()
                        && sources.iter().all(|source| {
                            current
                                .get(source.id.as_str())
                                .is_some_and(|now| *now == source)
                        })
                } else {
                    current
                        .get(entry.id.as_str())
                        .is_some_and(|now| *now == entry)
                }
            })
            .collect()
    }
}
pub(crate) fn retrieve_entries(
    query: &str,
    entries: Vec<MemoryEntry>,
    limit: usize,
    options: &SearchOptions,
    retriever: Option<&dyn MemoryRetriever>,
) -> Result<RetrievedEntries, MemoryApiError> {
    options.validate()?;
    if !options.deep {
        return Ok(RetrievedEntries {
            memories: rank_entries(query, entries, limit, options, retriever)?,
            synthesis_sources: Default::default(),
        });
    }
    if limit > 1000 || query.len() > 16 * 1024 || entries.len() > 10000 {
        return Err(invalid("deep search quota or request exceeds limit"));
    }
    let retriever = retriever
        .filter(|model| model.supports_deep_search())
        .ok_or_else(|| {
            MemoryApiError::Unsupported(
                "deep search requires memoryProcessLlm or memoryRecallLlm for AdvancedSearcher"
                    .into(),
            )
        })?;
    struct Advanced<'a> {
        candidates: &'a [MemoryEntry],
        retriever: &'a dyn MemoryRetriever,
        options: SearchOptions,
        evidence: std::sync::Mutex<std::collections::BTreeMap<String, MemoryEntry>>,
        calls: std::sync::atomic::AtomicUsize,
    }
    impl poem_memory::memos_advanced_search::AdvancedBackend for Advanced<'_> {
        fn retrieve(
            &self,
            query: &str,
            top_k: usize,
        ) -> Result<Vec<(poem_memory::memos::TextualMemoryItem, f64)>, String> {
            if self
                .calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                >= 64
                || query.len() > 16 * 1024
            {
                return Err("advanced expansion exceeds resource limit".into());
            }
            let (entries, scores) = rank_scored_entries(
                query,
                self.candidates.to_vec(),
                top_k,
                &self.options,
                self.retriever,
            )
            .map_err(|e| e.to_string())?;
            entries
                .into_iter()
                .map(|entry| {
                    self.evidence
                        .lock()
                        .map_err(|_| "advanced evidence lock poisoned")?
                        .insert(entry.id.clone(), entry.clone());
                    let mut item = poem_memory::memos::TextualMemoryItem::new(&entry.value);
                    let score = if query.trim().is_empty() && scores.is_empty() {
                        1.0
                    } else {
                        *scores
                            .get(&entry.id)
                            .ok_or("missing advanced recall score")?
                    };
                    item.id = entry.id;
                    item.metadata = entry.metadata;
                    item.metadata
                        .as_object_mut()
                        .ok_or("invalid canonical metadata")?
                        .entry("memory_type")
                        .or_insert_with(|| Value::String("LongTermMemory".into()));
                    Ok((item, score))
                })
                .collect()
        }
        fn generate(&self, prompt: &str) -> Result<String, String> {
            self.retriever.advanced_generate(prompt)
        }
    }
    // Upstream deep_search explicitly recalls FAST; fine parsing stays independent.
    let mut fast = options.clone();
    fast.deep = false;
    fast.mode = "fast".into();
    let backend = Advanced {
        candidates: &entries,
        retriever,
        options: fast,
        evidence: Default::default(),
        calls: Default::default(),
    };
    let results = if limit == 0 {
        vec![]
    } else {
        poem_memory::memos_advanced_search::deep_search(&backend, query, limit)
            .map_err(MemoryApiError::ServiceUnavailable)?
    };
    let sources = std::sync::Arc::new(
        backend
            .evidence
            .into_inner()
            .map_err(|_| {
                MemoryApiError::ServiceUnavailable("advanced evidence lock poisoned".into())
            })?
            .into_values()
            .collect::<Vec<_>>(),
    );
    let mut memories = Vec::new();
    let mut synthesis_sources = std::collections::HashMap::new();
    for item in results {
        if let Some(entry) = entries.iter().find(|entry| entry.id == item.id) {
            if entry.value != item.memory {
                return Err(MemoryApiError::ServiceUnavailable(
                    "advanced result changed canonical record text".into(),
                ));
            }
            memories.push(entry.clone());
        } else if let Some(source) = sources.first() {
            let mut entry = source.clone();
            entry.id = item.id;
            entry.key = format!("advanced:{}", entry.id);
            entry.value = item.memory;
            entry.metadata = item.metadata;
            entry.metadata["mem_cube_id"] = source.metadata["mem_cube_id"].clone();
            entry.metadata["ephemeral"] = Value::Bool(true);
            entry.metadata["source_memory_ids"] =
                serde_json::json!(sources.iter().map(|e| &e.id).collect::<Vec<_>>());
            entry.source = "advanced_search".into();
            entry.embedding_model = None;
            entry.embedding_version = None;
            entry.embedding_dimension = None;
            entry.embedding_normalized = false;
            synthesis_sources.insert(entry.id.clone(), sources.clone());
            memories.push(entry);
        }
    }
    Ok(RetrievedEntries {
        memories,
        synthesis_sources,
    })
}

pub fn rank_entries(
    query: &str,
    entries: Vec<MemoryEntry>,
    limit: usize,
    options: &SearchOptions,
    retriever: Option<&dyn MemoryRetriever>,
) -> Result<Vec<MemoryEntry>, MemoryApiError> {
    if options.deep {
        return Ok(retrieve_entries(query, entries, limit, options, retriever)?.memories);
    }
    options.validate()?;
    if limit == 0 {
        return Ok(Vec::new());
    }
    let entries = entries
        .into_iter()
        .filter(|e| options.include_preference || e.metadata["memory_type"] != "PreferenceMemory")
        .filter(|e| options.filter.as_ref().is_none_or(|f| matches_filter(e, f)))
        .collect::<Vec<_>>();
    let original_query = query.trim();
    let query = original_query.to_lowercase();
    let scores = if !query.is_empty() && options.mode != "fast" {
        let retriever = retriever.ok_or_else(|| {
            MemoryApiError::Unsupported(
                "fine/mixture retrieval requires a configured memoryRecallLlm task parser".into(),
            )
        })?;
        let queries = retriever
            .task_queries(original_query)
            .map_err(MemoryApiError::ServiceUnavailable)?
            .ok_or_else(|| {
                MemoryApiError::Unsupported(
                    "fine/mixture retrieval requires a configured memoryRecallLlm task parser"
                        .into(),
                )
            })?;
        let queries = if options.mode == "mixture" {
            std::iter::once(original_query.to_owned())
                .chain(queries)
                .collect::<Vec<_>>()
        } else {
            queries
        };
        let mut seen = HashSet::new();
        let mut merged = std::collections::HashMap::<String, f64>::new();
        for query in queries
            .into_iter()
            .filter(|q| !q.trim().is_empty() && seen.insert(q.clone()))
        {
            for (id, score) in retriever
                .scores(&query, &entries)
                .map_err(MemoryApiError::ServiceUnavailable)?
            {
                if score.is_finite() {
                    merged
                        .entry(id)
                        .and_modify(|old| *old = old.max(score))
                        .or_insert(score);
                }
            }
        }
        Some(merged.into_iter().collect())
    } else if !query.is_empty() {
        retriever
            .map(|r| r.scores(original_query, &entries))
            .transpose()
            .map_err(MemoryApiError::ServiceUnavailable)?
    } else {
        None
    };
    let scores = scores.map(|s| s.into_iter().collect::<std::collections::HashMap<_, _>>());
    let terms = tokens(&query);
    let mut ranked = entries
        .into_iter()
        .filter_map(|e| {
            let score = if query.is_empty() {
                1.0
            } else if let Some(scores) = &scores {
                *scores.get(&e.id)?
            } else {
                let text = format!("{} {}", e.key, e.value).to_lowercase();
                if text.contains(&query) {
                    1.0
                } else {
                    terms.iter().filter(|t| text.contains(t.as_str())).count() as f64
                        / terms.len().max(1) as f64
                }
            };
            (score.is_finite() && (query.is_empty() || score > 0.0) && score >= options.relativity)
                .then_some((score, e))
        })
        .collect::<Vec<_>>();
    if let Some(retriever) = retriever.filter(|_| options.rerank) {
        let candidates = ranked.iter().map(|(_, e)| e.clone()).collect::<Vec<_>>();
        if let Some(scores) = retriever
            .rerank(original_query, &candidates)
            .map_err(MemoryApiError::ServiceUnavailable)?
        {
            let scores = scores
                .into_iter()
                .collect::<std::collections::HashMap<_, _>>();
            ranked = ranked
                .into_iter()
                .filter_map(|(_, entry)| {
                    scores
                        .get(&entry.id)
                        .copied()
                        .filter(|score| score.is_finite())
                        .map(|score| (score, entry))
                })
                .collect();
        }
    }
    ranked.sort_by(|(a, x), (b, y)| {
        b.total_cmp(a)
            .then_with(|| y.updated_at.cmp(&x.updated_at))
            .then_with(|| x.id.cmp(&y.id))
    });
    if options.dedup == "sim" && ranked.len() > 1 {
        // SearchHandler._dedup_text_memories compares embedding cosine, strictly
        // above 0.92, across text buckets. Preference memories are left untouched.
        let text = ranked
            .iter()
            .filter(|(_, e)| e.metadata["memory_type"] != "PreferenceMemory")
            .map(|(_, e)| e.clone())
            .collect::<Vec<_>>();
        if text.len() > 1 {
            let mut vectors = text
                .iter()
                .map(|e| {
                    serde_json::from_value::<Vec<f64>>(e.metadata["embedding"].clone())
                        .ok()
                        .filter(|v| !v.is_empty())
                })
                .collect::<Vec<_>>();
            let missing = vectors
                .iter()
                .enumerate()
                .filter_map(|(i, v)| v.is_none().then_some(i))
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                let documents = missing.iter().map(|&i| text[i].clone()).collect::<Vec<_>>();
                let generated = retriever
                    .map(|r| r.embeddings(&documents))
                    .transpose()
                    .map_err(MemoryApiError::ServiceUnavailable)?
                    .flatten()
                    .ok_or_else(|| {
                        MemoryApiError::Unsupported(
                            "sim deduplication requires stored or configured embeddings".into(),
                        )
                    })?;
                if generated.len() != missing.len() {
                    return Err(MemoryApiError::ServiceUnavailable(
                        "sim embedding count mismatch".into(),
                    ));
                }
                for (index, vector) in missing.into_iter().zip(generated) {
                    vectors[index] = Some(vector);
                }
            }
            let normalized = poem_api::memos_mmr::normalize_embeddings(
                &vectors.into_iter().map(Option::unwrap).collect::<Vec<_>>(),
            )
            .map_err(MemoryApiError::ServiceUnavailable)?;
            let mut selected = Vec::<usize>::new();
            for i in 0..text.len() {
                if selected.iter().all(|&j| {
                    normalized[i]
                        .iter()
                        .zip(&normalized[j])
                        .map(|(a, b)| a * b)
                        .sum::<f64>()
                        <= 0.92
                }) {
                    selected.push(i);
                }
            }
            let ids = selected
                .into_iter()
                .map(|i| text[i].id.as_str())
                .collect::<HashSet<_>>();
            ranked.retain(|(_, e)| {
                e.metadata["memory_type"] == "PreferenceMemory" || ids.contains(e.id.as_str())
            });
        }
    }
    if options.dedup == "mmr" && ranked.len() > 1 {
        let prune = std::env::var("MEMOS_MMR_CANDIDATE_PRUNING_ENABLED").is_ok_and(|value| {
            !matches!(
                value.trim().to_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            )
        });
        return rank_mmr(
            ranked,
            limit.min(1000),
            options.pref_top_k,
            retriever,
            prune,
        );
    }
    let mut selected: Vec<MemoryEntry> = Vec::new();
    let mut exact = HashSet::new();
    let mut preferences = 0;
    for (_, e) in ranked {
        if selected.len() >= limit.min(1000) {
            break;
        }
        if !matches!(options.dedup.as_str(), "none" | "no" | "sim") {
            let normalized = e
                .value
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            if !exact.insert(normalized) {
                continue;
            }
        }
        if e.metadata["memory_type"] == "PreferenceMemory" {
            if preferences >= options.pref_top_k {
                continue;
            }
            preferences += 1;
        }
        selected.push(e);
    }
    Ok(selected)
}

/// Prune before requesting missing vectors, preserving upstream text/preference
/// flatten order. Missing model configuration is an error, never a different MMR.
fn rank_mmr(
    ranked: Vec<(f64, MemoryEntry)>,
    limit: usize,
    pref_top_k: usize,
    retriever: Option<&dyn MemoryRetriever>,
    prune: bool,
) -> Result<Vec<MemoryEntry>, MemoryApiError> {
    let memories = |preference: bool| {
        ranked
            .iter()
            .filter(|(_, e)| (e.metadata["memory_type"] == "PreferenceMemory") == preference)
            .map(|(score, e)| {
                let mut meta = e.metadata.clone();
                if !meta.is_object() {
                    meta = serde_json::json!({});
                }
                meta["score"] = (*score).into();
                meta["relativity"] = (*score).into();
                serde_json::json!({"id":e.id,"memory":e.value,"metadata":meta})
            })
            .collect::<Vec<_>>()
    };
    let mut input = serde_json::json!({
        "text_mem":[{"memories":memories(false)}],
        "pref_mem":[{"memories":memories(true)}]
    });
    if prune {
        poem_api::memos_mmr::prune_candidates(&mut input, limit, pref_top_k);
    }
    let positions = ranked
        .iter()
        .enumerate()
        .map(|(i, (_, e))| (e.id.as_str(), i))
        .collect::<std::collections::HashMap<_, _>>();
    let order = ["text_mem", "pref_mem"]
        .iter()
        .flat_map(|key| input[*key].as_array().into_iter().flatten())
        .flat_map(|bucket| bucket["memories"].as_array().into_iter().flatten())
        .filter_map(|memory| {
            memory["id"]
                .as_str()
                .and_then(|id| positions.get(id).copied())
        })
        .collect::<Vec<_>>();
    if order.is_empty() {
        return Ok(Vec::new());
    }
    let mut vectors = order
        .iter()
        .map(|&i| {
            serde_json::from_value::<Vec<f64>>(ranked[i].1.metadata["embedding"].clone())
                .ok()
                .filter(|v| !v.is_empty())
        })
        .collect::<Vec<_>>();
    let missing = vectors
        .iter()
        .enumerate()
        .filter_map(|(i, v)| v.is_none().then_some(i))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        let documents = missing
            .iter()
            .map(|&i| ranked[order[i]].1.clone())
            .collect::<Vec<_>>();
        let generated = retriever
            .map(|r| r.embeddings(&documents))
            .transpose()
            .map_err(MemoryApiError::ServiceUnavailable)?
            .flatten()
            .ok_or_else(|| {
                MemoryApiError::Unsupported(
                    "MMR deduplication requires stored or configured embeddings".into(),
                )
            })?;
        if generated.len() != missing.len() {
            return Err(MemoryApiError::ServiceUnavailable(
                "MMR missing embedding count mismatch".into(),
            ));
        }
        for (i, vector) in missing.into_iter().zip(generated) {
            vectors[i] = Some(vector);
        }
    }
    let normalized = poem_api::memos_mmr::normalize_embeddings(
        &vectors.into_iter().map(Option::unwrap).collect::<Vec<_>>(),
    )
    .map_err(MemoryApiError::ServiceUnavailable)?;
    let result = poem_api::memos_mmr::deduplicate_with(&input, limit, pref_top_k, |i, j| {
        normalized[i]
            .iter()
            .zip(&normalized[j])
            .map(|(a, b)| a * b)
            .sum()
    })
    .map_err(MemoryApiError::ServiceUnavailable)?;
    let ids = ["text_mem", "pref_mem"]
        .iter()
        .flat_map(|key| result[*key].as_array().into_iter().flatten())
        .flat_map(|bucket| bucket["memories"].as_array().into_iter().flatten())
        .filter_map(|memory| memory["id"].as_str())
        .collect::<HashSet<_>>();
    Ok(ranked
        .into_iter()
        .filter(|(_, e)| ids.contains(e.id.as_str()))
        .take(limit)
        .map(|(_, e)| e)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn advanced_candidates_keep_actual_scores_and_bound_expansion_work() {
        struct Model(std::sync::atomic::AtomicUsize);
        impl MemoryRetriever for Model {
            fn supports_deep_search(&self) -> bool {
                true
            }
            fn scores(
                &self,
                _: &str,
                entries: &[MemoryEntry],
            ) -> Result<Vec<(String, f64)>, String> {
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(entries
                    .iter()
                    .map(|entry| (entry.id.clone(), 0.8123))
                    .collect())
            }
            fn advanced_generate(&self, _: &str) -> Result<String, String> {
                Ok(format!(
                    "<reason>expand</reason><can_answer>false</can_answer><retrieval_phrases>\n{}\n</retrieval_phrases>",
                    (0..100)
                        .map(|i| format!("- phrase {i}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                ))
            }
        }
        let model = Model(Default::default());
        let entry = MemoryEntry::new(
            poem_protocol::SessionId::new("s").unwrap(),
            poem_db::MemoryScope::Project,
            "key".into(),
            "value".into(),
        );
        let (_, scores) = rank_scored_entries(
            "query",
            vec![entry.clone()],
            1,
            &SearchOptions {
                rerank: false,
                ..Default::default()
            },
            &model,
        )
        .unwrap();
        assert_eq!(scores[&entry.id], 0.8123);
        model.0.store(0, std::sync::atomic::Ordering::Relaxed);
        let options = SearchOptions {
            deep: true,
            rerank: false,
            ..Default::default()
        };
        assert!(matches!(
            retrieve_entries("q", vec![entry.clone()], 1001, &options, Some(&model)),
            Err(MemoryApiError::Validation(_))
        ));
        let result = retrieve_entries("q", vec![entry.clone()], 1, &options, Some(&model)).unwrap();
        assert_eq!(model.0.load(std::sync::atomic::Ordering::Relaxed), 64);
        assert_eq!(result.memories, vec![entry]);
    }
    #[test]
    fn generated_results_require_unchanged_runtime_provenance_not_metadata_flags() {
        let mut source = MemoryEntry::new(
            poem_protocol::SessionId::new("s").unwrap(),
            poem_db::MemoryScope::Project,
            "key".into(),
            "source".into(),
        );
        source.metadata["ephemeral"] = Value::Bool(true);
        source.metadata["source_memory_ids"] = serde_json::json!([source.id]);
        let mut generated = source.clone();
        generated.id = uuid::Uuid::new_v4().to_string();
        generated.value = "synthesized".into();
        let outcome = || RetrievedEntries {
            memories: vec![generated.clone()],
            synthesis_sources: std::collections::HashMap::from([(
                generated.id.clone(),
                std::sync::Arc::new(vec![source.clone()]),
            )]),
        };
        assert_eq!(
            outcome().revalidate(&[source.clone()]),
            vec![generated.clone()]
        );
        assert!(outcome().revalidate(&[]).is_empty());
        let mut changed = source.clone();
        changed.value = "updated source".into();
        assert!(outcome().revalidate(&[changed]).is_empty());
        assert!(
            RetrievedEntries {
                memories: vec![generated.clone()],
                synthesis_sources: Default::default()
            }
            .revalidate(&[source.clone()])
            .is_empty()
        );
        assert!(matches!(
            retrieve_entries(
                "q",
                vec![source],
                1,
                &SearchOptions {
                    deep: true,
                    ..Default::default()
                },
                None
            ),
            Err(MemoryApiError::Unsupported(_))
        ));
    }

    #[test]
    fn mmr_prunes_before_embedding_and_never_substitutes_lexical_similarity() {
        struct Embed;
        impl MemoryRetriever for Embed {
            fn scores(&self, _: &str, _: &[MemoryEntry]) -> Result<Vec<(String, f64)>, String> {
                unreachable!()
            }
            fn embeddings(&self, entries: &[MemoryEntry]) -> Result<Option<Vec<Vec<f64>>>, String> {
                // Quota 1 keeps two candidates. The best already has a vector;
                // discarded candidates must never incur embedding calls.
                assert_eq!(
                    entries.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(),
                    vec!["1"]
                );
                Ok(Some(vec![vec![0.0, 1.0]]))
            }
        }
        let ranked = (0..20)
            .map(|i| {
                let mut entry = MemoryEntry::new(
                    poem_protocol::SessionId::new("s").unwrap(),
                    poem_db::MemoryScope::Project,
                    i.to_string(),
                    format!("orchid {i}"),
                );
                if i == 0 {
                    entry.metadata["embedding"] = serde_json::json!([1.0, 0.0]);
                }
                (1.0 - i as f64 / 100.0, entry)
            })
            .collect::<Vec<_>>();
        let result = rank_mmr(ranked.clone(), 1, 0, Some(&Embed), true).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].key, "0");
        assert!(matches!(
            rank_mmr(ranked, 1, 0, None, true),
            Err(MemoryApiError::Unsupported(_))
        ));
    }

    #[test]
    fn fine_and_mixture_modes_use_native_pipeline() {
        for mode in ["fast", "fine", "mixture"] {
            let options = SearchOptions {
                mode: mode.into(),
                ..SearchOptions::default()
            };
            assert!(options.validate().is_ok(), "mode {mode} should validate");
        }
        let invalid = SearchOptions {
            mode: "tree_reasoner".into(),
            ..SearchOptions::default()
        };
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn fine_queries_score_only_filtered_records_and_mixture_includes_original() {
        struct Retriever(std::sync::Mutex<Vec<String>>);
        impl MemoryRetriever for Retriever {
            fn task_queries(&self, _: &str) -> Result<Option<Vec<String>>, String> {
                Ok(Some(vec!["rewritten".into(), "rewritten".into()]))
            }
            fn scores(
                &self,
                query: &str,
                entries: &[MemoryEntry],
            ) -> Result<Vec<(String, f64)>, String> {
                assert!(
                    entries
                        .iter()
                        .all(|entry| entry.metadata["allowed"] == true)
                );
                self.0.lock().unwrap().push(query.into());
                Ok(entries.iter().map(|e| (e.id.clone(), 1.0)).collect())
            }
        }
        let make = |allowed| {
            let mut e = MemoryEntry::new(
                poem_protocol::SessionId::new("s").unwrap(),
                poem_db::MemoryScope::Project,
                "key".into(),
                "value".into(),
            );
            e.metadata["allowed"] = Value::Bool(allowed);
            e
        };
        let entries = vec![make(true), make(false)];
        let options = SearchOptions {
            mode: "fine".into(),
            filter: Some(serde_json::json!({"allowed":true})),
            ..Default::default()
        };
        assert!(matches!(
            rank_entries("original", entries.clone(), 5, &options, None),
            Err(MemoryApiError::Unsupported(_))
        ));
        let retriever = Retriever(Default::default());
        assert_eq!(
            rank_entries("original", entries.clone(), 5, &options, Some(&retriever))
                .unwrap()
                .len(),
            1
        );
        assert_eq!(*retriever.0.lock().unwrap(), vec!["rewritten"]);
        retriever.0.lock().unwrap().clear();
        let options = SearchOptions {
            mode: "mixture".into(),
            ..options
        };
        assert_eq!(
            rank_entries("original", entries, 5, &options, Some(&retriever))
                .unwrap()
                .len(),
            1
        );
        assert_eq!(*retriever.0.lock().unwrap(), vec!["original", "rewritten"]);
    }

    #[test]
    fn mmr_embeds_only_missing_vectors_and_rejects_incomplete_batch() {
        struct Embeddings(bool);
        impl MemoryRetriever for Embeddings {
            fn scores(
                &self,
                _: &str,
                entries: &[MemoryEntry],
            ) -> Result<Vec<(String, f64)>, String> {
                Ok(entries.iter().map(|e| (e.id.clone(), 1.0)).collect())
            }
            fn embeddings(&self, entries: &[MemoryEntry]) -> Result<Option<Vec<Vec<f64>>>, String> {
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].key, "missing");
                Ok(Some(if self.0 { vec![vec![0.0, 1.0]] } else { vec![] }))
            }
        }
        let make = |key: &str| {
            MemoryEntry::new(
                poem_protocol::SessionId::new("s").unwrap(),
                poem_db::MemoryScope::Project,
                key.into(),
                format!("orchid {key}"),
            )
        };
        let mut cached = make("cached");
        cached.metadata["embedding"] = serde_json::json!([1.0, 0.0]);
        let entries = vec![cached, make("missing")];
        let options = SearchOptions {
            dedup: "mmr".into(),
            ..Default::default()
        };
        assert!(
            rank_entries(
                "orchid",
                entries.clone(),
                2,
                &options,
                Some(&Embeddings(true))
            )
            .is_ok()
        );
        assert!(matches!(
            rank_entries("orchid", entries, 2, &options, Some(&Embeddings(false))),
            Err(MemoryApiError::ServiceUnavailable(_))
        ));
    }

    #[test]
    fn sim_uses_embedding_cosine_and_keeps_preferences() {
        let make = |key: &str, text: &str, vector: Vec<f64>, pref: bool| {
            let mut e = MemoryEntry::new(
                poem_protocol::SessionId::new("s").unwrap(),
                poem_db::MemoryScope::Project,
                key.into(),
                text.into(),
            );
            e.metadata["embedding"] = serde_json::json!(vector);
            if pref {
                e.metadata["memory_type"] = "PreferenceMemory".into();
            }
            e
        };
        let entries = vec![
            make("a", "orchid flower", vec![1.0, 0.0], false),
            make("b", "orchid unrelated wording", vec![1.0, 0.0], false),
            make("c", "orchid flower", vec![0.0, 1.0], false),
            make("p", "orchid flower", vec![1.0, 0.0], true),
        ];
        let options = SearchOptions {
            dedup: "sim".into(),
            ..Default::default()
        };
        let result = rank_entries("orchid", entries, 10, &options, None).unwrap();
        assert_eq!(result.len(), 3);
        assert!(result.iter().any(|e| e.key == "c"));
        assert!(result.iter().any(|e| e.key == "p"));
        let mut entries = vec![
            make("a", "orchid", vec![1.0, 0.0], false),
            make("b", "orchid", vec![0.0, 1.0], false),
        ];
        entries[1]
            .metadata
            .as_object_mut()
            .unwrap()
            .remove("embedding");
        assert!(matches!(
            rank_entries("orchid", entries, 10, &options, None),
            Err(MemoryApiError::Unsupported(_))
        ));
    }
}
