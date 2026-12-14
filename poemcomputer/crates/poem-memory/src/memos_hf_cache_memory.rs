//! Native KVCacheMemory operations over portable real-tensor cache payloads.
use crate::{memos_hf_cache::Cache, memos_vllm_cache::KVCacheRecords};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub memory: Cache,
    #[serde(default)]
    pub metadata: Map<String, Value>,
    #[serde(default)]
    pub records: KVCacheRecords,
}
#[derive(Clone)]
pub struct CacheMemory {
    model_identity: String,
    items: Vec<Item>,
}
impl CacheMemory {
    pub fn new(model_identity: String) -> Result<Self, String> {
        if model_identity.is_empty() {
            return Err("KV memory needs a model identity".into());
        }
        Ok(Self {
            model_identity,
            items: Vec::new(),
        })
    }
    fn validate_item(&self, item: &Item) -> Result<(), String> {
        item.memory.validate()?;
        if item.id.is_empty() || item.memory.model_identity != self.model_identity {
            return Err("KV item ID or model identity mismatch".into());
        }
        // KVCacheRecords belongs to Python KVCacheItem itself, and is inherited
        // by VLLMKVCacheItem. Scheduler snapshots restore these records for real
        // native tensors as well; they are not a vLLM backend discriminator.
        Ok(())
    }
    pub fn add(&mut self, items: Vec<Item>) -> Result<(), String> {
        for item in &items {
            self.validate_item(item)?;
        }
        // Python KVCacheMemory.add assigns each item by ID in iteration order;
        // duplicate IDs in one batch therefore keep the last value.
        for item in items {
            if let Some(existing) = self
                .items
                .iter_mut()
                .find(|existing| existing.id == item.id)
            {
                *existing = item;
            } else {
                self.items.push(item);
            }
        }
        Ok(())
    }
    pub fn get(&self, id: &str) -> Option<&Item> {
        self.items.iter().find(|item| item.id == id)
    }
    pub fn get_by_ids(&self, ids: &[String]) -> Vec<Option<&Item>> {
        ids.iter().map(|id| self.get(id)).collect()
    }
    pub fn get_all(&self) -> &[Item] {
        &self.items
    }
    pub fn delete(&mut self, ids: &[String]) {
        self.items.retain(|item| !ids.contains(&item.id));
    }
    pub fn delete_all(&mut self) {
        self.items.clear();
    }
    pub fn get_cache(&self, ids: &[String]) -> Result<Option<Cache>, String> {
        let caches = ids
            .iter()
            .filter_map(|id| self.get(id).map(|item| &item.memory))
            .collect::<Vec<_>>();
        if caches.is_empty() {
            return Ok(None);
        }
        Cache::concat(&caches).map(Some)
    }
    pub fn extract<D: crate::memos_hf_generation::Decoder<Cache = Cache>>(
        &self,
        decoder: &mut D,
        text: &str,
    ) -> Result<Item, String> {
        let item = Item {
            id: uuid::Uuid::new_v4().to_string(),
            memory: crate::memos_hf_generation::build_cache(decoder, &json!(text))?,
            metadata: json!({"source_text":text,"extracted_at":chrono::Utc::now().to_rfc3339()})
                .as_object()
                .unwrap()
                .clone(),
            records: KVCacheRecords::default(),
        };
        self.validate_item(&item)?;
        Ok(item)
    }
    pub fn from_textual_memory<D: crate::memos_hf_generation::Decoder<Cache = Cache>>(
        &self,
        decoder: &mut D,
        memory: &crate::memos::TextualMemoryItem,
    ) -> Result<Item, String> {
        let mut item = self.extract(decoder, &memory.memory)?;
        item.metadata = memory
            .metadata
            .as_object()
            .ok_or("textual metadata must be an object")?
            .clone();
        Ok(item)
    }
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        for item in &self.items {
            self.validate_item(item)?;
        }
        let memories: Map<String, Value> = self
            .items
            .iter()
            .map(|item| {
                Ok((
                    item.id.clone(),
                    serde_json::to_value(item).map_err(|error| error.to_string())?,
                ))
            })
            .collect::<Result<_, String>>()?;
        serde_json::to_vec(&json!({"kv_cache_memories":memories}))
            .map_err(|error| error.to_string())
    }
    /// Stage the complete snapshot before replacing the live collection.
    pub fn restore(&mut self, bytes: &[u8]) -> Result<(), String> {
        let value: Value = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        let value = value.get("kv_cache_memories").unwrap_or(&value);
        let items = if let Some(items) = value.as_array() {
            items
                .iter()
                .map(|item| serde_json::from_value(item.clone()).map_err(|error| error.to_string()))
                .collect::<Result<Vec<Item>, String>>()?
        } else if let Some(items) = value.as_object() {
            items
                .iter()
                .map(|(id, value)| {
                    let item: Item =
                        serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
                    if &item.id != id {
                        return Err("KV snapshot key differs from item ID".into());
                    }
                    Ok(item)
                })
                .collect::<Result<Vec<_>, String>>()?
        } else {
            return Err("KV snapshot must contain an item list or map".into());
        };
        let mut restored = Self::new(self.model_identity.clone())?;
        restored.add(items)?;
        *self = restored;
        Ok(())
    }
    /// The application must authorize the snapshot path before invoking I/O.
    pub fn load(&mut self, path: &std::path::Path) -> Result<(), String> {
        match std::fs::read(path) {
            Ok(bytes) => self.restore(&bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
    pub fn dump(&self, path: &std::path::Path) -> Result<(), String> {
        use std::io::Write;
        let bytes = self.to_bytes()?;
        let parent = path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."));
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let mut staged =
            tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
        staged
            .write_all(&bytes)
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memos_hf_cache::{DType, Layer, Tensor};

    fn item(id: &str, marker: u8) -> Item {
        let tensor = Tensor {
            dtype: DType::F16,
            shape: vec![1, 1],
            data: vec![marker, 0],
        };
        Item {
            id: id.into(),
            memory: Cache {
                version: 1,
                model_identity: "model".into(),
                layers: vec![Layer {
                    keys: tensor.clone(),
                    values: tensor,
                }],
            },
            metadata: Map::new(),
            records: KVCacheRecords::default(),
        }
    }

    #[test]
    fn add_matches_python_overwrite_order_and_accepts_non_uuid_ids() {
        let mut memory = CacheMemory::new("model".into()).unwrap();
        memory
            .add(vec![item("caller-id", 1), item("caller-id", 2)])
            .unwrap();
        assert_eq!(memory.get_all().len(), 1);
        assert_eq!(
            memory.get("caller-id").unwrap().memory.layers[0].keys.data,
            [2, 0]
        );
    }

    #[test]
    fn get_cache_concatenates_selected_items_in_request_order() {
        let mut memory = CacheMemory::new("model".into()).unwrap();
        memory
            .add(vec![item("first", 1), item("second", 2)])
            .unwrap();

        let cache = memory
            .get_cache(&["second".into(), "first".into()])
            .unwrap()
            .unwrap();
        let tensor = &cache.layers[0].keys;
        assert_eq!(tensor.shape, [2, 1]);
        assert_eq!(tensor.data, [2, 0, 1, 0]);
        assert!(memory.get_cache(&["missing".into()]).unwrap().is_none());
    }

    #[test]
    fn scheduler_native_records_survive_restore_and_cache_reuse() {
        let mut cached = item("activation-7", 3);
        cached.records = KVCacheRecords {
            text_memories: vec!["tea".into()],
            composed_text_memory: crate::memos_activation_manager::compose(&["tea".into()]),
            timestamp: chrono::DateTime::from_timestamp(123, 0).unwrap(),
        };
        let mut memory = CacheMemory::new("model".into()).unwrap();
        memory.add(vec![cached.clone()]).unwrap();
        let mut restored = CacheMemory::new("model".into()).unwrap();
        restored.restore(&memory.to_bytes().unwrap()).unwrap();
        let recovered = restored.get("activation-7").unwrap();
        assert_eq!(recovered.records, cached.records);
        assert_eq!(
            restored
                .get_cache(&["activation-7".into()])
                .unwrap()
                .unwrap()
                .layers[0]
                .keys
                .data,
            cached.memory.layers[0].keys.data,
        );
    }
}
