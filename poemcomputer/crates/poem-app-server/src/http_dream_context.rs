//! Upstream DreamContextualizer with a canonical SQLite persistence adapter.
use super::{template, timestamp, unique};
use crate::{MemoryApiError, MemoryIdentity, memos_generation::MemoryModel};
use poem_db::MemoryEntry;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

async fn generate(model: &Arc<dyn MemoryModel>, prompt: String) -> Result<Value, String> {
    super::generate_json(model, prompt, true).await
}

#[derive(Clone)]
pub(super) struct Options {
    pub enabled: bool,
    pub summary_llm: bool,
    pub binding_llm: bool,
    pub min_size: i64,
    pub max_size: i64,
    pub threshold: f64,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            enabled: true,
            summary_llm: true,
            binding_llm: true,
            min_size: 2,
            max_size: 30,
            threshold: 0.65,
        }
    }
}
impl Options {
    pub fn from_env() -> Self {
        let enabled = |key| {
            !matches!(
                std::env::var(key)
                    .unwrap_or_else(|_| "on".into())
                    .trim()
                    .to_lowercase()
                    .as_str(),
                "0" | "false" | "no" | "off"
            )
        };
        Self {
            enabled: enabled("MEMOS_DREAM_CONTEXT_ENABLED"),
            summary_llm: enabled("MEMOS_DREAM_CONTEXT_SUMMARY_LLM"),
            binding_llm: enabled("MEMOS_DREAM_CONTEXT_BINDING_LLM"),
            min_size: std::env::var("MEMOS_DREAM_CONTEXT_BINDING_MIN_GROUP_SIZE")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(2),
            max_size: std::env::var("MEMOS_DREAM_CONTEXT_BINDING_MAX_GROUP_SIZE")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(30),
            threshold: std::env::var("MEMOS_DREAM_CONTEXT_BINDING_CONFIDENCE_THRESHOLD")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.65),
        }
    }
}
#[derive(Default)]
pub(super) struct Plan {
    pub writes: Vec<MemoryEntry>,
    pub snapshots: Vec<MemoryEntry>,
    pub report: Report,
}
#[derive(Default, serde::Serialize)]
pub(super) struct Report {
    processed_memory_count: usize,
    created_context_count: usize,
    updated_context_count: usize,
    bound_memory_count: usize,
    skipped_memory_count: usize,
    contexts: Vec<Value>,
}
#[derive(Clone)]
struct Source<'a> {
    entry: &'a MemoryEntry,
    dream: Value,
}
#[derive(Clone)]
struct Group<'a> {
    key: String,
    memories: Vec<Source<'a>>,
    strategy: String,
    confidence: f64,
    proposed_key: String,
    persist: bool,
}
#[derive(Clone)]
struct Unit<'a> {
    id: String,
    memories: Vec<Source<'a>>,
}
fn coerce(value: &Value) -> Value {
    if value.is_object() {
        value.clone()
    } else {
        value
            .as_str()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .filter(Value::is_object)
            .unwrap_or(json!({}))
    }
}
fn dream(entry: &MemoryEntry) -> Value {
    coerce(&entry.metadata["internal_info"])
        .get("dream")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or(json!({}))
}
fn text(value: &Value) -> String {
    value.as_str().map(str::to_owned).unwrap_or_else(|| {
        if value.is_null() {
            String::new()
        } else {
            py(value)
        }
    })
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.),
    }
}
fn optional_text(v: &Value) -> String {
    if truthy(v) { text(v) } else { String::new() }
}
fn py(v: &Value) -> String {
    match v {
        Value::String(s) => {
            let quote = if s.contains('\'') && !s.contains('"') {
                '"'
            } else {
                '\''
            };
            let mut out = quote.to_string();
            for ch in s.chars() {
                match ch {
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if c == quote => {
                        out.push('\\');
                        out.push(c);
                    }
                    c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
                    c => out.push(c),
                }
            }
            out.push(quote);
            out
        }
        Value::Array(a) => format!("[{}]", a.iter().map(py).collect::<Vec<_>>().join(", ")),
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!("{}: {}", py(&json!(k)), py(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => v.to_string(),
    }
}
fn numeric(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.parse().ok()))
        .or_else(|| value.as_bool().map(|v| if v { 1. } else { 0. }))
}
fn confidence(v: &Value) -> f64 {
    numeric(v).unwrap_or(0.).max(0.).min(1.)
}
fn ids(group: &Group<'_>) -> Vec<String> {
    group.memories.iter().map(|s| s.entry.id.clone()).collect()
}
fn weak_ids(group: &Group<'_>) -> BTreeSet<String> {
    group
        .memories
        .iter()
        .filter(|s| truthy(&s.dream["weak_context_id"]))
        .map(|s| text(&s.dream["weak_context_id"]))
        .collect()
}
fn pools<'a>(sources: &[Source<'a>]) -> Vec<(String, Vec<Source<'a>>)> {
    let mut pools: Vec<(String, Vec<Source<'a>>)> = Vec::new();
    let mut free = Vec::new();
    for source in sources {
        if truthy(&source.dream["weak_context_id"]) {
            let key = text(&source.dream["weak_context_id"]);
            if let Some((_, p)) = pools.iter_mut().find(|(k, _)| k == &key) {
                p.push(source.clone())
            } else {
                pools.push((key, vec![source.clone()]));
            }
        } else {
            free.push(source.clone());
        }
    }
    if !free.is_empty() {
        pools.push(("unbound".into(), free));
    }
    pools
}
fn units<'a>(sources: &[Source<'a>]) -> Vec<Unit<'a>> {
    let mut batches: Vec<(String, Vec<Source<'a>>)> = Vec::new();
    let mut free = Vec::new();
    for source in sources {
        if let Some(key) = source.dream["weak_context_id"]
            .as_str()
            .filter(|s| s.starts_with("batch:"))
        {
            if let Some((_, b)) = batches.iter_mut().find(|(k, _)| k == key) {
                b.push(source.clone())
            } else {
                batches.push((key.into(), vec![source.clone()]));
            }
        } else {
            free.push(vec![source.clone()]);
        }
    }
    batches
        .into_iter()
        .map(|(_, b)| b)
        .chain(free)
        .enumerate()
        .map(|(i, memories)| Unit {
            id: format!("m{}", i + 1),
            memories,
        })
        .collect()
}
fn hint_parts(source: &Source<'_>) -> Vec<String> {
    let mut hints = Vec::new();
    for name in ["context_hint", "goal_hint", "entity_hints"] {
        if truthy(&source.dream[name]) {
            hints.push(format!(
                "{name}={}",
                if name == "entity_hints" {
                    py(&source.dream[name])
                } else {
                    text(&source.dream[name])
                }
            ));
        }
    }
    hints
}
fn binding_block(units: &[Unit<'_>]) -> String {
    let mut lines = Vec::new();
    for unit in units {
        let real_ids = json!(
            unit.memories
                .iter()
                .map(|s| s.entry.id.clone())
                .collect::<Vec<_>>()
        );
        lines.push(format!(
            "ID: {} ({}; real_ids={})",
            unit.id,
            if unit.memories.len() > 1 {
                "batch"
            } else {
                "memory"
            },
            py(&real_ids)
        ));
        for source in &unit.memories {
            let mut details = Vec::new();
            for (name, value) in [
                ("key", &source.entry.metadata["key"]),
                ("created_at", &source.entry.metadata["created_at"]),
                ("weak_context_id", &source.dream["weak_context_id"]),
            ] {
                if truthy(value) {
                    details.push(format!("{name}={}", text(value)));
                }
            }
            details.extend(hint_parts(source));
            lines.push(format!(
                "- real_id={}{}: {}",
                source.entry.id,
                if details.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", details.join("; "))
                },
                source.entry.value.chars().take(1000).collect::<String>()
            ));
        }
        lines.push(String::new());
    }
    lines.join("\n").trim().to_owned()
}
fn memories_block(memories: &[Source<'_>]) -> String {
    memories
        .iter()
        .map(|s| {
            let hints = hint_parts(s);
            let created = timestamp(s.entry);
            format!(
                "- [{}]{}{} {}",
                s.entry.id,
                if created.is_empty() {
                    String::new()
                } else {
                    format!(" created_at={created}")
                },
                if hints.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", hints.join("; "))
                },
                s.entry.value.chars().take(1200).collect::<String>()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}
fn fallback<'a>(key: &str, memories: Vec<Source<'a>>) -> Group<'a> {
    let batch = key.starts_with("batch:") && memories.len() > 1;
    Group {
        key: key.into(),
        memories,
        strategy: if batch { "batch" } else { "weak_skipped" }.into(),
        confidence: if batch { 0.85 } else { 0. },
        proposed_key: String::new(),
        persist: batch,
    }
}
fn parse_groups<'a>(raw: &Value, key: &str, units: &[Unit<'a>], threshold: f64) -> Vec<Group<'a>> {
    let mut assigned = BTreeSet::new();
    let mut groups = Vec::new();
    for (i, context) in raw["contexts"].as_array().into_iter().flatten().enumerate() {
        if !context.is_object() || confidence(&context["confidence"]) < threshold {
            continue;
        }
        let Some(selected) = context["ids"]
            .as_array()
            .or_else(|| context["memory_ids"].as_array())
        else {
            continue;
        };
        let resolved = selected
            .iter()
            .map(|id| {
                let id = text(id);
                if assigned.contains(&id) {
                    None
                } else {
                    units.iter().find(|u| u.id == id)
                }
            })
            .collect::<Option<Vec<_>>>();
        let Some(resolved) = resolved.filter(|v| !v.is_empty()) else {
            continue;
        };
        for unit in &resolved {
            assigned.insert(unit.id.clone());
        }
        let persist = resolved.len() > 1 || resolved.iter().any(|u| u.memories.len() > 1);
        groups.push(Group {
            key: format!("{key}:llm:{}", i + 1),
            memories: resolved
                .into_iter()
                .flat_map(|u| u.memories.clone())
                .collect(),
            strategy: "llm".into(),
            confidence: confidence(&context["confidence"]),
            proposed_key: optional_text(&context["key"]).trim().into(),
            persist,
        });
    }
    for unit in units {
        if !assigned.contains(&unit.id) {
            groups.push(Group {
                key: format!("{key}:unassigned:{}", unit.id),
                memories: unit.memories.clone(),
                strategy: "llm_unassigned".into(),
                confidence: 0.,
                proposed_key: String::new(),
                persist: false,
            });
        }
    }
    groups
}
async fn bind<'a>(
    key: &str,
    sources: Vec<Source<'a>>,
    options: &Options,
    model: Option<&Arc<dyn MemoryModel>>,
) -> Vec<Group<'a>> {
    if sources.len() == 1 {
        return vec![Group {
            key: format!("{key}:singleton"),
            memories: sources,
            strategy: "singleton_skipped".into(),
            confidence: 0.,
            proposed_key: String::new(),
            persist: false,
        }];
    }
    if options.binding_llm
        && sources.len() as i64 >= options.min_size
        && sources.len() as i64 <= options.max_size
    {
        if let Some(model) = model {
            let units = units(&sources);
            let prompt = template(
                include_str!("dream_prompts/context_binding_prompt.txt"),
                &[("memories_block", binding_block(&units))],
            );
            if let Ok(raw) = generate(model, prompt).await {
                if raw.is_object() {
                    let groups = parse_groups(&raw, key, &units, options.threshold);
                    if !groups.is_empty() {
                        return groups;
                    }
                }
            }
        }
    }
    vec![fallback(key, sources)]
}
fn matching<'a>(group: &Group<'_>, existing: &'a [&'a MemoryEntry]) -> Option<&'a MemoryEntry> {
    let group_ids: BTreeSet<_> = ids(group).into_iter().collect();
    let weak = weak_ids(group);
    let mut best = None;
    let mut score = 0;
    for entry in existing {
        let d = dream(entry);
        let field = if group.strategy.starts_with("llm") {
            "memory_ids"
        } else {
            "weak_context_ids"
        };
        let candidates = d[field]
            .as_array()
            .into_iter()
            .flatten()
            .map(text)
            .collect::<BTreeSet<_>>();
        let overlap = if group.strategy.starts_with("llm") {
            group_ids.intersection(&candidates).count()
        } else {
            weak.intersection(&candidates).count()
        };
        if overlap > score {
            score = overlap;
            best = Some(*entry);
        }
    }
    best
}
fn fallback_key(group: &Group<'_>) -> String {
    if let Some(s) = group
        .memories
        .iter()
        .find(|s| truthy(&s.dream["context_hint"]))
    {
        return text(&s.dream["context_hint"]).chars().take(80).collect();
    }
    if ["project:", "session:", "batch:"]
        .iter()
        .any(|p| group.key.starts_with(p))
    {
        return group.key.clone();
    }
    let first = group
        .memories
        .first()
        .map(|s| s.entry.value.trim().replace('\n', " "))
        .unwrap_or_else(|| "Context".into());
    let key = first.chars().take(40).collect::<String>();
    if key.is_empty() {
        "Context".into()
    } else {
        key
    }
}
fn fallback_summary(group: &Group<'_>, existing: &str) -> String {
    let mut parts = Vec::new();
    if !existing.is_empty() {
        parts.push(existing.trim().to_owned());
    }
    for s in group.memories.iter().take(8) {
        let s = s.entry.value.trim();
        if !s.is_empty() && !parts.iter().any(|p| p == s) {
            parts.push(s.to_owned());
        }
    }
    parts.join("\n").chars().take(2000).collect()
}
async fn summary(
    group: &Group<'_>,
    existing: Option<&MemoryEntry>,
    options: &Options,
    model: Option<&Arc<dyn MemoryModel>>,
) -> (String, String, f64, &'static str) {
    let existing_key = existing
        .map(|e| optional_text(&e.metadata["key"]))
        .unwrap_or_else(|| group.proposed_key.clone());
    let existing_memory = existing.map(|e| e.value.as_str()).unwrap_or("");
    if options.summary_llm {
        if let Some(model) = model {
            let prompt = template(
                include_str!("dream_prompts/context_summary_prompt.txt"),
                &[
                    (
                        "existing_key",
                        if existing_key.is_empty() {
                            "(none)".into()
                        } else {
                            existing_key.clone()
                        },
                    ),
                    (
                        "existing_memory",
                        if existing_memory.is_empty() {
                            "(none)".into()
                        } else {
                            existing_memory.into()
                        },
                    ),
                    ("memories_block", memories_block(&group.memories)),
                ],
            );
            if let Ok(raw) = generate(model, prompt).await {
                if raw.is_object() {
                    let key = optional_text(&raw["key"]).trim().to_owned();
                    let memory = optional_text(&raw["memory"]).trim().to_owned();
                    if !key.is_empty() && !memory.is_empty() {
                        if let Some(c) = numeric(&raw["confidence"]).or_else(|| {
                            if truthy(&raw["confidence"]) {
                                None
                            } else {
                                Some(0.)
                            }
                        }) {
                            return (key, memory, c.max(0.).min(1.), "llm");
                        }
                    }
                }
            }
        }
    }
    (
        if existing_key.is_empty() {
            fallback_key(group)
        } else {
            existing_key
        },
        fallback_summary(group, existing_memory),
        0.5,
        "fallback",
    )
}
fn salience(group: &Group<'_>) -> f64 {
    let mut score = group.memories.len() as f64 * 0.2;
    for s in &group.memories {
        let hints = &s.dream["salience"];
        if truthy(&hints["has_feedback"]) {
            score += 2.;
        }
        if truthy(&hints["unresolved"]) {
            score += 1.5;
        }
        score += numeric(&hints["emotional"]).unwrap_or(0.);
    }
    (score.min(10.) * 1000.).round_ties_even() / 1000.
}
pub(super) async fn plan(
    identity: &MemoryIdentity,
    entries: &[MemoryEntry],
    pending: &[String],
    model: Option<&Arc<dyn MemoryModel>>,
    execution_context: Option<&poem_cli::CliContext>,
    options: &Options,
) -> Result<Plan, MemoryApiError> {
    let mut plan = Plan::default();
    if !options.enabled {
        return Ok(plan);
    }
    let session = identity
        .session_id
        .as_deref()
        .map(poem_protocol::SessionId::new)
        .transpose()
        .map_err(|e| MemoryApiError::Validation(e.to_string()))?;
    let mut unique_ids = BTreeSet::new();
    let requested = pending
        .iter()
        .filter(|id| unique_ids.insert(id.as_str()))
        .collect::<Vec<_>>();
    let by_id = entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry))
        .collect::<BTreeMap<_, _>>();
    let sources = requested
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).copied())
        .filter(|e| {
            !e.value.is_empty()
                && !e.id.is_empty()
                && !matches!(
                    e.metadata["memory_type"].as_str(),
                    Some("Context" | "InsightMemory" | "DreamDiary")
                )
                && (e.metadata["status"].is_null() || e.metadata["status"] == "activated")
                && e.metadata["source"] != "dream"
        })
        .map(|entry| Source {
            entry,
            dream: dream(entry),
        })
        .collect::<Vec<_>>();
    plan.report.processed_memory_count = sources.len();
    plan.report.skipped_memory_count = requested.len() - sources.len();
    let existing = entries
        .iter()
        .filter(|e| e.metadata["memory_type"] == "Context" && e.metadata["status"] == "activated")
        .collect::<Vec<_>>();
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
    for (pool_key, sources) in pools(&sources) {
        // Every candidate seen by binding can affect the selected grouping.
        plan.snapshots
            .extend(sources.iter().map(|s| s.entry.clone()));
        for group in bind(&pool_key, sources, options, model).await {
            if !group.persist {
                plan.report.skipped_memory_count += group.memories.len();
                continue;
            }
            let existing = matching(&group, &existing);
            if let Some(existing) = existing {
                plan.snapshots.push(existing.clone());
            }
            let (key, memory, summary_confidence, summary_strategy) =
                summary(&group, existing, options, model).await;
            let embedding = if let Some(context) = execution_context {
                let context = context.clone();
                let key = key.clone();
                tokio::task::spawn_blocking(move || {
                    poem_cli::memos_embedding_runtime::ConfiguredEmbedding::from_context(&context)
                        .and_then(|e| e.embed(&[key]))
                        .ok()
                        .and_then(|mut v| {
                            if v.len() == 1 {
                                Some(v.remove(0))
                            } else {
                                None
                            }
                        })
                })
                .await
                .ok()
                .flatten()
            } else {
                None
            };
            let existing_dream = existing.map(dream).unwrap_or(json!({}));
            let mut memory_ids = Vec::new();
            for id in existing_dream["memory_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .map(text)
                .chain(ids(&group))
            {
                if !memory_ids.contains(&id) {
                    memory_ids.push(id);
                }
            }
            let mut times = group
                .memories
                .iter()
                .map(|s| timestamp(s.entry))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>();
            times.sort();
            let metadata = json!({"memory_type":"Context","status":"activated","key":key,"embedding":embedding,"source":"system","visibility":"private","tags":["dream","context"],"confidence":group.confidence.max(summary_confidence),"created_at":existing.and_then(|e|e.metadata["created_at"].as_str()).unwrap_or(&now),"updated_at":now,
                "sources":group.memories.iter().take(20).map(|s|json!({"type":"memory","message_id":s.entry.id,"content":s.entry.value.chars().take(300).collect::<String>()})).collect::<Vec<_>>(),
                "internal_info":{"dream":{"kind":"context","memory_ids":memory_ids,"weak_context_ids":weak_ids(&group),"salience":salience(&group),"time_range":{"start":times.first(),"end":times.last()},"binding":{"strategy":group.strategy,"confidence":group.confidence},"summary":{"strategy":summary_strategy,"updated_from_memory_ids":ids(&group)}}}});
            let mut entry = existing.cloned().unwrap_or_else(|| {
                let id = unique("ctx_");
                let mut entry = MemoryEntry::new(
                    session
                        .clone()
                        .unwrap_or_else(|| group.memories[0].entry.thread_id.clone()),
                    poem_db::MemoryScope::Project,
                    id.clone(),
                    memory.clone(),
                )
                .with_ownership(
                    identity.workspace_id.clone(),
                    identity.user_id.clone(),
                    identity.agent_id.clone(),
                );
                entry.id = id;
                entry
            });
            entry.value = memory.clone();
            entry.metadata = metadata;
            entry.metadata["mem_cube_id"] = json!(identity.cube_id);
            entry.metadata["memory_mode"] = json!("memos");
            let action = if existing.is_some() {
                plan.report.updated_context_count += 1;
                "updated"
            } else {
                plan.report.created_context_count += 1;
                "created"
            };
            plan.report.bound_memory_count += group.memories.len();
            plan.report.contexts.push(json!({"context_id":entry.id,"action":action,"key":key,"label":key,"summary":memory,"memory_ids":ids(&group),"source_memory_ids":ids(&group),"weak_context_ids":weak_ids(&group),"binding":{"strategy":group.strategy,"confidence":group.confidence},"binding_strategy":group.strategy,"binding_confidence":group.confidence,"summary_strategy":summary_strategy,"confidence":group.confidence.max(summary_confidence)}));
            plan.writes.push(entry);
        }
    }
    if !plan.report.contexts.is_empty() {
        let labels = plan
            .report
            .contexts
            .iter()
            .filter_map(|e| e["label"].as_str())
            .filter(|s| !s.is_empty())
            .take(5)
            .collect::<Vec<_>>();
        let mut summary = format!(
            "Dream processed Context bindings: created {}, updated {}, bound {} source memories, skipped {}.",
            plan.report.created_context_count,
            plan.report.updated_context_count,
            plan.report.bound_memory_count,
            plan.report.skipped_memory_count
        );
        if !labels.is_empty() {
            summary.push_str(&format!(" Labels: {}.", labels.join(", ")));
        }
        let content = plan
            .report
            .contexts
            .iter()
            .map(|e| {
                format!(
                    "- {} Context `{}` from {} memories: {}",
                    text(&e["action"]),
                    text(&e["label"]),
                    e["source_memory_ids"].as_array().map(Vec::len).unwrap_or(0),
                    text(&e["summary"])
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut diary = plan.writes[0].clone();
        if let Some(session) = session {
            diary.thread_id = session;
        }
        let id = unique("dream_diary_");
        diary.id = id.clone();
        diary.key = id;
        diary.value = format!("Dream Context Summary\n\n{summary}\n\n{content}");
        diary.metadata = json!({"type":"dream_diary","memory_type":"DreamDiary","status":"context_only","source":"system","title":"Dream Context Summary","summary":summary,"dream_entry":content,"motive":{"type":"context","why_now":"Context binding and summary were produced during this Dream run.","source_memory_count":plan.report.bound_memory_count,"related_memory_count":plan.report.contexts.len()},"context_events":plan.report.contexts,"themes":["context"],"tags":["dream","diary"],"created_at":now,"updated_at":now,"actions_summary":[],"user_id":identity.user_id,"session_id":identity.session_id.clone().unwrap_or_default(),"info":{"cluster_id":format!("context:{}",identity.cube_id),"mem_cube_id":identity.cube_id,"pending_memory_ids":pending},"mem_cube_id":identity.cube_id,"memory_mode":"memos"});
        plan.writes.push(diary);
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    struct Model {
        responses: std::sync::Mutex<VecDeque<String>>,
        prompts: std::sync::Mutex<Vec<String>>,
    }
    impl MemoryModel for Model {
        fn generate(
            &self,
            messages: &Value,
            _: &poem_memory::memos_openai::Overrides,
        ) -> Result<String, String> {
            self.prompts
                .lock()
                .unwrap()
                .push(messages[0]["content"].as_str().unwrap().into());
            let next = self
                .responses
                .lock()
                .unwrap()
                .pop_front()
                .ok_or("unexpected model call")?;
            if next == "ERROR" {
                Err("fixture failure".into())
            } else {
                Ok(next)
            }
        }
        fn generate_stream(
            &self,
            _: &Value,
            _: &poem_memory::memos_openai::Overrides,
            _: &mut dyn FnMut(&str) -> bool,
        ) -> Result<(), String> {
            unreachable!()
        }
    }
    fn identity() -> MemoryIdentity {
        MemoryIdentity {
            workspace_id: "w".into(),
            cube_id: "cube".into(),
            user_id: Some("u".into()),
            agent_id: None,
            session_id: Some("s".into()),
        }
    }
    fn records(nodes: &Value) -> Vec<MemoryEntry> {
        nodes
            .as_array()
            .unwrap()
            .iter()
            .map(|node| {
                let mut entry = MemoryEntry::new(
                    poem_protocol::SessionId::new("s").unwrap(),
                    poem_db::MemoryScope::Project,
                    node["id"].as_str().unwrap().into(),
                    node["memory"].as_str().unwrap().into(),
                )
                .with_ownership("w", Some("u".into()), None);
                entry.id = node["id"].as_str().unwrap().into();
                entry.metadata = node["metadata"].clone();
                entry.metadata["mem_cube_id"] = json!("cube");
                entry.metadata["memory_mode"] = json!("memos");
                entry
            })
            .collect()
    }
    #[tokio::test]
    async fn context_reports_metadata_and_complete_prompts_match_upstream_ten_scenarios() {
        let fixtures: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/dream_context_reference.json"
        ))
        .unwrap();
        for case in fixtures.as_array().unwrap() {
            let entries = records(&case["nodes"]);
            let pending = case["pending"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().into())
                .collect::<Vec<_>>();
            let model = Arc::new(Model {
                responses: std::sync::Mutex::new(
                    case["responses"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|v| v.as_str().unwrap().into())
                        .collect(),
                ),
                prompts: Default::default(),
            });
            let bound: Arc<dyn MemoryModel> = model.clone();
            let options = Options {
                binding_llm: case["binding_llm_enabled"].as_bool().unwrap_or(true),
                summary_llm: case["summary_llm_enabled"].as_bool().unwrap_or(true),
                ..Default::default()
            };
            let plan = plan(
                &identity(),
                &entries,
                &pending,
                Some(&bound),
                None,
                &options,
            )
            .await
            .unwrap();
            let mut report = serde_json::to_value(plan.report).unwrap();
            for event in report["contexts"].as_array_mut().unwrap() {
                if event["context_id"] != "ctx_existing" {
                    event["context_id"] = json!("<new>");
                }
            }
            assert_eq!(report, case["expected_report"], "{} report", case["name"]);
            assert_eq!(
                json!(*model.prompts.lock().unwrap()),
                case["expected_prompts"],
                "{} prompts",
                case["name"]
            );
            let nodes=plan.writes.iter().filter(|e|e.metadata["memory_type"]=="Context").map(|entry| {
                let mut metadata=entry.metadata.clone();let object=metadata.as_object_mut().unwrap();object.remove("mem_cube_id");object.remove("memory_mode");object.remove("updated_at");if object.get("created_at").unwrap()!="2026-05-17T00:00:00"{object.remove("created_at");}
                json!({"id":if entry.id=="ctx_existing"{"ctx_existing"}else{"<new>"},"memory":entry.value,"metadata":metadata})
            }).collect::<Vec<_>>();
            assert_eq!(
                json!(nodes),
                case["expected_nodes"],
                "{} persisted Context",
                case["name"]
            );
            assert_eq!(
                plan.writes
                    .iter()
                    .filter(|e| e.metadata["status"] == "context_only")
                    .count(),
                usize::from(!nodes.is_empty())
            );
        }
    }
    #[test]
    fn context_prompt_rendering_matches_python_exactly_with_windows_templates() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/dream_prompts_reference.json"
        ))
        .unwrap();
        for (name, source) in [
            (
                "context_binding",
                include_str!("dream_prompts/context_binding_prompt.txt"),
            ),
            (
                "context_summary",
                include_str!("dream_prompts/context_summary_prompt.txt"),
            ),
        ] {
            let case = &fixture[name];
            let values = case["values"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str().unwrap().into()))
                .collect::<Vec<_>>();
            assert_eq!(
                template(&source.replace("\r\n", "\n").replace('\n', "\r\n"), &values),
                case["expected"].as_str().unwrap()
            );
        }
    }
}
