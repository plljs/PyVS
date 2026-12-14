//! Native vLLM prompt-cache records and store; preload requires a real backend.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct KVCacheRecords {
    #[serde(default)]
    pub text_memories: Vec<String>,
    #[serde(default)]
    pub composed_text_memory: String,
    pub timestamp: DateTime<Utc>,
}
impl Default for KVCacheRecords {
    fn default() -> Self {
        Self {
            text_memories: Vec::new(),
            composed_text_memory: String::new(),
            timestamp: Utc::now(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VllmCacheItem {
    pub id: String,
    pub memory: String,
    #[serde(default)]
    pub metadata: Map<String, Value>,
    #[serde(default)]
    pub records: KVCacheRecords,
}
pub trait VllmPreloader {
    fn build_vllm_kv_cache(&self, text: &str) -> Result<String, String>;
}
#[derive(Default, Clone)]
pub struct VllmCacheMemory {
    items: Vec<VllmCacheItem>,
}
impl VllmCacheMemory {
    /// Native JSON replaces unsafe Python pickle. Caller authorizes the file path.
    pub fn load(&mut self, path: &std::path::Path) -> Result<(), String> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.to_string()),
        };
        let restored = Self::from_json(&text)?;
        *self = restored;
        Ok(())
    }
    /// Stage in the same directory and atomically replace only after a complete write.
    pub fn dump(&self, path: &std::path::Path) -> Result<(), String> {
        use std::io::Write;
        let data = self.to_json()?;
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let mut staged =
            tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
        staged
            .write_all(data.as_bytes())
            .map_err(|error| error.to_string())?;
        staged
            .as_file()
            .sync_all()
            .map_err(|error| error.to_string())?;
        staged
            .persist(path)
            .map_err(|error| error.error.to_string())?;
        Ok(())
    }
    pub fn extract(backend: &dyn VllmPreloader, text: &str) -> Result<VllmCacheItem, String> {
        let prompt = backend.build_vllm_kv_cache(text)?;
        Ok(VllmCacheItem {
            id: uuid::Uuid::new_v4().to_string(),
            memory: prompt,
            metadata:
                serde_json::json!({"source_text":text,"extracted_at":Utc::now().to_rfc3339()})
                    .as_object()
                    .unwrap()
                    .clone(),
            records: KVCacheRecords::default(),
        })
    }
    pub fn from_textual(
        backend: &dyn VllmPreloader,
        item: &crate::memos::TextualMemoryItem,
    ) -> Result<VllmCacheItem, String> {
        let mut cache = Self::extract(backend, &item.memory)?;
        cache.metadata = item
            .metadata
            .as_object()
            .cloned()
            .ok_or("textual metadata must be an object")?;
        Ok(cache)
    }
    pub fn add(&mut self, items: &[VllmCacheItem]) -> Result<(), String> {
        // Python accepts caller-provided string IDs and overwrites duplicate
        // IDs in insertion order; UUID generation is only the default.
        for item in items {
            if let Some(old) = self.items.iter_mut().find(|old| old.id == item.id) {
                *old = item.clone();
            } else {
                self.items.push(item.clone());
            }
        }
        Ok(())
    }
    pub fn get(&self, id: &str) -> Option<&VllmCacheItem> {
        self.items.iter().find(|item| item.id == id)
    }
    pub fn get_by_ids(&self, ids: &[String]) -> Vec<Option<&VllmCacheItem>> {
        ids.iter().map(|id| self.get(id)).collect()
    }
    pub fn get_all(&self) -> &[VllmCacheItem] {
        &self.items
    }
    /// Upstream selects only the last requested ID, not the last available item.
    pub fn get_cache(&self, ids: &[String]) -> Option<&str> {
        ids.last()
            .and_then(|id| self.get(id))
            .map(|item| item.memory.as_str())
            .filter(|prompt| !prompt.is_empty())
    }
    pub fn delete(&mut self, ids: &[String]) {
        self.items.retain(|item| !ids.contains(&item.id));
    }
    pub fn delete_all(&mut self) {
        self.items.clear();
    }
    pub fn preload(&self, backend: &dyn VllmPreloader, ids: &[String]) -> Result<(), String> {
        for id in ids {
            if let Some(item) = self.get(id).filter(|item| !item.memory.is_empty()) {
                backend.build_vllm_kv_cache(&item.memory)?;
            }
        }
        Ok(())
    }
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(
            &serde_json::json!({"format":"memos-vllm-cache-v1","kv_cache_memories":self.items}),
        )
        .map_err(|error| error.to_string())
    }
    pub fn from_json(text: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
        let memories = if value.is_array() {
            // Python VLLMKVCacheMemory.load accepts legacy top-level lists as
            // well as the current kv_cache_memories wrapper.
            &value
        } else if let Some(object) = value.as_object() {
            if let Some(format) = object.get("format").filter(|format| !format.is_null()) {
                if format.as_str() != Some("memos-vllm-cache-v1") {
                    return Err("unsupported cache format".into());
                }
            }
            let Some(memories) = object
                .get("kv_cache_memories")
                .filter(|value| !value.is_null())
            else {
                // Upstream treats an unrecognized dictionary as an empty store.
                return Ok(Self::default());
            };
            memories
        } else {
            return Err("vLLM snapshot must contain an item list or map".into());
        };
        let items = if let Some(items) = memories.as_array() {
            items
                .iter()
                .map(|item| serde_json::from_value(item.clone()).map_err(|error| error.to_string()))
                .collect::<Result<Vec<VllmCacheItem>, String>>()?
        } else if let Some(items) = memories.as_object() {
            items
                .iter()
                .map(|(id, value)| {
                    let item: VllmCacheItem =
                        serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
                    if &item.id != id {
                        return Err("vLLM snapshot key differs from item ID".into());
                    }
                    Ok(item)
                })
                .collect::<Result<Vec<_>, String>>()?
        } else {
            return Err("vLLM memories must be a list or map".into());
        };
        let mut store = Self::default();
        store.add(&items)?;
        Ok(store)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Backend;
    impl VllmPreloader for Backend {
        fn build_vllm_kv_cache(&self, text: &str) -> Result<String, String> {
            if text == "fail" {
                return Err("preload failed".into());
            }
            Ok(format!("prompt:{text}"))
        }
    }
    #[test]
    fn file_store_roundtrip_replaces_existing_and_preserves_state_on_corruption() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested/cache.json");
        let item = VllmCacheMemory::extract(&Backend, "tea").unwrap();
        let mut store = VllmCacheMemory::default();
        store.add(&[item]).unwrap();
        store.dump(&path).unwrap();
        let mut restored = VllmCacheMemory::default();
        restored.load(&path).unwrap();
        assert_eq!(restored.get_all(), store.get_all());
        store.delete_all();
        store.dump(&path).unwrap();
        restored.load(&path).unwrap();
        assert!(restored.get_all().is_empty());
        restored
            .add(&[VllmCacheMemory::extract(&Backend, "coffee").unwrap()])
            .unwrap();
        let before = restored.to_json().unwrap();
        std::fs::write(&path, "corrupt").unwrap();
        assert!(restored.load(&path).is_err());
        assert_eq!(restored.to_json().unwrap(), before);
        restored
            .load(&directory.path().join("missing.json"))
            .unwrap();
        assert_eq!(restored.to_json().unwrap(), before);
    }
    #[test]
    fn prompt_store_preserves_ids_order_and_explicit_backend_failures() {
        let first = VllmCacheMemory::extract(&Backend, "tea").unwrap();
        let second = VllmCacheMemory::extract(&Backend, "coffee").unwrap();
        let mut store = VllmCacheMemory::default();
        store.add(&[first.clone(), second.clone()]).unwrap();
        assert_eq!(
            store.get_cache(&[first.id.clone(), second.id.clone()]),
            Some("prompt:coffee")
        );
        assert!(
            store
                .get_cache(&[first.id.clone(), "missing".into()])
                .is_none()
        );
        let restored = VllmCacheMemory::from_json(&store.to_json().unwrap()).unwrap();
        assert_eq!(restored.get_all(), store.get_all());
        assert!(VllmCacheMemory::extract(&Backend, "fail").is_err());
        store.delete(&[first.id.clone()]);
        assert!(store.get_by_ids(&[first.id])[0].is_none());
        store.delete_all();
        assert!(store.get_all().is_empty());
    }
    #[test]
    fn loader_accepts_upstream_list_and_dictionary_snapshots() {
        let item = VllmCacheMemory::extract(&Backend, "tea").unwrap();
        let list = serde_json::json!({"kv_cache_memories":[item]});
        assert_eq!(
            VllmCacheMemory::from_json(&list.to_string())
                .unwrap()
                .get_all()
                .len(),
            1
        );
        assert_eq!(
            VllmCacheMemory::from_json(&list["kv_cache_memories"].to_string())
                .unwrap()
                .get_all(),
            VllmCacheMemory::from_json(&list.to_string())
                .unwrap()
                .get_all(),
        );
        let item = VllmCacheMemory::extract(&Backend, "coffee").unwrap();
        let map = serde_json::json!({"kv_cache_memories":{item.id.clone():item}});
        assert_eq!(
            VllmCacheMemory::from_json(&map.to_string())
                .unwrap()
                .get_all()
                .len(),
            1
        );
        assert!(
            VllmCacheMemory::from_json("{}")
                .unwrap()
                .get_all()
                .is_empty()
        );
    }
}
