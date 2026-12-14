//! Native fast preference insertion/update. Storage implementations enforce ACL and atomic writes.
use crate::{
    SideQueryError, SideQueryProvider, memos::TextualMemoryItem,
    memos_preference_retriever::PreferenceSearch,
};
use serde_json::{Map, Value};
pub struct PreferenceRecord {
    pub id: String,
    pub memory: String,
    pub original_text: Option<String>,
    pub vector: Vec<f64>,
    pub payload: Map<String, Value>,
}
pub trait PreferenceWrite: PreferenceSearch {
    fn add(&self, collection: &str, record: &PreferenceRecord) -> Result<(), SideQueryError>;
    fn update(
        &self,
        collection: &str,
        id: &str,
        record: &PreferenceRecord,
    ) -> Result<(), SideQueryError>;
}
fn invalid(reason: &str) -> SideQueryError {
    SideQueryError::ParseFailed {
        reason: reason.into(),
    }
}
pub trait PreferenceTextRecall: Sync {
    fn search_text(
        &self,
        query: &str,
        limit: usize,
        user: &str,
        session: &str,
        cube: &str,
    ) -> Result<Vec<TextualMemoryItem>, SideQueryError>;
}
pub enum PreferenceAddMode {
    Fast,
    Fine,
}
/// Explicit dedup configuration: None disables textual dedup, Some requires a working recall adapter.
pub fn add_with_text_dedup(
    memory: &TextualMemoryItem,
    mode: PreferenceAddMode,
    store: &dyn PreferenceWrite,
    text: Option<&dyn PreferenceTextRecall>,
    provider: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<Vec<f64>, SideQueryError>,
) -> Result<Option<String>, SideQueryError> {
    if let Some(text) = text {
        if duplicate_in_text(&to_record(memory)?, text, provider)? {
            return Ok(None);
        }
    }
    let id = match mode {
        PreferenceAddMode::Fast => add_fast(memory, store, provider)?,
        PreferenceAddMode::Fine => add_fine(memory, store, provider, embed)?,
    };
    Ok(Some(id))
}
/// Check explicit preferences against authorized textual recall, without mutating either store.
pub fn duplicate_in_text(
    record: &PreferenceRecord,
    text: &dyn PreferenceTextRecall,
    provider: &dyn SideQueryProvider,
) -> Result<bool, SideQueryError> {
    match record
        .payload
        .get("preference_type")
        .and_then(Value::as_str)
    {
        Some("implicit_preference") => return Ok(false),
        Some("explicit_preference") => {}
        _ => return Err(invalid("invalid preference type")),
    }
    let field = |key: &str| {
        record
            .payload
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("missing preference recall scope"))
    };
    let recalls = text.search_text(
        &record.memory,
        5,
        field("user_id")?,
        field("session_id")?,
        field("mem_cube_id")?,
    )?;
    if recalls.is_empty() {
        return Ok(false);
    }
    let preference = record
        .payload
        .get("preference")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("missing preference content"))?;
    let candidates: Vec<Value> = recalls
        .iter()
        .map(|item| serde_json::json!({"id":item.id,"memory":item.memory}))
        .collect();
    let prompts: Value = serde_json::from_str(include_str!(
        "../third_party/memos/preference-adder-prompts.json"
    ))
    .expect("bundled adder prompts");
    let prompt = prompts["NAIVE_JUDGE_DUP_WITH_TEXT_MEM_PROMPT"]
        .as_str()
        .unwrap()
        .replace(
            "{new_preference}",
            &serde_json::json!({"id":record.id,"memory":preference}).to_string(),
        )
        .replace(
            "{retrieved_memories}",
            &serde_json::to_string(&candidates).unwrap(),
        );
    let response = provider.query("", &prompt)?;
    let cleaned = response.trim().replace("```json", "").replace("```", "");
    let decision: Value = serde_json::from_str(cleaned.trim())
        .map_err(|_| invalid("invalid preference duplicate decision"))?;
    if !decision.is_object() {
        return Err(invalid("preference duplicate decision must be an object"));
    }
    match decision.get("exists") {
        None => Ok(false),
        Some(Value::Bool(v)) => Ok(*v),
        _ => Err(invalid("preference duplicate flag must be boolean")),
    }
}
pub fn add_fine(
    memory: &TextualMemoryItem,
    store: &dyn PreferenceWrite,
    provider: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<Vec<f64>, SideQueryError>,
) -> Result<String, SideQueryError> {
    let record = to_record(memory)?;
    let collection = record
        .payload
        .get("preference_type")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("missing preference type"))?;
    if !matches!(collection, "explicit_preference" | "implicit_preference") {
        return Err(invalid("invalid preference type"));
    }
    let user = record
        .payload
        .get("user_id")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| invalid("missing preference user"))?;
    let mut filter = serde_json::json!({"user_id":user});
    for key in ["session_id", "mem_cube_id"] {
        if let Some(value) = record.payload.get(key) {
            filter[key] = value.clone();
        }
    }
    let recalls = store.search(&record.vector, &record.memory, collection, 5, &filter)?;
    let recalled:Vec<Value>=recalls.iter().filter(|hit|hit.payload.get("preference").and_then(Value::as_str).is_some_and(|s|!s.is_empty()))
        .map(|hit|serde_json::json!({"id":hit.id,"memory":hit.memory,"preference":hit.payload["preference"]})).collect();
    if recalled.is_empty() {
        store.add(collection, &record)?;
        return Ok(record.id);
    }
    let prompts: Value = serde_json::from_str(include_str!(
        "../third_party/memos/preference-adder-prompts.json"
    ))
    .expect("bundled adder prompts");
    let input =
        serde_json::json!({"memory":record.memory,"preference":record.payload.get("preference")});
    let prompt = prompts["NAIVE_JUDGE_UPDATE_OR_ADD_PROMPT_FINE"]
        .as_str()
        .unwrap()
        .replace("{new_memory}", &input.to_string())
        .replace(
            "{retrieved_memories}",
            &serde_json::to_string(&recalled).unwrap(),
        );
    let response = provider.query("", &prompt)?;
    let cleaned = response.trim().replace("```json", "").replace("```", "");
    let decision: Value = serde_json::from_str(cleaned.trim())
        .map_err(|_| invalid("invalid preference fine decision"))?;
    if !decision.is_object() {
        return Err(invalid("preference fine decision must be an object"));
    }
    let update = match decision.get("need_update") {
        None => false,
        Some(Value::Bool(v)) => *v,
        Some(Value::String(v)) => v.to_lowercase() == "true",
        _ => return Err(invalid("invalid preference update flag")),
    };
    if !update {
        store.add(collection, &record)?;
        return Ok(record.id);
    }
    let id = decision
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("missing preference update id"))?;
    let old = recalls
        .iter()
        .find(|hit| hit.id == id)
        .ok_or_else(|| invalid("unknown preference update id"))?;
    uuid::Uuid::parse_str(id).map_err(|_| invalid("invalid preference update id"))?;
    let summary = decision
        .get("new_memory")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("missing updated preference summary"))?;
    let preference = decision
        .get("new_preference")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("missing updated preference"))?;
    let vector = embed(summary)?;
    if vector.is_empty() || vector.iter().any(|v| !v.is_finite()) {
        return Err(invalid("invalid updated preference embedding"));
    }
    let mut payload = old.payload.clone();
    payload.insert("preference".into(), preference.into());
    if let Some(time) = record.payload.get("updated_at") {
        payload.insert("updated_at".into(), time.clone());
    }
    let updated = PreferenceRecord {
        id: id.into(),
        memory: summary.into(),
        original_text: record.original_text,
        vector,
        payload,
    };
    store.update(collection, id, &updated)?;
    Ok(id.into())
}
pub fn to_record(memory: &TextualMemoryItem) -> Result<PreferenceRecord, SideQueryError> {
    uuid::Uuid::parse_str(&memory.id).map_err(|_| invalid("invalid preference id"))?;
    let mut payload = memory
        .metadata
        .as_object()
        .cloned()
        .ok_or_else(|| invalid("preference metadata must be an object"))?;
    let vector: Vec<f64> = serde_json::from_value(
        payload
            .remove("embedding")
            .ok_or_else(|| invalid("missing preference embedding"))?,
    )
    .map_err(|_| invalid("invalid preference embedding"))?;
    if vector.is_empty() || vector.iter().any(|v| !v.is_finite()) {
        return Err(invalid("preference embedding must be nonempty and finite"));
    }
    let original_text = match payload.remove("original_text") {
        None | Some(Value::Null) => None,
        Some(Value::String(v)) => Some(v),
        _ => return Err(invalid("invalid preference original text")),
    };
    payload.remove("dialog_id");
    Ok(PreferenceRecord {
        id: memory.id.clone(),
        memory: memory.memory.clone(),
        original_text,
        vector,
        payload,
    })
}
pub fn judge_same(
    old: &str,
    new: &str,
    provider: &dyn SideQueryProvider,
) -> Result<bool, SideQueryError> {
    let prompts: Value = serde_json::from_str(include_str!(
        "../third_party/memos/preference-adder-prompts.json"
    ))
    .expect("bundled adder prompts");
    let prompt = prompts["NAIVE_JUDGE_UPDATE_OR_ADD_PROMPT"]
        .as_str()
        .unwrap()
        .replace("{old_information}", old)
        .replace("{new_information}", new);
    let response = provider.query("", &prompt)?;
    let cleaned = response.trim().replace("```json", "").replace("```", "");
    let result: Value = serde_json::from_str(cleaned.trim())
        .map_err(|_| invalid("invalid preference equivalence response"))?;
    if !result.is_object() {
        return Err(invalid("preference equivalence response must be an object"));
    }
    match result.get("is_same") {
        None => Ok(false),
        Some(Value::Bool(v)) => Ok(*v),
        Some(Value::String(v)) => Ok(v.to_lowercase() == "true"),
        _ => Err(invalid("invalid preference equivalence decision")),
    }
}
pub fn add_fast(
    memory: &TextualMemoryItem,
    store: &dyn PreferenceWrite,
    provider: &dyn SideQueryProvider,
) -> Result<String, SideQueryError> {
    let mut record = to_record(memory)?;
    let collection = record
        .payload
        .get("preference_type")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("missing preference type"))?
        .to_owned();
    if !matches!(
        collection.as_str(),
        "explicit_preference" | "implicit_preference"
    ) {
        return Err(invalid("invalid preference type"));
    }
    let user = record
        .payload
        .get("user_id")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| invalid("missing preference user"))?;
    let mut filter = Map::new();
    filter.insert("user_id".into(), user.into());
    for key in ["session_id", "mem_cube_id"] {
        if let Some(value) = record.payload.get(key) {
            filter.insert(key.into(), value.clone());
        }
    }
    let mut recalls = store.search(
        &record.vector,
        &record.memory,
        &collection,
        5,
        &Value::Object(filter),
    )?;
    if recalls.iter().any(|hit| !hit.score.is_finite()) {
        return Err(invalid("invalid preference recall score"));
    }
    recalls.sort_by(|a, b| b.score.total_cmp(&a.score));
    if let Some(recall) = recalls.first().filter(|hit| hit.score >= 0.5) {
        if judge_same(&recall.memory, &record.memory, provider)? {
            uuid::Uuid::parse_str(&recall.id)
                .map_err(|_| invalid("invalid recalled preference id"))?;
            record.id = recall.id.clone();
            store.update(&collection, &record.id, &record)?;
            return Ok(record.id);
        }
    }
    store.add(&collection, &record)?;
    Ok(record.id)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::memos_preference_retriever::PreferenceHit;
    struct Store {
        old_id: String,
        writes: std::sync::Mutex<Vec<String>>,
    }
    impl PreferenceSearch for Store {
        fn search(
            &self,
            _: &[f64],
            _: &str,
            _: &str,
            _: usize,
            filter: &Value,
        ) -> Result<Vec<PreferenceHit>, SideQueryError> {
            assert_eq!(filter["user_id"], "owner");
            assert_eq!(filter["session_id"], "session");
            Ok(vec![PreferenceHit {
                id: self.old_id.clone(),
                memory: "tea".into(),
                score: 0.9,
                payload: serde_json::json!({"preference":"tea","user_id":"owner"})
                    .as_object()
                    .unwrap()
                    .clone(),
                vector: None,
            }])
        }
    }
    impl PreferenceWrite for Store {
        fn add(&self, _: &str, _: &PreferenceRecord) -> Result<(), SideQueryError> {
            self.writes.lock().unwrap().push("add".into());
            Ok(())
        }
        fn update(
            &self,
            _: &str,
            id: &str,
            record: &PreferenceRecord,
        ) -> Result<(), SideQueryError> {
            assert_eq!(id, record.id);
            assert!(!record.payload.contains_key("embedding"));
            self.writes.lock().unwrap().push("update".into());
            Ok(())
        }
    }
    struct Model(&'static str);
    struct TextRecall;
    impl PreferenceTextRecall for TextRecall {
        fn search_text(
            &self,
            _: &str,
            limit: usize,
            user: &str,
            session: &str,
            cube: &str,
        ) -> Result<Vec<TextualMemoryItem>, SideQueryError> {
            assert_eq!(
                (limit, user, session, cube),
                (5, "owner", "session", "cube")
            );
            Ok(vec![TextualMemoryItem::new("tea")])
        }
    }
    #[test]
    fn memos_preference_text_duplicate_checks_scope_and_rejects_invalid_decision() {
        let mut memory = TextualMemoryItem::new("tea");
        memory.metadata = serde_json::json!({"user_id":"owner","session_id":"session","mem_cube_id":"cube","preference_type":"explicit_preference","preference":"tea","embedding":[1.0]});
        let mut record = to_record(&memory).unwrap();
        assert!(duplicate_in_text(&record, &TextRecall, &Model("{\"exists\":true}")).unwrap());
        assert!(!duplicate_in_text(&record, &TextRecall, &Model("{\"exists\":false}")).unwrap());
        assert!(duplicate_in_text(&record, &TextRecall, &Model("{\"exists\":\"false\"}")).is_err());
        let store = Store {
            old_id: uuid::Uuid::new_v4().to_string(),
            writes: Default::default(),
        };
        assert!(
            add_with_text_dedup(
                &memory,
                PreferenceAddMode::Fast,
                &store,
                Some(&TextRecall),
                &Model("{\"exists\":true}"),
                &|_| Ok(vec![1.0])
            )
            .unwrap()
            .is_none()
        );
        assert!(store.writes.lock().unwrap().is_empty());
        record.payload["preference_type"] = "implicit_preference".into();
        assert!(!duplicate_in_text(&record, &TextRecall, &Model("bad")).unwrap());
        record.payload["preference_type"] = "explicit_preference".into();
        record.payload.remove("user_id");
        assert!(duplicate_in_text(&record, &TextRecall, &Model("{\"exists\":true}")).is_err());
    }
    struct FineModel(String);
    impl SideQueryProvider for FineModel {
        fn query(&self, _: &str, prompt: &str) -> Result<String, SideQueryError> {
            assert!(prompt.contains("tea"));
            Ok(self.0.clone())
        }
    }
    #[test]
    fn memos_preference_fine_update_validates_target_and_embedding_before_write() {
        let store = Store {
            old_id: uuid::Uuid::new_v4().to_string(),
            writes: Default::default(),
        };
        let mut memory = TextualMemoryItem::new("tea");
        memory.metadata = serde_json::json!({"user_id":"owner","session_id":"session","preference_type":"explicit_preference","embedding":[1.0],"original_text":"new source","updated_at":"2026-10-12T12:00:00"});
        let decision = serde_json::json!({"need_update":true,"id":store.old_id,"new_memory":"green tea","new_preference":"green"});
        let model = FineModel(decision.to_string());
        assert_eq!(
            add_fine(&memory, &store, &model, &|text| {
                assert_eq!(text, "green tea");
                Ok(vec![0.5])
            })
            .unwrap(),
            store.old_id
        );
        assert_eq!(*store.writes.lock().unwrap(), vec!["update"]);
        assert!(
            add_fine(&memory, &store, &model, &|_| Err(invalid(
                "embedding unavailable"
            )))
            .is_err()
        );
        let mut unknown = decision;
        unknown["id"] = uuid::Uuid::new_v4().to_string().into();
        assert!(
            add_fine(&memory, &store, &FineModel(unknown.to_string()), &|_| Ok(
                vec![1.0]
            ))
            .is_err()
        );
        assert_eq!(store.writes.lock().unwrap().len(), 1);
    }
    impl SideQueryProvider for Model {
        fn query(&self, _: &str, prompt: &str) -> Result<String, SideQueryError> {
            assert!(prompt.contains("tea"));
            Ok(self.0.into())
        }
    }
    #[test]
    fn memos_preference_fast_adder_updates_once_and_reports_actual_id() {
        let store = Store {
            old_id: uuid::Uuid::new_v4().to_string(),
            writes: Default::default(),
        };
        let mut memory = TextualMemoryItem::new("tea");
        memory.metadata = serde_json::json!({"user_id":"owner","session_id":"session","preference_type":"explicit_preference","embedding":[1.0],"original_text":"source","dialog_id":"dialog"});
        assert_eq!(
            add_fast(&memory, &store, &Model("{\"is_same\":true}")).unwrap(),
            store.old_id
        );
        assert_eq!(*store.writes.lock().unwrap(), vec!["update"]);
        assert!(add_fast(&memory, &store, &Model("bad")).is_err());
        assert_eq!(store.writes.lock().unwrap().len(), 1);
        assert_eq!(
            add_fast(&memory, &store, &Model("{\"is_same\":false}")).unwrap(),
            memory.id
        );
        assert_eq!(*store.writes.lock().unwrap(), vec!["update", "add"]);
    }
}
