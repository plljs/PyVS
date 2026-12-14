//! Validated preference operation traces. Storage commits the complete plan atomically.
use crate::{SideQueryError, SideQueryProvider, memos_preference_adder::PreferenceRecord};
use serde_json::Value;
pub enum PreferenceOperation {
    Add(PreferenceRecord),
    Update(PreferenceRecord),
    Delete(String),
}
pub trait PreferenceTraceStore {
    /// Enforce ownership and revisions for every operation, committing all or none.
    fn commit_trace(
        &self,
        collection: &str,
        operations: &[PreferenceOperation],
    ) -> Result<(), SideQueryError>;
}
fn invalid(reason: &str) -> SideQueryError {
    SideQueryError::ParseFailed {
        reason: reason.into(),
    }
}
pub fn generate_trace(
    new: &[PreferenceRecord],
    old: &[PreferenceRecord],
    updated_at: &str,
    provider: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<Vec<f64>, SideQueryError>,
) -> Result<Vec<PreferenceOperation>, SideQueryError> {
    if new.is_empty() {
        return Ok(Vec::new());
    }
    let inputs = |records: &[PreferenceRecord]| {
        records.iter()
        .filter(|r|r.payload.get("preference").and_then(Value::as_str).is_some_and(|s|!s.is_empty()))
        .map(|r|serde_json::json!({"id":r.id,"context_summary":r.memory,"preference":r.payload["preference"]})).collect::<Vec<Value>>()
    };
    let new_inputs = inputs(new);
    let old_inputs = inputs(old);
    if new_inputs.is_empty() {
        return Ok(Vec::new());
    }
    if old_inputs.is_empty() {
        let trace:Vec<Value>=new_inputs.iter().map(|r|serde_json::json!({"type":"ADD","target_id":r["id"],"new_context_summary":r["context_summary"],"new_preference":r["preference"]})).collect();
        return prepare_trace(
            &serde_json::json!({"trace":trace}).to_string(),
            new,
            old,
            updated_at,
            embed,
        );
    }
    let prompts: Value = serde_json::from_str(include_str!(
        "../third_party/memos/preference-adder-prompts.json"
    ))
    .expect("bundled trace prompt");
    let prompt = prompts["NAIVE_JUDGE_UPDATE_OR_ADD_PROMPT_OP_TRACE"]
        .as_str()
        .unwrap()
        .replace(
            "{new_memories}",
            &serde_json::to_string(&new_inputs).unwrap(),
        )
        .replace(
            "{retrieved_memories}",
            &serde_json::to_string(&old_inputs).unwrap(),
        );
    let response = provider.query("", &prompt)?;
    prepare_trace(&response, new, old, updated_at, embed)
}
pub fn prepare_trace(
    response: &str,
    new: &[PreferenceRecord],
    old: &[PreferenceRecord],
    updated_at: &str,
    embed: &dyn Fn(&str) -> Result<Vec<f64>, SideQueryError>,
) -> Result<Vec<PreferenceOperation>, SideQueryError> {
    let cleaned = response.trim().replace("```json", "").replace("```", "");
    let value: Value = serde_json::from_str(cleaned.trim())
        .map_err(|_| invalid("invalid preference trace JSON"))?;
    let trace = value
        .get("trace")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("missing preference trace list"))?;
    let mut targets = std::collections::HashSet::new();
    let mut operations = Vec::new();
    for op in trace {
        let kind = op
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("missing preference operation type"))?
            .to_lowercase();
        let target = op.get("target_id").and_then(Value::as_str);
        match kind.as_str() {
            "delete" => {
                let id = target.ok_or_else(|| invalid("missing preference delete target"))?;
                if !old.iter().any(|r| r.id == id) {
                    return Err(invalid("unknown preference delete target"));
                }
                if !targets.insert(id.to_owned()) {
                    return Err(invalid("conflicting preference operations"));
                }
                operations.push(PreferenceOperation::Delete(id.into()));
            }
            "add" | "update" => {
                let summary = op
                    .get("new_context_summary")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("missing preference summary"))?;
                let preference = op
                    .get("new_preference")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("missing preference content"))?;
                let source = if kind == "update" {
                    old.iter()
                        .find(|r| Some(r.id.as_str()) == target)
                        .ok_or_else(|| invalid("unknown preference update target"))?
                } else if let Some(id) = target {
                    new.iter()
                        .find(|r| r.id == id)
                        .ok_or_else(|| invalid("unknown preference add target"))?
                } else {
                    // Upstream prompt specifies null ADD IDs but its executor expects IDs.
                    // Resolve only an unambiguous input match; never invent ownership context.
                    let candidates: Vec<_> = new
                        .iter()
                        .filter(|r| {
                            r.memory == summary
                                && r.payload.get("preference").and_then(Value::as_str)
                                    == Some(preference)
                        })
                        .collect();
                    if candidates.len() != 1 {
                        return Err(invalid("ambiguous preference add target"));
                    }
                    candidates[0]
                };
                uuid::Uuid::parse_str(&source.id)
                    .map_err(|_| invalid("invalid preference trace target id"))?;
                if !targets.insert(source.id.clone()) {
                    return Err(invalid("conflicting preference operations"));
                }
                let vector = embed(summary)?;
                if vector.is_empty() || vector.iter().any(|v| !v.is_finite()) {
                    return Err(invalid("invalid preference trace embedding"));
                }
                let mut payload = source.payload.clone();
                payload.insert("preference".into(), preference.into());
                payload.insert("updated_at".into(), updated_at.into());
                let record = PreferenceRecord {
                    id: source.id.clone(),
                    memory: summary.into(),
                    original_text: Some(summary.into()),
                    vector,
                    payload,
                };
                operations.push(if kind == "add" {
                    PreferenceOperation::Add(record)
                } else {
                    PreferenceOperation::Update(record)
                });
            }
            _ => return Err(invalid("unknown preference operation")),
        }
    }
    Ok(operations)
}
pub fn execute_trace(
    store: &dyn PreferenceTraceStore,
    collection: &str,
    operations: &[PreferenceOperation],
) -> Result<Vec<String>, SideQueryError> {
    if !matches!(collection, "explicit_preference" | "implicit_preference") {
        return Err(invalid("invalid preference collection"));
    }
    if operations.is_empty() {
        return Ok(Vec::new());
    }
    store.commit_trace(collection, operations)?;
    Ok(operations
        .iter()
        .filter_map(|op| match op {
            PreferenceOperation::Add(r) | PreferenceOperation::Update(r) => Some(r.id.clone()),
            PreferenceOperation::Delete(_) => None,
        })
        .collect())
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Model(String);
    impl SideQueryProvider for Model {
        fn query(&self, system: &str, prompt: &str) -> Result<String, SideQueryError> {
            assert!(system.is_empty());
            assert!(prompt.contains("tea"));
            assert!(!prompt.contains("{new_memories}"));
            Ok(self.0.clone())
        }
    }
    #[test]
    fn memos_preference_trace_model_generation_validates_before_commit() {
        let record = |summary: &str| PreferenceRecord {
            id: uuid::Uuid::new_v4().to_string(),
            memory: summary.into(),
            original_text: None,
            vector: vec![1.0],
            payload: serde_json::json!({"preference":"tea","user_id":"owner"})
                .as_object()
                .unwrap()
                .clone(),
        };
        let new = vec![record("green tea")];
        let old = vec![record("tea")];
        let response=serde_json::json!({"trace":[{"type":"UPDATE","target_id":old[0].id,"new_context_summary":"green tea","new_preference":"green tea"}]}).to_string();
        let plan = generate_trace(&new, &old, "2026-10-12", &Model(response), &|_| {
            Ok(vec![1.0])
        })
        .unwrap();
        assert!(matches!(&plan[0],PreferenceOperation::Update(r) if r.id==old[0].id));
        assert!(
            generate_trace(&new, &old, "2026-10-12", &Model("bad".into()), &|_| Ok(
                vec![1.0]
            ))
            .is_err()
        );
        let plan = generate_trace(
            &new,
            &[],
            "2026-10-12",
            &Model("never called".into()),
            &|_| Ok(vec![1.0]),
        )
        .unwrap();
        assert!(matches!(&plan[0],PreferenceOperation::Add(r) if r.id==new[0].id));
    }
    #[test]
    fn memos_preference_trace_rejects_unknown_deletes_and_resolves_null_add() {
        let record = PreferenceRecord {
            id: uuid::Uuid::new_v4().to_string(),
            memory: "tea".into(),
            original_text: None,
            vector: vec![1.0],
            payload: serde_json::json!({"preference":"tea","user_id":"owner"})
                .as_object()
                .unwrap()
                .clone(),
        };
        let plan=prepare_trace("{\"trace\":[{\"type\":\"ADD\",\"target_id\":null,\"new_context_summary\":\"tea\",\"new_preference\":\"tea\"}]}",&[record],&[],"2026-10-12",&|_|Ok(vec![1.0])).unwrap();
        assert_eq!(plan.len(), 1);
        assert!(
            prepare_trace(
                "{\"trace\":[{\"type\":\"DELETE\",\"target_id\":\"unknown\"}]}",
                &[],
                &[],
                "2026-10-12",
                &|_| Ok(vec![1.0])
            )
            .is_err()
        );
        struct FailedStore;
        impl PreferenceTraceStore for FailedStore {
            fn commit_trace(
                &self,
                _: &str,
                _: &[PreferenceOperation],
            ) -> Result<(), SideQueryError> {
                Err(invalid("transaction failed"))
            }
        }
        assert!(execute_trace(&FailedStore, "explicit_preference", &plan).is_err());
    }
}
