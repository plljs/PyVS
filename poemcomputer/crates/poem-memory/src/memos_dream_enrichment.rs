//! Native DreamHeuristicEnricher from MemOS 2.0.33 (Apache-2.0).
use serde_json::{Map, Value, json};
use std::{collections::BTreeSet, sync::OnceLock};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct EnrichmentRecord {
    pub memory: String,
    pub metadata: Value,
}
#[derive(Clone, Copy)]
pub struct EnrichmentOptions {
    pub enabled: bool,
    pub overwrite: bool,
}
impl EnrichmentOptions {
    pub fn from_env() -> Self {
        Self {
            enabled: !matches!(
                std::env::var("MEMOS_DREAM_HEURISTIC_ENRICHER")
                    .unwrap_or_else(|_| "on".into())
                    .trim()
                    .to_lowercase()
                    .as_str(),
                "0" | "false" | "no" | "off"
            ),
            overwrite: matches!(
                std::env::var("MEMOS_DREAM_ENRICH_OVERWRITE")
                    .unwrap_or_else(|_| "off".into())
                    .trim()
                    .to_lowercase()
                    .as_str(),
                "1" | "true" | "yes" | "on"
            ),
        }
    }
}
impl Default for EnrichmentOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            overwrite: false,
        }
    }
}
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::String(v) => !v.is_empty(),
        Value::Array(v) => !v.is_empty(),
        Value::Object(v) => !v.is_empty(),
        Value::Number(v) => v.as_f64() != Some(0.),
    }
}
fn text(value: &Value) -> String {
    crate::memos_text_content::python_text(value, false)
}
fn first(values: impl IntoIterator<Item = Value>) -> Value {
    values
        .into_iter()
        .find(|v| !v.is_null() && v != &json!(""))
        .unwrap_or(Value::Null)
}
fn object(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}
fn set(target: &mut Map<String, Value>, key: &str, value: Value, overwrite: bool) {
    if overwrite || !target.contains_key(key) {
        target.insert(key.into(), value);
    }
}
fn sources(metadata: &Value) -> Vec<Value> {
    let source = &metadata["sources"];
    if !truthy(source) {
        vec![]
    } else if let Some(s) = source.as_array() {
        s.clone()
    } else {
        vec![source.clone()]
    }
}
fn source_value(sources: &[Value], key: &str) -> Value {
    for source in sources {
        if !source[key].is_null() {
            return source[key].clone();
        }
        if !source["file_info"][key].is_null() {
            return source["file_info"][key].clone();
        }
    }
    Value::Null
}
fn joined(sources: &[Value], user_only: bool) -> String {
    sources
        .iter()
        .filter(|s| !user_only || s["role"] == "user")
        .filter(|s| truthy(&s["content"]))
        .map(|s| text(&s["content"]))
        .collect::<Vec<_>>()
        .join("\n")
}
pub fn has_agent_feedback(text: &str) -> bool {
    static PATTERN: OnceLock<regex::Regex> = OnceLock::new();
    PATTERN.get_or_init(||regex::Regex::new(concat!("(?i)",
        r"(?:你|您|助手|助理|agent|Agent|模型|系统).{0,12}(?:说错|弄错|搞错|理解错|误解|答错|回答错)","|",
        r"(?:你|您|助手|助理|agent|Agent|模型|系统).{0,12}(?:回答|回复|理解).{0,8}(?:不对|错误|有误|不准确)","|",
        r"(?:刚才|上面|前面|上一条).{0,12}(?:回答|回复|说法|理解).{0,8}(?:不对|错了|错误|有误|不准确)","|",
        r"(?:这|那).{0,6}(?:不是|并不是).{0,8}(?:我说的意思|我的意思|我要的|我想要的)","|",
        r"(?:你|您).{0,8}(?:没|没有).{0,6}(?:理解|明白|懂).{0,8}(?:我|我的意思)","|",
        r"\bnot quite\b|\bthat(?:'s| is) (?:wrong|incorrect|not right)\b|\byou(?:'re| are)? wrong\b|\byou (?:misunderstood|got it wrong)\b|\byour (?:answer|response|reply|understanding) (?:is|was) (?:wrong|incorrect|not right|inaccurate)\b"
    )).expect("upstream Dream feedback regex")).is_match(text)
}
fn has_question(text: &str) -> bool {
    static PATTERN: OnceLock<regex::Regex> = OnceLock::new();
    PATTERN
        .get_or_init(|| {
            regex::Regex::new(
                r"(?i)[?？]|(?:\b(?:what|why|how|when|where|who|which|can|could|should)\b)",
            )
            .unwrap()
        })
        .is_match(text)
}

pub fn enrich(
    items: &mut [EnrichmentRecord],
    user_context: Option<&Value>,
    extract_mode: &str,
    options: EnrichmentOptions,
) {
    if !options.enabled || extract_mode != "fine" || items.is_empty() {
        return;
    }
    let batch_ids = items
        .iter()
        .filter_map(|item| {
            item.metadata["internal_info"]
                .as_object()
                .and_then(|o| o.get("ingest_batch_id"))
        })
        .filter(|v| truthy(v))
        .map(text)
        .collect::<BTreeSet<_>>();
    let batch_context_id = if batch_ids.len() == 1 {
        Some(format!("batch:{}", batch_ids.first().unwrap()))
    } else {
        None
    };
    let default = Value::Null;
    let context = user_context.unwrap_or(&default);
    for item in items {
        if !item.metadata.is_object() {
            continue;
        }
        let mut internal = object(&item.metadata["internal_info"]);
        let mut dream = object(internal.get("dream").unwrap_or(&Value::Null));
        let sources = sources(&item.metadata);
        let mut roles = Vec::new();
        for source in &sources {
            if truthy(&source["role"]) {
                let role = text(&source["role"]);
                if !roles.contains(&role) {
                    roles.push(role);
                }
            }
        }
        let user_text = joined(&sources, true);
        let mut all_text = joined(&sources, false);
        if all_text.is_empty() {
            all_text = item.memory.clone();
        }
        let chunk_index = first([
            internal.get("chunk_index").cloned().unwrap_or(Value::Null),
            source_value(&sources, "chunk_index"),
        ]);
        let chunk_total = first([
            internal.get("chunk_total").cloned().unwrap_or(Value::Null),
            source_value(&sources, "chunk_total"),
        ]);
        let ingest_batch_id = first([
            internal
                .get("ingest_batch_id")
                .cloned()
                .unwrap_or(Value::Null),
            source_value(&sources, "ingest_batch_id"),
        ]);
        let is_chunk = !chunk_index.is_null() || chunk_total.as_i64().is_some_and(|n| n > 1);
        let mut weak = Value::Null;
        if is_chunk {
            if let Some(batch) = &batch_context_id {
                weak = json!(batch);
            } else if truthy(&ingest_batch_id) {
                weak = json!(format!("batch:{}", text(&ingest_batch_id)));
            }
        }
        if weak.is_null() {
            let project = first([
                item.metadata["project_id"].clone(),
                context["project_id"].clone(),
            ]);
            let session = first([
                item.metadata["session_id"].clone(),
                context["session_id"].clone(),
            ]);
            if truthy(&project) {
                weak = json!(format!("project:{}", text(&project)));
            } else if truthy(&session) && session != "default_session" {
                weak = json!(format!("session:{}", text(&session)));
            }
        }
        let correction = has_agent_feedback(if user_text.is_empty() {
            &all_text
        } else {
            &user_text
        });
        set(&mut dream, "weak_context_id", weak, options.overwrite);
        if let Some(batch) = &batch_context_id {
            set(
                &mut dream,
                "batch_context_id",
                json!(batch),
                options.overwrite,
            );
        }
        let mut signals = object(dream.get("signals").unwrap_or(&Value::Null));
        for (key, value) in [
            ("source_roles", json!(roles)),
            ("is_chunk", json!(is_chunk)),
            ("chunk_index", chunk_index),
            ("chunk_total", chunk_total),
            (
                "has_question",
                json!(has_question(if user_text.is_empty() {
                    &all_text
                } else {
                    &user_text
                })),
            ),
            ("has_correction", json!(correction)),
        ] {
            set(&mut signals, key, value, options.overwrite);
        }
        dream.insert("signals".into(), Value::Object(signals));
        let mut salience = object(dream.get("salience").unwrap_or(&Value::Null));
        set(
            &mut salience,
            "has_feedback",
            json!(correction),
            options.overwrite,
        );
        dream.insert("salience".into(), Value::Object(salience));
        let mut enriched_by = object(dream.get("enriched_by").unwrap_or(&Value::Null));
        set(
            &mut enriched_by,
            "heuristic",
            json!("0.1.0"),
            options.overwrite,
        );
        dream.insert("enriched_by".into(), Value::Object(enriched_by));
        internal.insert("dream".into(), Value::Object(dream));
        item.metadata["internal_info"] = Value::Object(internal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn heuristic_metadata_matches_upstream_direct_execution() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/dream_enrichment_reference.json"
        ))
        .unwrap();
        for case in cases.as_array().unwrap() {
            let mut records: Vec<EnrichmentRecord> =
                serde_json::from_value(case["items"].clone()).unwrap();
            enrich(
                &mut records,
                case.get("context"),
                case["mode"].as_str().unwrap_or("fine"),
                EnrichmentOptions {
                    enabled: case["enabled"].as_bool().unwrap_or(true),
                    overwrite: case["overwrite"].as_bool().unwrap_or(false),
                },
            );
            assert_eq!(
                serde_json::to_value(records).unwrap(),
                case["expected"],
                "{}",
                case["name"]
            );
        }
    }
}
