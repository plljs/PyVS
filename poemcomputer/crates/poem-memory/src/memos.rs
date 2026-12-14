//! Rust adaptation of MemOS 2.0.33 naive textual memory (Apache-2.0).
//! This module is the textual backend, not a port of GPU, graph or cloud backends.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashSet;

/// Python model identity is retained in memory but never added to the JSON protocol.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ItemMetadataModel {
    #[default]
    Auto,
    Base,
    Tree,
    Searched,
    Preference,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TextualMemoryItem {
    #[serde(default = "new_id")]
    pub id: String,
    pub memory: String,
    #[serde(default = "default_metadata")]
    pub metadata: Value,
    #[serde(skip)]
    pub metadata_model: ItemMetadataModel,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
impl<'de> Deserialize<'de> for TextualMemoryItem {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let input = Value::deserialize(deserializer)?;
        Self::from_dict_checked(&input).map_err(serde::de::Error::custom)
    }
}
impl std::fmt::Display for TextualMemoryItem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.to_python_string().map_err(|_| std::fmt::Error)?)
    }
}
fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
/// Preserve upstream uuid.UUID(str) lexical acceptance and the caller's original ID.
/// Python removes prefixes/braces/hyphens before parsing a 32-character base-16 integer.
pub fn validate_item_id(id: &str) -> Result<(), String> {
    let normalized = id.replace("urn:", "").replace("uuid:", "");
    let normalized = normalized.trim_matches(['{', '}']).replace('-', "");
    if normalized.chars().count() != 32 {
        return Err("memory item id must be a UUID string".into());
    }
    let normalized = normalized.trim_matches(char::is_whitespace);
    let normalized = normalized.strip_prefix('+').unwrap_or(normalized);
    let mut chars: Vec<char> = normalized.chars().collect();
    if chars.len() >= 2 && python_hex_digit(chars[0]) == Some(0) && matches!(chars[1], 'x' | 'X') {
        chars.drain(..2);
        if chars.first() == Some(&'_') {
            chars.remove(0);
        }
    }
    let mut previous_digit = false;
    let mut value = 0u128;
    for character in chars {
        if character == '_' && previous_digit {
            previous_digit = false;
            continue;
        }
        let digit = python_hex_digit(character).ok_or("memory item id must be a UUID string")?;
        value = value
            .checked_mul(16)
            .and_then(|value| value.checked_add(digit as u128))
            .ok_or("memory item id must be a UUID string")?;
        previous_digit = true;
    }
    if !previous_digit {
        return Err("memory item id must be a UUID string".into());
    }
    Ok(())
}
fn python_hex_digit(character: char) -> Option<u32> {
    if let Some(digit) = character.to_digit(16) {
        return Some(digit);
    }
    // Decimal digit blocks from Python 3.9's Unicode database, used by int(text, 16).
    const DECIMAL_ZEROES: &[u32] = &[
        0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66, 0xde6,
        0xe50, 0xed0, 0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90,
        0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0,
        0xff10, 0x104a0, 0x10d30, 0x11066, 0x110f0, 0x11136, 0x111d0, 0x112f0, 0x11450, 0x114d0,
        0x11650, 0x116c0, 0x11730, 0x118e0, 0x11950, 0x11c50, 0x11d50, 0x11da0, 0x16a60, 0x16b50,
        0x1d7ce, 0x1d7d8, 0x1d7e2, 0x1d7ec, 0x1d7f6, 0x1e140, 0x1e2f0, 0x1e950, 0x1fbf0,
    ];
    let code = character as u32;
    DECIMAL_ZEROES
        .iter()
        .find_map(|zero| (code >= *zero && code < *zero + 10).then_some(code.wrapping_sub(*zero)))
}
fn default_metadata() -> Value {
    let timestamp = chrono::Local::now()
        .naive_local()
        .format("%Y-%m-%dT%H:%M:%S%.6f")
        .to_string();
    crate::memos_item_metadata::base_defaults_at(&timestamp)
}
impl TextualMemoryItem {
    /// Native counterpart of upstream from_dict with explicit structural validation.
    pub fn from_dict_checked(input: &Value) -> Result<Self, String> {
        let fields = input.as_object().ok_or("memory item must be an object")?;
        if fields
            .keys()
            .any(|key| !matches!(key.as_str(), "id" | "memory" | "metadata"))
        {
            return Err("unexpected memory item field".into());
        }
        let memory = fields
            .get("memory")
            .and_then(Value::as_str)
            .ok_or("memory item memory must be a string")?;
        let id = match fields.get("id") {
            None => new_id(),
            Some(value) => {
                let id = value
                    .as_str()
                    .ok_or("memory item id must be a UUID string")?;
                validate_item_id(id)?;
                id.to_owned()
            }
        };
        let metadata = match fields.get("metadata") {
            Some(value) => crate::memos_item_metadata::coerce_item_metadata(value)?,
            None => {
                let timestamp = chrono::Local::now()
                    .naive_local()
                    .format("%Y-%m-%dT%H:%M:%S%.6f")
                    .to_string();
                crate::memos_item_metadata::base_defaults_at(&timestamp)
            }
        };
        Ok(Self {
            id,
            memory: memory.into(),
            metadata,
            metadata_model: ItemMetadataModel::Auto,
            extra: Map::new(),
        })
    }
    pub fn from_preference_model(
        id: &str,
        memory: impl Into<String>,
        metadata: crate::memos_item_metadata::PreferenceTextualMemoryMetadata,
    ) -> Result<Self, String> {
        Self::from_metadata_model(
            id,
            memory,
            ItemMetadataModel::Preference,
            metadata.as_value(),
        )
    }
    /// Construct an explicit metadata model without dictionary-based subclass inference.
    pub fn from_metadata_model(
        id: &str,
        memory: impl Into<String>,
        model: ItemMetadataModel,
        input: &Value,
    ) -> Result<Self, String> {
        validate_item_id(id)?;
        Ok(Self {
            id: id.into(),
            memory: memory.into(),
            metadata: crate::memos_item_metadata::coerce_metadata_model(input, model)?,
            metadata_model: model,
            extra: Map::new(),
        })
    }
    fn checked_model(&self) -> Result<Self, String> {
        if !self.extra.is_empty() {
            return Err("unexpected memory item field".into());
        }
        match self.metadata_model {
            ItemMetadataModel::Auto => Self::from_dict_checked(
                &serde_json::json!({"id":self.id,"memory":self.memory,"metadata":self.metadata}),
            ),
            model => Self::from_metadata_model(&self.id, &self.memory, model, &self.metadata),
        }
    }
    /// Upstream to_dict excludes null model fields without pruning arbitrary dictionaries.
    pub fn to_dict_checked(&self) -> Result<Value, String> {
        if !self.extra.is_empty() {
            return Err("unexpected memory item field".into());
        }
        let mut checked = self.checked_model()?;
        checked.metadata = crate::memos_item_metadata::metadata_to_dict(
            &checked.metadata,
            checked.metadata_model,
        )?;
        Ok(serde_json::json!({"id":checked.id,"memory":checked.memory,"metadata":checked.metadata}))
    }
    /// Native equivalent of upstream TextualMemoryItem.__str__.
    pub fn to_python_string(&self) -> Result<String, String> {
        let checked = self.checked_model()?;
        let metadata = crate::memos_item_metadata::metadata_to_python_string(
            &checked.metadata,
            checked.metadata_model,
        )?;
        Ok(format!(
            "<ID: {} | Memory: {} | Metadata: {}>",
            checked.id, checked.memory, metadata
        ))
    }

    pub fn new(memory: impl Into<String>) -> Self {
        Self {
            id: new_id(),
            memory: memory.into(),
            metadata: default_metadata(),
            metadata_model: ItemMetadataModel::Auto,
            extra: Map::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct NaiveTextMemory {
    memories: Vec<TextualMemoryItem>,
}

#[cfg(test)]
mod preference_identity_tests {
    use super::*;
    #[test]
    fn explicit_preference_identity_survives_store_mutations_and_export_but_not_json_reload() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-preference-model.json"
        ))
        .unwrap();
        let timestamp = fixture["timestamp"].as_str().unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let model = crate::memos_item_metadata::PreferenceTextualMemoryMetadata::from_dict_at(
                &case["input"],
                timestamp,
            )
            .unwrap();
            let item = TextualMemoryItem::from_preference_model(
                case["item"]["id"].as_str().unwrap(),
                "preference",
                model,
            )
            .unwrap();
            assert_eq!(item.to_dict_checked().unwrap(), case["item"]);
            assert!(
                serde_json::to_value(&item)
                    .unwrap()
                    .get("metadata_model")
                    .is_none()
            );
            let mut store = NaiveTextMemory::default();
            store.add([item.clone()]).unwrap();
            assert_eq!(
                store.get(&item.id).unwrap().metadata_model,
                ItemMetadataModel::Preference
            );
            store.update(&item.id, item.clone()).unwrap();
            let dumped: Value = serde_json::from_str(&store.dump_json().unwrap()).unwrap();
            assert_eq!(dumped, serde_json::json!([case["item"]]));
            let mut reloaded = NaiveTextMemory::default();
            if case["reload_reject"] == true {
                assert!(reloaded.load_json(&dumped.to_string()).is_err());
            } else {
                // Tree creation timestamps are generated on dictionary reload in both runtimes.
                let mut serialized = dumped.clone();
                if case["reloaded"]["metadata"].get("memory_type").is_some() {
                    serialized[0]["metadata"]["created_at"] = serde_json::json!(timestamp);
                }
                reloaded.load_json(&serialized.to_string()).unwrap();
                let restored = reloaded.get(&item.id).unwrap();
                assert_eq!(restored.metadata_model, ItemMetadataModel::Auto);
                assert_eq!(restored.to_dict_checked().unwrap(), case["reloaded"]);
            }
            let mut invalid = item.clone();
            invalid.metadata["score"] = serde_json::json!({});
            assert!(store.update(&item.id, invalid.clone()).is_err());
            assert!(store.add([invalid]).is_err());
            assert_eq!(
                store.get(&item.id).unwrap().to_dict_checked().unwrap(),
                case["item"]
            );
        }
    }
}
impl NaiveTextMemory {
    pub fn add(
        &mut self,
        items: impl IntoIterator<Item = TextualMemoryItem>,
    ) -> Result<(), String> {
        let items = items
            .into_iter()
            .map(|item| Self::checked_item(&item))
            .collect::<Result<Vec<_>, _>>()?;
        for item in items {
            if !self.memories.iter().any(|old| old.id == item.id) {
                self.memories.push(item);
            }
        }
        Ok(())
    }
    fn checked_item(item: &TextualMemoryItem) -> Result<TextualMemoryItem, String> {
        item.checked_model()
    }
    pub fn update(&mut self, id: &str, item: TextualMemoryItem) -> Result<(), String> {
        let mut item = Self::checked_item(&item)?;
        if let Some(index) = self.memories.iter().position(|old| old.id == id) {
            item.id = id.into();
            self.memories[index] = item;
        }
        Ok(())
    }
    pub fn get(&self, id: &str) -> Result<TextualMemoryItem, String> {
        if let Some(item) = self.memories.iter().find(|item| item.id == id) {
            return Ok(item.clone());
        }
        TextualMemoryItem::from_dict_checked(
            &serde_json::json!({"id":id,"memory":"","metadata":default_metadata()}),
        )
    }
    pub fn get_all(&self) -> Vec<TextualMemoryItem> {
        self.memories.clone()
    }
    pub fn get_by_ids(&self, ids: &[String]) -> Result<Vec<TextualMemoryItem>, String> {
        ids.iter().map(|id| self.get(id)).collect()
    }
    pub fn delete(&mut self, ids: &[String]) {
        self.memories.retain(|item| !ids.contains(&item.id));
    }
    pub fn delete_all(&mut self) {
        self.memories.clear();
    }
    pub fn search(&self, query: &str, top_k: usize) -> Vec<TextualMemoryItem> {
        let words: HashSet<_> = query.split_whitespace().collect();
        let mut ranked: Vec<_> = self
            .memories
            .iter()
            .map(|item| {
                let tokens: HashSet<_> = item.memory.split_whitespace().collect();
                (item, words.intersection(&tokens).count())
            })
            .collect();
        ranked.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
        ranked
            .into_iter()
            .take(top_k)
            .map(|(item, _)| item.clone())
            .collect()
    }
    pub fn load_json(&mut self, source: &str) -> Result<(), serde_json::Error> {
        let inputs: Vec<Value> = serde_json::from_str(source)?;
        let items = inputs
            .iter()
            .map(|input| {
                TextualMemoryItem::from_dict_checked(input)
                    .map_err(<serde_json::Error as serde::de::Error>::custom)
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.add(items)
            .map_err(<serde_json::Error as serde::de::Error>::custom)?;
        Ok(())
    }
    pub fn dump_json(&self) -> Result<String, serde_json::Error> {
        {
            let items = self
                .memories
                .iter()
                .map(|item| {
                    item.to_dict_checked()
                        .map_err(<serde_json::Error as serde::de::Error>::custom)
                })
                .collect::<Result<Vec<_>, _>>()?;
            serde_json::to_string_pretty(&items)
        }
    }
}

#[cfg(test)]
mod lexical_render_tests {
    use super::*;
    #[test]
    fn uuid_lexical_acceptance_and_retained_identity_match_python_uuid_and_pydantic() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-item-lexical-render.json"
        ))
        .unwrap();
        for case in fixture["uuid_cases"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let input = serde_json::json!({"id":id,"memory":"fact","metadata":{"updated_at":fixture["timestamp"]}});
            if case["reject"] == true {
                assert!(validate_item_id(id).is_err(), "{id:?}");
                assert!(
                    serde_json::from_value::<TextualMemoryItem>(input).is_err(),
                    "{id:?}"
                );
            } else {
                validate_item_id(id).unwrap();
                let item: TextualMemoryItem = serde_json::from_value(input).unwrap();
                assert_eq!(item.to_dict_checked().unwrap(), case["expected"], "{id:?}");
                let mut store = NaiveTextMemory::default();
                store.add([item.clone()]).unwrap();
                assert_eq!(store.get(id).unwrap().id, id);
                let mut restored = NaiveTextMemory::default();
                restored.load_json(&store.dump_json().unwrap()).unwrap();
                assert_eq!(restored.get(id).unwrap().id, id);
                let model =
                    crate::memos_item_metadata::PreferenceTextualMemoryMetadata::from_dict_at(
                        &serde_json::json!({}),
                        fixture["timestamp"].as_str().unwrap(),
                    )
                    .unwrap();
                assert_eq!(
                    TextualMemoryItem::from_preference_model(id, "preference", model)
                        .unwrap()
                        .id,
                    id
                );
            }
        }
    }
    #[test]
    fn explicit_models_render_and_dump_like_all_upstream_model_classes() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-item-lexical-render.json"
        ))
        .unwrap();
        for case in fixture["render_cases"].as_array().unwrap() {
            let model = match case["model"].as_str().unwrap() {
                "TextualMemoryMetadata" => ItemMetadataModel::Base,
                "TreeNodeTextualMemoryMetadata" => ItemMetadataModel::Tree,
                "SearchedTreeNodeTextualMemoryMetadata" => ItemMetadataModel::Searched,
                "PreferenceTextualMemoryMetadata" => ItemMetadataModel::Preference,
                "SourceMessage" => {
                    assert_eq!(
                        crate::memos_item_metadata::source_to_dict(&case["input"]).unwrap(),
                        case["dict"]
                    );
                    assert_eq!(
                        crate::memos_item_metadata::source_to_python_string(&case["input"])
                            .unwrap(),
                        case["str"]
                    );
                    continue;
                }
                "ArchivedTextualMemory" => {
                    assert_eq!(
                        crate::memos_item_metadata::archived_memory_to_dict(&case["input"])
                            .unwrap(),
                        case["dict"]
                    );
                    assert_eq!(
                        crate::memos_item_metadata::archived_memory_to_python_string(
                            &case["input"]
                        )
                        .unwrap(),
                        case["str"]
                    );
                    continue;
                }
                _ => panic!("unknown model"),
            };
            let item = TextualMemoryItem::from_metadata_model(
                case["item_dict"]["id"].as_str().unwrap(),
                "fact",
                model,
                &case["input"],
            )
            .unwrap();
            assert_eq!(item.metadata, case["dump"], "{}", case["model"]);
            assert_eq!(
                crate::memos_item_metadata::metadata_to_python_string(&item.metadata, model)
                    .unwrap(),
                case["str"],
                "{}",
                case["model"]
            );
            assert_eq!(item.to_string(), case["item_str"], "{}", case["model"]);
            assert_eq!(
                item.to_dict_checked().unwrap(),
                case["item_dict"],
                "{}",
                case["model"]
            );
            let mut store = NaiveTextMemory::default();
            store.add([item.clone()]).unwrap();
            assert_eq!(store.get(&item.id).unwrap().metadata_model, model);
            store.update(&item.id, item.clone()).unwrap();
            assert_eq!(store.get(&item.id).unwrap().metadata_model, model);
            assert_eq!(store.get(&item.id).unwrap().to_string(), case["item_str"]);
            assert_eq!(
                serde_json::from_str::<Value>(&store.dump_json().unwrap()).unwrap(),
                serde_json::json!([case["item_dict"]])
            );
            let mut input = case["item_dict"].clone();
            for field in ["updated_at", "created_at"] {
                if input["metadata"].get(field).is_none()
                    && case["reloaded"]["metadata"].get(field).is_some()
                {
                    input["metadata"][field] = case["reloaded"]["metadata"][field].clone();
                }
            }
            if let Some(history) = input["metadata"]
                .get_mut("history")
                .and_then(Value::as_array_mut)
            {
                for (index, archive) in history.iter_mut().enumerate() {
                    if archive.get("created_at").is_none()
                        && case["reloaded"]["metadata"]["history"][index]
                            .get("created_at")
                            .is_some()
                    {
                        archive["created_at"] =
                            case["reloaded"]["metadata"]["history"][index]["created_at"].clone();
                    }
                }
            }
            let restored: TextualMemoryItem = serde_json::from_value(input).unwrap();
            assert_eq!(restored.metadata_model, ItemMetadataModel::Auto);
            assert_eq!(
                restored.to_dict_checked().unwrap(),
                case["reloaded"],
                "{}",
                case["model"]
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn python_search_reference_parity() {
        let golden: Value =
            serde_json::from_str(include_str!("../tests/fixtures/memos-naive-search.json"))
                .unwrap();
        let mut store = NaiveTextMemory::default();
        store.load_json(&golden["memories"].to_string()).unwrap();
        for case in golden["cases"].as_array().unwrap() {
            let result: Vec<_> = store
                .search(
                    case["query"].as_str().unwrap(),
                    case["top_k"].as_u64().unwrap() as usize,
                )
                .into_iter()
                .map(|item| item.id)
                .collect();
            let expected: Vec<String> = serde_json::from_value(case["expected"].clone()).unwrap();
            assert_eq!(result, expected);
        }
    }
    #[test]
    fn crud_roundtrip_preserves_metadata_and_ids() {
        let mut store = NaiveTextMemory::default();
        let mut item = TextualMemoryItem::new("fact");
        item.metadata = serde_json::json!({"sources":[{"url":"https://example.test"}],"history":[],"custom":true});
        item = TextualMemoryItem::from_dict_checked(&serde_json::to_value(&item).unwrap()).unwrap();
        store.add([item.clone(), item.clone()]).unwrap();
        assert_eq!(store.get_all().len(), 1);
        let mut copy = NaiveTextMemory::default();
        copy.load_json(&store.dump_json().unwrap()).unwrap();
        assert_eq!(
            copy.get(&item.id).unwrap().to_dict_checked().unwrap(),
            item.to_dict_checked().unwrap()
        );
        let update = TextualMemoryItem::new("updated");
        store.update(&item.id, update).unwrap();
        assert_eq!(store.get(&item.id).unwrap().memory, "updated");
        store.delete(&[item.id.clone()]);
        assert!(store.get(&item.id).unwrap().memory.is_empty());
        assert!(store.load_json("broken").is_err());
    }
}

#[cfg(test)]
mod checked_item_tests {
    use super::*;
    #[test]
    fn serde_entry_uses_the_same_model_validation_as_from_dict() {
        for value in [
            serde_json::json!({"id":"bad","memory":"fact"}),
            serde_json::json!({"memory":"fact","unexpected":true}),
            serde_json::json!({"memory":"fact","metadata":{"status":"bad"}}),
            serde_json::json!({"memory":"fact","metadata":null}),
        ] {
            assert!(serde_json::from_value::<TextualMemoryItem>(value).is_err());
        }
        let input =
            serde_json::json!({"memory":"fact","metadata":{"version":"2","updated_at":null}});
        let item: TextualMemoryItem = serde_json::from_value(input).unwrap();
        assert_eq!(item.metadata["version"], 2);
        assert!(uuid::Uuid::parse_str(&item.id).is_ok());
    }
    #[test]
    fn checked_item_roundtrip_matches_actual_upstream_models() {
        let fixture: Value =
            serde_json::from_str(include_str!("../tests/fixtures/memos-checked-item.json"))
                .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let item = TextualMemoryItem::from_dict_checked(&case["input"]).unwrap();
            assert_eq!(
                item.to_dict_checked().unwrap(),
                case["expected"],
                "{}",
                case["input"]
            );
        }
    }
    #[test]
    fn invalid_item_identity_structure_and_metadata_are_rejected() {
        for item in [
            serde_json::json!({"id":"bad","memory":"fact"}),
            serde_json::json!({"memory":42}),
            serde_json::json!({"memory":"fact","unexpected":true}),
            serde_json::json!({"memory":"fact","metadata":null}),
            serde_json::json!({"memory":"fact","metadata":{"status":"unknown"}}),
        ] {
            assert!(
                TextualMemoryItem::from_dict_checked(&item).is_err(),
                "{item}"
            );
        }
        let item =
            TextualMemoryItem::from_dict_checked(&serde_json::json!({"memory":"fact"})).unwrap();
        assert!(uuid::Uuid::parse_str(&item.id).is_ok());
        assert!(item.metadata.get("memory_type").is_none());
    }
}

#[cfg(test)]
mod checked_storage_tests {
    use super::*;
    #[test]
    fn batch_load_is_atomic_and_dump_uses_checked_model_serialization() {
        let mut store = NaiveTextMemory::default();
        let original = TextualMemoryItem::new("original");
        store.add([original]).unwrap();
        let valid = serde_json::json!({"id":uuid::Uuid::new_v4().to_string(),"memory":"valid"});
        let bad = serde_json::json!({"id":"invalid","memory":"bad"});
        assert!(
            store
                .load_json(&serde_json::json!([valid.clone(), bad]).to_string())
                .is_err()
        );
        assert_eq!(store.get_all().len(), 1);
        store
            .load_json(&serde_json::json!([valid]).to_string())
            .unwrap();
        let dump = store.dump_json().unwrap();
        let mut restored = NaiveTextMemory::default();
        restored.load_json(&dump).unwrap();
        assert_eq!(restored.dump_json().unwrap(), dump);
    }
}

#[cfg(test)]
mod checked_mutation_tests {
    use super::*;
    #[test]
    fn add_and_update_reject_invalid_items_without_partial_changes() {
        let mut store = NaiveTextMemory::default();
        let existing = TextualMemoryItem::new("existing");
        store.add([existing.clone()]).unwrap();
        let valid = TextualMemoryItem::new("new");
        let mut bad = TextualMemoryItem::new("bad");
        bad.extra.insert("unexpected".into(), Value::Bool(true));
        assert!(store.add([valid, bad.clone()]).is_err());
        assert_eq!(store.get_all().len(), 1);
        assert!(store.update(&existing.id, bad).is_err());
        assert_eq!(store.get(&existing.id).unwrap().memory, "existing");
        let replacement = TextualMemoryItem::new("replacement");
        store.update(&existing.id, replacement).unwrap();
        assert_eq!(store.get(&existing.id).unwrap().id, existing.id);
        assert_eq!(store.get(&existing.id).unwrap().memory, "replacement");
    }
}

#[cfg(test)]
mod missing_record_tests {
    use super::*;
    #[test]
    fn missing_records_validate_identity_and_keep_requested_order() {
        let mut store = NaiveTextMemory::default();
        let item = TextualMemoryItem::new("known");
        store.add([item.clone()]).unwrap();
        let missing = uuid::Uuid::new_v4().to_string();
        let result = store
            .get_by_ids(&[missing.clone(), item.id.clone(), missing.clone()])
            .unwrap();
        assert_eq!(
            result
                .iter()
                .map(|item| item.id.clone())
                .collect::<Vec<_>>(),
            vec![missing.clone(), item.id.clone(), missing]
        );
        assert!(result[0].memory.is_empty());
        assert!(result[0].metadata.get("memory_type").is_none());
        assert_eq!(result[1].memory, "known");
        assert!(store.get("invalid").is_err());
        assert!(
            store
                .get_by_ids(&[item.id.clone(), "invalid".into()])
                .is_err()
        );
        assert_eq!(store.get_all().len(), 1);
    }
    #[test]
    fn missing_update_still_validates_replacement() {
        let mut store = NaiveTextMemory::default();
        let mut bad = TextualMemoryItem::new("bad");
        bad.id = "invalid".into();
        assert!(store.update("missing", bad).is_err());
        store
            .update("missing", TextualMemoryItem::new("valid"))
            .unwrap();
        assert!(store.get_all().is_empty());
    }
}
