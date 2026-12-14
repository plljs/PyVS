//! MemOS local textual cube lifecycle and multi-cube routing (Apache-2.0 adaptation).
//! GPU and remote database backends are not supplied by this module.
use crate::memos::{NaiveTextMemory, TextualMemoryItem};
use poem_config::memos_cube_config::{GeneralMemCubeConfig, MemoryConfigFactory};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MemoryType {
    Text,
    Activation,
    Parametric,
    Preference,
}
impl MemoryType {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "text_mem" => Ok(Self::Text),
            "act_mem" => Ok(Self::Activation),
            "para_mem" => Ok(Self::Parametric),
            "pref_mem" => Ok(Self::Preference),
            _ => Err("invalid cube memory type".into()),
        }
    }
}
/// Runtime-bound textual backends own their graph/model execution and preserve
/// complete snapshots rather than silently flattening graph state into text.
pub trait TextualMemoryBackend: Send + Sync {
    fn get(&self, _id: &str) -> Result<Option<TextualMemoryItem>, String> {
        Err("memory get is not bound for this backend".into())
    }
    fn delete(&self, _ids: &[String]) -> Result<(), String> {
        Err("memory delete is not bound for this backend".into())
    }
    fn initialize(&self) -> Result<(), String> {
        Err("backend initialization is not bound".into())
    }
    fn add(&self, items: Vec<TextualMemoryItem>) -> Result<(), String>;
    fn add_with_ids(&self, items: Vec<TextualMemoryItem>) -> Result<Vec<String>, String> {
        let ids = items.iter().map(|item| item.id.clone()).collect();
        self.add(items)?;
        Ok(ids)
    }
    fn get_memory(
        &self,
        _conversations: &[Vec<serde_json::Value>],
        _msg_type: &str,
        _info: &serde_json::Map<String, serde_json::Value>,
        _max_workers: usize,
    ) -> Result<CubeExtraction, String> {
        Err("memory extraction is not bound for this backend".into())
    }
    fn update(&self, id: &str, item: TextualMemoryItem) -> Result<(), String>;
    fn get_all(&self) -> Result<Vec<TextualMemoryItem>, String>;
    fn search(&self, query: &str, top_k: usize) -> Result<Vec<TextualMemoryItem>, String>;
    fn search_mode(
        &self,
        query: &str,
        top_k: usize,
        mode: &str,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        if !matches!(mode, "fast" | "fine") {
            return Err("invalid memory search mode".into());
        }
        self.search(query, top_k)
    }
    fn search_context(
        &self,
        query: &str,
        top_k: usize,
        mode: &str,
        context: &SearchContext,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        context.validate()?;
        if context != &SearchContext::default() {
            return Err("search context is not supported by this memory backend".into());
        }
        self.search_mode(query, top_k, mode)
    }
    fn export_snapshot(&self) -> Result<serde_json::Value, String>;
    fn import_snapshot(&self, snapshot: serde_json::Value) -> Result<(), String>;
}
/// Optional upstream Searcher inputs shared by internal Cube calls.
#[derive(Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchContext {
    pub context: String,
    pub conversation: Vec<(String, String)>,
    pub info: serde_json::Map<String, serde_json::Value>,
    pub search_filter: Option<serde_json::Value>,
    pub search_priority: Option<serde_json::Value>,
    pub memory_type: Option<String>,
    pub rerank: Option<bool>,
    pub dedup: Option<bool>,
    /// Whether recall results should retain their embedding vectors.  The
    /// Python Searcher exposes this per-request; keeping it optional preserves
    /// the project-level default when callers omit the flag.
    pub include_embedding: Option<bool>,
    pub search_tool_memory: bool,
    pub tool_mem_top_k: Option<usize>,
    pub include_skill_memory: bool,
    pub skill_mem_top_k: Option<usize>,
    pub include_preference_memory: bool,
    pub pref_mem_top_k: Option<usize>,
    pub manual_close_internet: Option<bool>,
}
impl SearchContext {
    /// Upstream Searcher obtains parser history from info.chat_history.
    /// Explicit conversation remains available for direct internal callers.
    pub fn parser_conversation(&self) -> Result<Vec<(String, String)>, String> {
        if !self.conversation.is_empty() {
            return Ok(self.conversation.clone());
        }
        match self.info.get("chat_history") {
            None | Some(serde_json::Value::Null) => Ok(Vec::new()),
            Some(value) => value
                .as_array()
                .ok_or("search chat_history must be a list")?
                .iter()
                .map(|message| {
                    Ok((
                        message["role"]
                            .as_str()
                            .ok_or("search history role must be text")?
                            .to_owned(),
                        message["content"]
                            .as_str()
                            .ok_or("search history content must be text")?
                            .to_owned(),
                    ))
                })
                .collect(),
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        for value in [&self.search_filter, &self.search_priority]
            .into_iter()
            .flatten()
        {
            if !value.is_object() {
                return Err("search filters must be objects".into());
            }
        }
        if self.memory_type.as_deref().is_some_and(|kind| {
            !matches!(
                kind,
                "All"
                    | "AllSummaryMemory"
                    | "WorkingMemory"
                    | "LongTermMemory"
                    | "UserMemory"
                    | "RawFileMemory"
                    | "ToolSchemaMemory"
                    | "ToolTrajectoryMemory"
                    | "SkillMemory"
                    | "PreferenceMemory"
                    | "OuterMemory"
            )
        }) {
            return Err("invalid search memory_type".into());
        }
        if [
            self.tool_mem_top_k,
            self.skill_mem_top_k,
            self.pref_mem_top_k,
        ]
        .into_iter()
        .flatten()
        .any(|quota| quota > 10000)
        {
            return Err("search path quota exceeds 10000".into());
        }
        Ok(())
    }
    pub fn path_options(
        &self,
        top_k: usize,
        fulltext: bool,
    ) -> crate::memos_search_paths::PathOptions {
        crate::memos_search_paths::PathOptions {
            top_k,
            fulltext,
            tool: self.search_tool_memory,
            tool_top_k: self.tool_mem_top_k.unwrap_or(6),
            skill: self.include_skill_memory,
            skill_top_k: self.skill_mem_top_k.unwrap_or(3),
            preference: self.include_preference_memory,
            preference_top_k: self.pref_mem_top_k.unwrap_or(6),
        }
    }
}
#[derive(Default, serde::Serialize)]
pub struct CubeExtraction {
    pub memories: Vec<TextualMemoryItem>,
    pub failures: Vec<serde_json::Value>,
}
#[derive(Clone)]
pub enum TextualMemory {
    Local(NaiveTextMemory),
    Bound(Arc<dyn TextualMemoryBackend>),
}
impl TextualMemory {
    pub fn add_with_ids(&mut self, items: Vec<TextualMemoryItem>) -> Result<Vec<String>, String> {
        match self {
            Self::Local(store) => {
                let ids = items.iter().map(|item| item.id.clone()).collect();
                store.add(items)?;
                Ok(ids)
            }
            Self::Bound(store) => store.add_with_ids(items),
        }
    }
    pub fn add(&mut self, items: Vec<TextualMemoryItem>) -> Result<(), String> {
        match self {
            Self::Local(store) => store.add(items),
            Self::Bound(store) => store.add(items),
        }
    }
    pub fn update(&mut self, id: &str, item: TextualMemoryItem) -> Result<(), String> {
        match self {
            Self::Local(store) => store.update(id, item),
            Self::Bound(store) => store.update(id, item),
        }
    }
    pub fn get_all(&self) -> Result<Vec<TextualMemoryItem>, String> {
        match self {
            Self::Local(store) => Ok(store.get_all()),
            Self::Bound(store) => store.get_all(),
        }
    }
    pub fn search(&self, query: &str, top_k: usize) -> Result<Vec<TextualMemoryItem>, String> {
        match self {
            Self::Local(store) => Ok(store.search(query, top_k)),
            Self::Bound(store) => store.search(query, top_k),
        }
    }
    pub fn search_mode(
        &self,
        query: &str,
        top_k: usize,
        mode: &str,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        if !matches!(mode, "fast" | "fine") {
            return Err("invalid memory search mode".into());
        }
        match self {
            Self::Local(store) => Ok(store.search(query, top_k)),
            Self::Bound(store) => store.search_mode(query, top_k, mode),
        }
    }
    pub fn search_context(
        &self,
        query: &str,
        top_k: usize,
        mode: &str,
        context: &SearchContext,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        context.validate()?;
        match self {
            Self::Bound(store) => store.search_context(query, top_k, mode, context),
            Self::Local(_) => self.search_mode(query, top_k, mode),
        }
    }
    fn snapshot(&self) -> Result<serde_json::Value, String> {
        match self {
            Self::Local(store) => serde_json::to_value(store.get_all()).map_err(|e| e.to_string()),
            Self::Bound(store) => store.export_snapshot(),
        }
    }
    fn import(&mut self, value: serde_json::Value) -> Result<(), String> {
        match self {
            Self::Local(store) => store.add(
                serde_json::from_value::<Vec<TextualMemoryItem>>(value)
                    .map_err(|e| e.to_string())?,
            ),
            Self::Bound(store) => store.import_snapshot(value),
        }
    }
}
fn snapshot_items(value: &serde_json::Value) -> Result<Vec<TextualMemoryItem>, String> {
    // GeneralTextMemory dumps VecDBItems whose payload is the complete textual
    // model, unlike preference vectors whose payload is flattened metadata.
    if let Some(records) = value
        .as_array()
        .filter(|records| records.iter().any(|record| record.get("payload").is_some()))
    {
        return records
            .iter()
            .map(|record| {
                let item = TextualMemoryItem::from_dict_checked(
                    record
                        .get("payload")
                        .ok_or("snapshot vector payload missing")?,
                )?;
                if record["id"].as_str() != Some(item.id.as_str()) {
                    return Err("snapshot vector/textual ID mismatch".into());
                }
                Ok(item)
            })
            .collect();
    }
    if let Some(collections) = value.as_object().filter(|map| !map.contains_key("nodes")) {
        let mut items = Vec::new();
        for records in collections.values() {
            for record in records
                .as_array()
                .ok_or("snapshot collection must be an array")?
            {
                let mut item = TextualMemoryItem::new(
                    record
                        .get("memory")
                        .or_else(|| {
                            record
                                .get("payload")
                                .and_then(|payload| payload.get("memory"))
                        })
                        .and_then(serde_json::Value::as_str)
                        .ok_or("snapshot vector memory missing")?,
                );
                item.id = record["id"]
                    .as_str()
                    .ok_or("snapshot vector ID missing")?
                    .into();
                item.metadata = record
                    .get("payload")
                    .filter(|v| v.is_object())
                    .cloned()
                    .ok_or("snapshot vector payload missing")?;
                item.metadata.as_object_mut().unwrap().remove("memory");
                if let Some(vector) = record.get("vector").filter(|v| !v.is_null()) {
                    item.metadata["embedding"] = vector.clone();
                }
                items.push(item);
            }
        }
        return Ok(items);
    }
    let items = if value.is_array() {
        value
    } else {
        value.get("nodes").ok_or("snapshot nodes missing")?
    };
    serde_json::from_value(items.clone()).map_err(|e| e.to_string())
}
/// Native backend selection; unsupported providers never become a silently empty store.
pub struct MemoryFactory;
impl MemoryFactory {
    pub fn textual_from_config(
        config: &MemoryConfigFactory,
    ) -> Result<Option<TextualMemory>, String> {
        let config = MemoryConfigFactory::parse(&config.to_value(), &BTreeMap::new())?;
        match config.backend.as_str() {
            "uninitialized" => Ok(None),
            "naive_text" => {
                if config.extractor_llm.is_none() || config.memory_filename.is_none() {
                    return Err("incomplete naive textual configuration".into());
                }
                Ok(Some(TextualMemory::Local(NaiveTextMemory::default())))
            }
            "general_text" | "tree_text" | "simple_tree_text" | "pref_text"
            | "simple_pref_text" => Err(format!(
                "{} requires a bound graph/model runtime; use from_config_with_factory",
                config.backend
            )),
            backend => Err(format!("native cube backend {backend} is not implemented")),
        }
    }
}
/// ID policy for Cube snapshots. Shared graph/vector databases require new IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneMemoryIds {
    /// For isolated snapshots or databases; may overwrite records in shared stores.
    Preserve,
    /// Allocate fresh UUIDs across all slots and rewrite structured references.
    Regenerate,
}
/// Prepare a textual copy without changing source items. Used by explicit
/// legacy migrations; persist the returned plan before any remote writes.
pub fn copy_textual_items_to_cube(
    items: &[TextualMemoryItem],
    cube_id: &str,
) -> Result<Vec<TextualMemoryItem>, String> {
    if cube_id.trim().is_empty() {
        return Err("destination Cube ID required".into());
    }
    let mut snapshot = serde_json::Value::Array(
        items
            .iter()
            .map(TextualMemoryItem::to_dict_checked)
            .collect::<Result<Vec<_>, _>>()?,
    );
    let ids: BTreeMap<_, _> = items
        .iter()
        .map(|item| (item.id.clone(), uuid::Uuid::new_v4().to_string()))
        .collect();
    if ids.len() != items.len() {
        return Err("duplicate source textual ID".into());
    }
    rebind_snapshot_cube(&mut snapshot, cube_id)?;
    remap_snapshot_ids(&mut snapshot, &ids)?;
    snapshot_items(&snapshot)
}
/// Upstream GeneralMemCube configuration and local lifecycle, with checked atomic storage.
/// Naive text uses local persistence; general/tree/preference text require a
/// bound vector or graph runtime.
#[derive(Clone)]
pub struct GeneralMemCube {
    config: GeneralMemCubeConfig,
    text_mem: Option<TextualMemory>,
    pref_mem: Option<TextualMemory>,
    act_mem: Option<ActivationMemory>,
    access_validator: Option<Arc<CubeAccessValidator>>,
    snapshot_read_validator: Option<Arc<CubeSnapshotReadValidator>>,
}
#[derive(Clone)]
pub enum ActivationMemory {
    Native(crate::memos_hf_cache_memory::CacheMemory),
    Vllm(crate::memos_vllm_cache::VllmCacheMemory),
}
/// Upstream LoRAMemory is deliberately a placeholder: loading is a no-op and
/// dumping writes the literal marker. Preserve that lifecycle without claiming
/// that adapters can be trained, loaded, or retrieved.
#[derive(Clone, Copy, Debug, Default)]
pub struct PlaceholderParametricMemory;
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum ActivationItem {
    Native(crate::memos_hf_cache_memory::Item),
    Vllm(crate::memos_vllm_cache::VllmCacheItem),
}
impl ActivationMemory {
    fn snapshot(&self) -> Result<serde_json::Value, String> {
        let bytes = match self {
            Self::Native(memory) => memory.to_bytes()?,
            Self::Vllm(memory) => memory.to_json()?.into_bytes(),
        };
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())
    }
    fn import(&mut self, bytes: &[u8]) -> Result<(), String> {
        match self {
            Self::Native(memory) => memory.restore(bytes),
            Self::Vllm(memory) => {
                let text = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
                *memory = crate::memos_vllm_cache::VllmCacheMemory::from_json(text)?;
                Ok(())
            }
        }
    }
}
/// Runtime policy receives the actual caller and whether an operation needs
/// owner/write access. Implementations must recheck grants on every call.
pub type CubeAccessValidator = dyn Fn(&str, bool) -> Result<(), String> + Send + Sync;
pub type CubeSnapshotReadValidator =
    dyn Fn(&Path) -> Result<std::path::PathBuf, String> + Send + Sync;
/// Shared local data must not escape through text_mem()/pref_mem() as an
/// unguarded NaiveTextMemory clone. Every retained backend rechecks policy.
struct ReadOnlyLocalMemory {
    store: NaiveTextMemory,
    principal: String,
    validate: Arc<CubeAccessValidator>,
}
impl TextualMemoryBackend for ReadOnlyLocalMemory {
    fn get(&self, id: &str) -> Result<Option<TextualMemoryItem>, String> {
        (self.validate)(&self.principal, false)?;
        crate::memos::validate_item_id(id)?;
        Ok(self.store.get_all().into_iter().find(|item| item.id == id))
    }
    fn add(&self, _: Vec<TextualMemoryItem>) -> Result<(), String> {
        Err("shared local snapshot is read-only".into())
    }
    fn update(&self, _: &str, _: TextualMemoryItem) -> Result<(), String> {
        Err("shared local snapshot is read-only".into())
    }
    fn delete(&self, _: &[String]) -> Result<(), String> {
        Err("shared local snapshot is read-only".into())
    }
    fn get_all(&self) -> Result<Vec<TextualMemoryItem>, String> {
        (self.validate)(&self.principal, false)?;
        Ok(self.store.get_all())
    }
    fn search(&self, query: &str, top_k: usize) -> Result<Vec<TextualMemoryItem>, String> {
        (self.validate)(&self.principal, false)?;
        Ok(self.store.search(query, top_k))
    }
    fn search_context(
        &self,
        query: &str,
        top_k: usize,
        mode: &str,
        context: &SearchContext,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        context.validate()?;
        self.search_mode(query, top_k, mode)
    }
    fn export_snapshot(&self) -> Result<serde_json::Value, String> {
        serde_json::to_value(self.get_all()?).map_err(|error| error.to_string())
    }
    fn import_snapshot(&self, _: serde_json::Value) -> Result<(), String> {
        Err("shared local snapshot is read-only".into())
    }
}
impl GeneralMemCube {
    pub fn activation_get(&self, user: &str, id: &str) -> Result<Option<ActivationItem>, String> {
        self.authorize_read(user)?;
        match self
            .act_mem
            .as_ref()
            .ok_or("activation memory is not initialized")?
        {
            ActivationMemory::Native(memory) => {
                Ok(memory.get(id).cloned().map(ActivationItem::Native))
            }
            ActivationMemory::Vllm(memory) => Ok(memory.get(id).cloned().map(ActivationItem::Vllm)),
        }
    }
    pub fn activation_get_by_ids(
        &self,
        user: &str,
        ids: &[String],
    ) -> Result<Vec<Option<ActivationItem>>, String> {
        self.authorize_read(user)?;
        ids.iter().map(|id| self.activation_get(user, id)).collect()
    }
    pub fn activation_get_all(&self, user: &str) -> Result<Vec<ActivationItem>, String> {
        self.authorize_read(user)?;
        match self
            .act_mem
            .as_ref()
            .ok_or("activation memory is not initialized")?
        {
            ActivationMemory::Native(memory) => Ok(memory
                .get_all()
                .iter()
                .cloned()
                .map(ActivationItem::Native)
                .collect()),
            ActivationMemory::Vllm(memory) => Ok(memory
                .get_all()
                .iter()
                .cloned()
                .map(ActivationItem::Vllm)
                .collect()),
        }
    }
    pub fn activation_add(&mut self, user: &str, items: Vec<ActivationItem>) -> Result<(), String> {
        self.authorize(user)?;
        match self
            .act_mem
            .as_mut()
            .ok_or("activation memory is not initialized")?
        {
            ActivationMemory::Native(memory) => {
                let items = items
                    .into_iter()
                    .map(|item| match item {
                        ActivationItem::Native(item) => Ok(item),
                        _ => Err("vLLM item cannot be added to native KV slot"),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                memory.add(items)
            }
            ActivationMemory::Vllm(memory) => {
                let items = items
                    .into_iter()
                    .map(|item| match item {
                        ActivationItem::Vllm(item) => Ok(item),
                        _ => Err("native KV item cannot be added to vLLM slot"),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                memory.add(&items)
            }
        }
    }
    pub fn activation_delete(&mut self, user: &str, ids: &[String]) -> Result<(), String> {
        self.authorize(user)?;
        match self
            .act_mem
            .as_mut()
            .ok_or("activation memory is not initialized")?
        {
            ActivationMemory::Native(memory) => memory.delete(ids),
            ActivationMemory::Vllm(memory) => memory.delete(ids),
        }
        Ok(())
    }
    pub fn activation_delete_all(&mut self, user: &str) -> Result<(), String> {
        self.authorize(user)?;
        match self
            .act_mem
            .as_mut()
            .ok_or("activation memory is not initialized")?
        {
            ActivationMemory::Native(memory) => memory.delete_all(),
            ActivationMemory::Vllm(memory) => memory.delete_all(),
        }
        Ok(())
    }
    /// Returns real KV tensors for native slots, the selected prompt for vLLM.
    pub fn activation_cache(
        &self,
        user: &str,
        ids: &[String],
    ) -> Result<Option<serde_json::Value>, String> {
        self.authorize_read(user)?;
        match self
            .act_mem
            .as_ref()
            .ok_or("activation memory is not initialized")?
        {
            ActivationMemory::Native(memory) => memory
                .get_cache(ids)?
                .map(|cache| serde_json::to_value(cache).map_err(|error| error.to_string()))
                .transpose(),
            ActivationMemory::Vllm(memory) => Ok(memory
                .get_cache(ids)
                .map(|text| serde_json::Value::String(text.into()))),
        }
    }
    pub fn activation_import(
        &mut self,
        user: &str,
        snapshot: &serde_json::Value,
    ) -> Result<(), String> {
        self.authorize(user)?;
        let mut staged = self
            .act_mem
            .as_ref()
            .ok_or("activation memory is not initialized")?
            .clone();
        staged.import(&serde_json::to_vec(snapshot).map_err(|error| error.to_string())?)?;
        self.act_mem = Some(staged);
        Ok(())
    }
    pub fn initialize(&self, user: &str, memory_type: MemoryType) -> Result<(), String> {
        self.authorize(user)?;
        if memory_type == MemoryType::Activation {
            return self
                .act_mem
                .as_ref()
                .map(|_| ())
                .ok_or_else(|| "activation memory is not initialized".into());
        }
        match self
            .memory(memory_type)
            .ok_or("textual memory is not initialized")?
        {
            TextualMemory::Local(_) => Ok(()),
            TextualMemory::Bound(backend) => backend.initialize(),
        }
    }
    pub fn from_config(config: GeneralMemCubeConfig) -> Result<Self, String> {
        Self::from_config_with_factory(config, MemoryFactory::textual_from_config)
    }
    pub fn from_config_with_factory(
        config: GeneralMemCubeConfig,
        factory: impl FnMut(&MemoryConfigFactory) -> Result<Option<TextualMemory>, String>,
    ) -> Result<Self, String> {
        Self::from_config_with_factories(config, factory, |component| {
            if component.backend == "uninitialized" {
                Ok(None)
            } else {
                Err(format!(
                    "activation backend {} is not implemented without a bound factory",
                    component.backend
                ))
            }
        })
    }
    pub fn from_config_with_factories(
        config: GeneralMemCubeConfig,
        mut factory: impl FnMut(&MemoryConfigFactory) -> Result<Option<TextualMemory>, String>,
        mut activation_factory: impl FnMut(
            &MemoryConfigFactory,
        ) -> Result<Option<ActivationMemory>, String>,
    ) -> Result<Self, String> {
        let config = GeneralMemCubeConfig::parse(&config.to_value(), &BTreeMap::new())?;
        validate_owner(&config.settings.user_id, &config.settings.cube_id)?;
        relative_filename(&config.settings.config_filename)?;
        for component in [
            &config.text_mem,
            &config.act_mem,
            &config.para_mem,
            &config.pref_mem,
        ] {
            if component
                .cube_id
                .as_ref()
                .is_some_and(|id| id != &config.settings.cube_id)
            {
                return Err("memory configuration cube ownership mismatch".into());
            }
            if let Some(filename) = &component.memory_filename {
                relative_filename(filename)?;
            }
        }
        for component in [&config.para_mem] {
            if component.backend != "uninitialized" && component.backend != "lora" {
                return Err(format!(
                    "native cube backend {} is not implemented",
                    component.backend
                ));
            }
        }
        let text_mem = factory(&config.text_mem)?;
        let pref_mem = factory(&config.pref_mem)?;
        let act_mem = activation_factory(&config.act_mem)?;
        if (config.act_mem.backend == "uninitialized") != act_mem.is_none() {
            return Err("activation factory returned an inconsistent slot".into());
        }
        if matches!((&act_mem, config.act_mem.backend.as_str()),
            (Some(ActivationMemory::Native(_)), backend) if backend != "kv_cache")
            || matches!((&act_mem, config.act_mem.backend.as_str()),
            (Some(ActivationMemory::Vllm(_)), backend) if backend != "vllm_kv_cache")
        {
            return Err("activation factory backend differs from Cube configuration".into());
        }
        let mut filenames = std::collections::HashSet::new();
        filenames.insert(config.settings.config_filename.clone());
        for component in [&config.text_mem, &config.pref_mem, &config.act_mem] {
            if component.backend != "uninitialized" {
                if let Some(filename) = &component.memory_filename {
                    if !filenames.insert(filename.clone()) {
                        return Err("cube memory filenames collide".into());
                    }
                }
            }
        }
        if config.text_mem.memory_filename.as_ref() == Some(&config.settings.config_filename)
            || config.pref_mem.memory_filename.as_ref() == Some(&config.settings.config_filename)
        {
            return Err("cube configuration and memory filenames collide".into());
        }
        if config.text_mem.memory_filename.is_some()
            && config.pref_mem.memory_filename.is_some()
            && config.text_mem.memory_filename == config.pref_mem.memory_filename
        {
            return Err("cube memory filenames collide".into());
        }
        Ok(Self {
            config,
            text_mem,
            pref_mem,
            act_mem,
            access_validator: None,
            snapshot_read_validator: None,
        })
    }
    pub fn from_value(
        value: &serde_json::Value,
        environment: &BTreeMap<String, String>,
        directory: &Path,
    ) -> Result<Self, String> {
        Self::from_config(GeneralMemCubeConfig::parse_with_directory(
            value,
            environment,
            directory,
        )?)
    }
    pub fn config(&self) -> &GeneralMemCubeConfig {
        &self.config
    }
    pub fn text_mem(&self) -> Option<&TextualMemory> {
        self.text_mem.as_ref()
    }
    pub fn pref_mem(&self) -> Option<&TextualMemory> {
        self.pref_mem.as_ref()
    }
    fn authorize(&self, user: &str) -> Result<(), String> {
        if let Some(validate) = &self.access_validator {
            return validate(user, true);
        }
        if user == self.config.settings.user_id {
            Ok(())
        } else {
            Err("cube unavailable to user".into())
        }
    }
    pub fn with_access_validator(mut self, validate: Arc<CubeAccessValidator>) -> Self {
        self.access_validator = Some(validate);
        self
    }
    pub fn with_snapshot_read_validator(
        mut self,
        validate: Arc<CubeSnapshotReadValidator>,
    ) -> Self {
        self.snapshot_read_validator = Some(validate);
        self
    }
    /// Seal local slots before handing a shared runtime to its caller.
    pub fn protect_local_reads(&mut self, user: &str) -> Result<(), String> {
        self.authorize_read(user)?;
        let validate = self
            .access_validator
            .clone()
            .ok_or("shared local snapshots require a runtime access policy")?;
        for slot in [&mut self.text_mem, &mut self.pref_mem] {
            if let Some(TextualMemory::Local(store)) = slot {
                *slot = Some(TextualMemory::Bound(Arc::new(ReadOnlyLocalMemory {
                    store: store.clone(),
                    principal: user.into(),
                    validate: validate.clone(),
                })));
            }
        }
        Ok(())
    }
    fn authorize_read(&self, user: &str) -> Result<(), String> {
        match &self.access_validator {
            Some(validate) => validate(user, false),
            None => self.authorize(user),
        }
    }
    fn validate_item_scope(&self, item: &TextualMemoryItem) -> Result<(), String> {
        item.to_dict_checked()?;
        for (key, expected) in [
            ("user_id", self.config.settings.user_id.as_str()),
            ("mem_cube_id", self.config.settings.cube_id.as_str()),
        ] {
            if item
                .metadata
                .get(key)
                .is_some_and(|value| !value.is_null() && value.as_str() != Some(expected))
            {
                return Err("memory item cube ownership mismatch".into());
            }
        }
        Ok(())
    }
    pub fn add(&mut self, user: &str, items: Vec<TextualMemoryItem>) -> Result<(), String> {
        self.add_to(user, MemoryType::Text, items)
    }
    pub fn add_to(
        &mut self,
        user: &str,
        memory_type: MemoryType,
        items: Vec<TextualMemoryItem>,
    ) -> Result<(), String> {
        self.add_to_with_ids(user, memory_type, items).map(|_| ())
    }
    pub fn add_to_with_ids(
        &mut self,
        user: &str,
        memory_type: MemoryType,
        items: Vec<TextualMemoryItem>,
    ) -> Result<Vec<String>, String> {
        self.authorize(user)?;
        for item in &items {
            self.validate_item_scope(item)?;
        }
        self.memory_mut(memory_type)
            .ok_or("textual memory is not initialized")?
            .add_with_ids(items)
    }
    pub fn get_memory(
        &self,
        user: &str,
        memory_type: MemoryType,
        conversations: &[Vec<serde_json::Value>],
        msg_type: &str,
        info: &serde_json::Map<String, serde_json::Value>,
        max_workers: usize,
    ) -> Result<CubeExtraction, String> {
        self.authorize(user)?;
        for (key, expected) in [
            ("user_id", self.config.settings.user_id.as_str()),
            ("mem_cube_id", self.config.settings.cube_id.as_str()),
        ] {
            if info
                .get(key)
                .is_some_and(|value| !value.is_null() && value.as_str() != Some(expected))
            {
                return Err("extraction context cube ownership mismatch".into());
            }
        }
        let Some(TextualMemory::Bound(backend)) = self.memory(memory_type) else {
            return Err("memory extraction requires a bound runtime backend".into());
        };
        let output = backend.get_memory(conversations, msg_type, info, max_workers)?;
        for item in &output.memories {
            self.validate_item_scope(item)?;
        }
        Ok(output)
    }
    pub fn update(&mut self, user: &str, id: &str, item: TextualMemoryItem) -> Result<(), String> {
        self.update_to(user, MemoryType::Text, id, item)
    }
    pub fn get_from(
        &self,
        user: &str,
        memory_type: MemoryType,
        id: &str,
    ) -> Result<Option<TextualMemoryItem>, String> {
        self.authorize_read(user)?;
        crate::memos::validate_item_id(id)?;
        let item = match self
            .memory(memory_type)
            .ok_or("textual memory is not initialized")?
        {
            TextualMemory::Local(store) => store.get_all().into_iter().find(|item| item.id == id),
            TextualMemory::Bound(store) => store.get(id)?,
        };
        if let Some(item) = &item {
            self.validate_item_scope(item)?;
        }
        Ok(item)
    }
    pub fn delete_from(
        &mut self,
        user: &str,
        memory_type: MemoryType,
        ids: &[String],
    ) -> Result<(), String> {
        self.authorize(user)?;
        if ids.len() > 10000 {
            return Err("too many Cube delete IDs".into());
        }
        for id in ids {
            crate::memos::validate_item_id(id)?;
        }
        match self
            .memory_mut(memory_type)
            .ok_or("textual memory is not initialized")?
        {
            TextualMemory::Local(store) => {
                store.delete(ids);
                Ok(())
            }
            TextualMemory::Bound(store) => store.delete(ids),
        }
    }
    pub fn export_of(
        &self,
        user: &str,
        memory_type: MemoryType,
    ) -> Result<serde_json::Value, String> {
        self.authorize_read(user)?;
        if memory_type == MemoryType::Activation {
            return self
                .act_mem
                .as_ref()
                .ok_or("activation memory is not initialized")?
                .snapshot();
        }
        let snapshot = self
            .memory(memory_type)
            .ok_or("textual memory is not initialized")?
            .snapshot()?;
        for item in snapshot_items(&snapshot)? {
            self.validate_item_scope(&item)?;
        }
        Ok(snapshot)
    }
    pub fn update_to(
        &mut self,
        user: &str,
        memory_type: MemoryType,
        id: &str,
        item: TextualMemoryItem,
    ) -> Result<(), String> {
        self.authorize(user)?;
        self.validate_item_scope(&item)?;
        self.memory_mut(memory_type)
            .ok_or("textual memory is not initialized")?
            .update(id, item)
    }
    pub fn get_all(&self, user: &str) -> Result<Vec<TextualMemoryItem>, String> {
        self.get_all_of(user, MemoryType::Text)
    }
    pub fn get_all_of(
        &self,
        user: &str,
        memory_type: MemoryType,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.authorize_read(user)?;
        let items = self
            .memory(memory_type)
            .ok_or("textual memory is not initialized")?
            .get_all()?;
        for item in &items {
            self.validate_item_scope(item)?;
        }
        Ok(items)
    }
    pub fn search(
        &self,
        user: &str,
        query: &str,
        top_k: usize,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.search_in(user, MemoryType::Text, query, top_k)
    }
    pub fn search_in(
        &self,
        user: &str,
        memory_type: MemoryType,
        query: &str,
        top_k: usize,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.search_in_mode(user, memory_type, query, top_k, "fast")
    }
    pub fn search_in_mode(
        &self,
        user: &str,
        memory_type: MemoryType,
        query: &str,
        top_k: usize,
        mode: &str,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.authorize_read(user)?;
        let items = self
            .memory(memory_type)
            .ok_or("textual memory is not initialized")?
            .search_mode(query, top_k, mode)?;
        for item in &items {
            self.validate_item_scope(item)?;
        }
        Ok(items)
    }
    pub fn search_in_context(
        &self,
        user: &str,
        memory_type: MemoryType,
        query: &str,
        top_k: usize,
        mode: &str,
        context: &SearchContext,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.authorize_read(user)?;
        let items = self
            .memory(memory_type)
            .ok_or("textual memory is not initialized")?
            .search_context(query, top_k, mode, context)?;
        for item in &items {
            self.validate_item_scope(item)?;
        }
        Ok(items)
    }
    fn memory(&self, memory_type: MemoryType) -> Option<&TextualMemory> {
        match memory_type {
            MemoryType::Text => self.text_mem.as_ref(),
            MemoryType::Preference => self.pref_mem.as_ref(),
            MemoryType::Activation | MemoryType::Parametric => None,
        }
    }
    fn memory_mut(&mut self, memory_type: MemoryType) -> Option<&mut TextualMemory> {
        match memory_type {
            MemoryType::Text => self.text_mem.as_mut(),
            MemoryType::Preference => self.pref_mem.as_mut(),
            MemoryType::Activation | MemoryType::Parametric => None,
        }
    }
    /// Validate all selected snapshot files and ownership before importing.
    /// Bound remote imports may partially commit; they are not a cross-store transaction.
    pub fn load(
        &mut self,
        directory: &Path,
        memory_types: Option<&[MemoryType]>,
    ) -> Result<(), String> {
        self.authorize(&self.config.settings.user_id)?;
        self.validate_snapshot_config(directory)?;
        self.load_snapshots(directory, memory_types)
    }
    fn validate_snapshot_config(&self, directory: &Path) -> Result<(), String> {
        let config: serde_json::Value = serde_json::from_slice(&read_cube_file(
            directory,
            &self.config.settings.config_filename,
        )?)
        .map_err(|error| error.to_string())?;
        if config
            .get("model_schema")
            .and_then(serde_json::Value::as_str)
            != Some(GeneralMemCubeConfig::MODEL_SCHEMA)
        {
            return Err("cube configuration schema mismatch".into());
        }
        if config.get("user_id").and_then(serde_json::Value::as_str)
            != Some(&self.config.settings.user_id)
            || config.get("cube_id").and_then(serde_json::Value::as_str)
                != Some(&self.config.settings.cube_id)
        {
            return Err("cube configuration ownership mismatch".into());
        }
        Ok(())
    }
    fn load_snapshots(
        &mut self,
        directory: &Path,
        memory_types: Option<&[MemoryType]>,
    ) -> Result<(), String> {
        let mut activation = None;
        if memory_types.is_none_or(|types| types.contains(&MemoryType::Activation)) {
            if let Some(current) = &self.act_mem {
                let source = read_cube_file(
                    directory,
                    self.config
                        .act_mem
                        .memory_filename
                        .as_deref()
                        .ok_or("missing activation filename")?,
                )?;
                let mut staged = current.clone();
                staged.import(&source)?;
                activation = Some(staged);
            }
        }
        let mut snapshots = Vec::new();
        for (memory_type, current, filename) in [
            (
                MemoryType::Text,
                self.text_mem.clone(),
                self.config.text_mem.memory_filename.clone(),
            ),
            (
                MemoryType::Preference,
                self.pref_mem.clone(),
                self.config.pref_mem.memory_filename.clone(),
            ),
        ] {
            if memory_types.is_some_and(|types| !types.contains(&memory_type)) {
                continue;
            }
            let Some(current) = current else { continue };
            let source = read_cube_file(
                directory,
                filename.as_deref().ok_or("missing local memory filename")?,
            )?;
            let snapshot: serde_json::Value =
                serde_json::from_slice(&source).map_err(|error| error.to_string())?;
            for item in &snapshot_items(&snapshot)? {
                self.validate_item_scope(item)?;
            }
            snapshots.push((memory_type, current, snapshot));
        }
        for (memory_type, mut staged, snapshot) in snapshots {
            staged.import(snapshot)?;
            match memory_type {
                MemoryType::Text => self.text_mem = Some(staged),
                MemoryType::Preference => self.pref_mem = Some(staged),
                MemoryType::Activation | MemoryType::Parametric => {}
            }
        }
        if let Some(activation) = activation {
            self.act_mem = Some(activation);
        }
        Ok(())
    }
    /// Hydrate an authorized shared view without importing into any bound
    /// remote store. All selected initialized slots must be local text stores.
    pub fn load_readonly(
        &mut self,
        user: &str,
        directory: &Path,
        memory_types: Option<&[MemoryType]>,
    ) -> Result<(), String> {
        self.authorize_read(user)?;
        let guarded = self
            .snapshot_read_validator
            .as_ref()
            .map(|validate| validate(directory))
            .transpose()?;
        let directory = guarded.as_deref().unwrap_or(directory);
        let validate = self
            .access_validator
            .clone()
            .ok_or("shared local snapshots require a runtime access policy")?;
        self.validate_snapshot_config(directory)?;
        let mut activation = None;
        if memory_types.is_none_or(|types| types.contains(&MemoryType::Activation)) {
            if let Some(current) = &self.act_mem {
                let source = read_cube_file(
                    directory,
                    self.config
                        .act_mem
                        .memory_filename
                        .as_deref()
                        .ok_or("missing activation filename")?,
                )?;
                let mut memory = current.clone();
                memory.import(&source)?;
                activation = Some(memory);
            }
        }
        let mut staged = Vec::new();
        for (kind, component) in [
            (MemoryType::Text, &self.config.text_mem),
            (MemoryType::Preference, &self.config.pref_mem),
        ] {
            if memory_types.is_some_and(|types| !types.contains(&kind))
                || component.backend == "uninitialized"
            {
                continue;
            }
            if component.backend != "naive_text" {
                return Err(
                    "read-only snapshot loading requires selected local textual slots".into(),
                );
            }
            let source = read_cube_file(
                directory,
                component
                    .memory_filename
                    .as_deref()
                    .ok_or("missing local memory filename")?,
            )?;
            let items: Vec<TextualMemoryItem> =
                serde_json::from_slice(&source).map_err(|error| error.to_string())?;
            for item in &items {
                self.validate_item_scope(item)?;
            }
            let mut store = NaiveTextMemory::default();
            store.add(items)?;
            staged.push((
                kind,
                TextualMemory::Bound(Arc::new(ReadOnlyLocalMemory {
                    store,
                    principal: user.into(),
                    validate: validate.clone(),
                })),
            ));
        }
        self.authorize_read(user)?;
        for (kind, memory) in staged {
            match kind {
                MemoryType::Text => self.text_mem = Some(memory),
                MemoryType::Preference => self.pref_mem = Some(memory),
                _ => unreachable!(),
            }
        }
        if let Some(memory) = activation {
            self.act_mem = Some(memory);
        }
        Ok(())
    }
    pub fn dump(
        &self,
        directory: &Path,
        memory_types: Option<&[MemoryType]>,
    ) -> Result<(), String> {
        self.authorize(&self.config.settings.user_id)?;
        let config = serde_json::to_vec_pretty(&self.config.to_value())
            .map_err(|error| error.to_string())?;
        let mut files = vec![(self.config.settings.config_filename.clone(), config)];
        for (memory_type, memory, filename) in [
            (
                MemoryType::Text,
                self.text_mem.as_ref(),
                self.config.text_mem.memory_filename.as_ref(),
            ),
            (
                MemoryType::Preference,
                self.pref_mem.as_ref(),
                self.config.pref_mem.memory_filename.as_ref(),
            ),
        ] {
            if memory_types.is_some_and(|types| !types.contains(&memory_type)) {
                continue;
            }
            if let Some(memory) = memory {
                let snapshot = memory.snapshot()?;
                for item in &snapshot_items(&snapshot)? {
                    self.validate_item_scope(item)?;
                }
                let serialized =
                    serde_json::to_vec_pretty(&snapshot).map_err(|error| error.to_string())?;
                files.push((
                    filename.cloned().ok_or("missing local memory filename")?,
                    serialized,
                ));
            }
        }
        if memory_types.is_none_or(|types| types.contains(&MemoryType::Activation)) {
            if let Some(memory) = &self.act_mem {
                files.push((
                    self.config
                        .act_mem
                        .memory_filename
                        .clone()
                        .ok_or("missing activation filename")?,
                    serde_json::to_vec(&memory.snapshot()?).map_err(|error| error.to_string())?,
                ));
            }
        }
        if memory_types.is_none_or(|types| types.contains(&MemoryType::Parametric))
            && self.config.para_mem.backend == "lora"
        {
            files.push((
                self.config
                    .para_mem
                    .memory_filename
                    .clone()
                    .ok_or("missing parametric memory filename")?,
                b"Placeholder".to_vec(),
            ));
        }
        dump_files_atomic(directory, &files, true)
    }
    pub fn init_from_dir(
        directory: &Path,
        memory_types: Option<&[MemoryType]>,
        default: Option<&GeneralMemCubeConfig>,
        environment: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        Self::init_from_config_file(directory, "config.json", memory_types, default, environment)
    }
    pub fn init_from_config_file(
        directory: &Path,
        filename: &str,
        memory_types: Option<&[MemoryType]>,
        default: Option<&GeneralMemCubeConfig>,
        environment: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        Self::init_from_config_file_with_runtime(
            directory,
            filename,
            memory_types,
            default,
            environment,
            Self::from_config,
        )
    }
    pub fn init_from_config_file_with_runtime(
        directory: &Path,
        filename: &str,
        memory_types: Option<&[MemoryType]>,
        default: Option<&GeneralMemCubeConfig>,
        environment: &BTreeMap<String, String>,
        build: impl FnOnce(GeneralMemCubeConfig) -> Result<Self, String>,
    ) -> Result<Self, String> {
        Self::init_from_config_file_as_user_with_runtime(
            directory,
            filename,
            memory_types,
            default,
            environment,
            None,
            build,
        )
    }
    /// Runtime callers pass the actual principal. Shared hydration is local
    /// and read-only; owner initialization retains normal import semantics.
    pub fn init_from_config_file_as_user_with_runtime(
        directory: &Path,
        filename: &str,
        memory_types: Option<&[MemoryType]>,
        default: Option<&GeneralMemCubeConfig>,
        environment: &BTreeMap<String, String>,
        principal: Option<&str>,
        build: impl FnOnce(GeneralMemCubeConfig) -> Result<Self, String>,
    ) -> Result<Self, String> {
        let mut config = GeneralMemCubeConfig::from_json_file(
            &cube_file_path(directory, filename)?,
            environment,
        )?;
        if let Some(default) = default {
            config = config.merge_with_default(default, environment, directory)?;
        }
        let mut cube = build(config)?;
        if let Some(user) = principal.filter(|user| *user != cube.config.settings.user_id) {
            cube.load_readonly(user, directory, memory_types)?;
        } else {
            cube.load(directory, memory_types)?;
        }
        Ok(cube)
    }
    /// Clone a local Cube. Runtime-backed Cubes use `clone_as_with_runtime` so
    /// their destination graph/vector clients bind to the new Cube identifier.
    pub fn clone_as(&self, user: &str, cube_id: &str) -> Result<Self, String> {
        self.clone_as_with_runtime(user, cube_id, Self::from_config)
    }
    /// Preserve complete backend snapshots (including edges and vectors) when cloning.
    /// IDs are preserved: use `clone_as_with_runtime_and_ids` with `Regenerate`
    /// when source and destination share a graph or vector database.
    /// The builder must create a destination runtime scoped to the supplied config.
    pub fn clone_as_with_runtime(
        &self,
        user: &str,
        cube_id: &str,
        build: impl FnOnce(GeneralMemCubeConfig) -> Result<Self, String>,
    ) -> Result<Self, String> {
        self.clone_as_with_runtime_and_ids(user, cube_id, CloneMemoryIds::Preserve, build)
    }
    /// Clone into a shared backend with fresh record identities and rewritten graph
    /// references. Only structured identity fields are changed, never memory text.
    pub fn clone_as_with_runtime_and_ids(
        &self,
        user: &str,
        cube_id: &str,
        ids: CloneMemoryIds,
        build: impl FnOnce(GeneralMemCubeConfig) -> Result<Self, String>,
    ) -> Result<Self, String> {
        self.authorize(user)?;
        validate_owner(user, cube_id)?;
        if cube_id == self.config.settings.cube_id {
            return Err("clone requires a new cube identifier".into());
        }
        let mut config = self.config.clone();
        config.settings.cube_id = cube_id.into();
        for component in [
            &mut config.text_mem,
            &mut config.act_mem,
            &mut config.para_mem,
            &mut config.pref_mem,
        ] {
            if component.cube_id.is_some() {
                component.cube_id = Some(cube_id.into());
            }
        }
        // Collect and validate every source before any destination store mutation.
        let mut snapshots = Vec::new();
        for (memory_type, memory) in [
            (MemoryType::Text, self.text_mem.as_ref()),
            (MemoryType::Preference, self.pref_mem.as_ref()),
        ] {
            if let Some(memory) = memory {
                let mut snapshot = memory.snapshot()?;
                for item in snapshot_items(&snapshot)? {
                    self.validate_item_scope(&item)?;
                }
                rebind_snapshot_cube(&mut snapshot, cube_id)?;
                snapshots.push((memory_type, snapshot));
            }
        }
        let mut activation_records = if self.act_mem.is_some() {
            let mut records = serde_json::to_value(self.activation_get_all(user)?)
                .map_err(|error| error.to_string())?;
            rebind_snapshot_cube(&mut records, cube_id)?;
            Some(records)
        } else {
            None
        };
        if ids == CloneMemoryIds::Regenerate {
            let mut remapping = BTreeMap::new();
            for (_, snapshot) in &snapshots {
                for item in snapshot_items(snapshot)? {
                    remapping
                        .entry(item.id)
                        .or_insert_with(|| uuid::Uuid::new_v4().to_string());
                }
            }
            if let Some(records) = activation_records.as_mut() {
                for record in records
                    .as_array()
                    .ok_or("activation clone requires records")?
                {
                    let id = record["id"].as_str().ok_or("activation clone ID missing")?;
                    remapping
                        .entry(id.into())
                        .or_insert_with(|| uuid::Uuid::new_v4().to_string());
                }
                remap_snapshot_ids(records, &remapping)?;
            }
            for (_, snapshot) in &mut snapshots {
                remap_snapshot_ids(snapshot, &remapping)?;
            }
        }
        let mut cloned = build(config)?;
        if cloned.config.settings.user_id != user || cloned.config.settings.cube_id != cube_id {
            return Err("clone runtime ownership mismatch".into());
        }
        // Snapshots retain vectors and backend-specific structure. A builder
        // must not silently reinterpret them with another model or slot type.
        for (source, destination) in [
            (&self.config.text_mem, &cloned.config.text_mem),
            (&self.config.pref_mem, &cloned.config.pref_mem),
        ] {
            if source.backend == "uninitialized" {
                continue;
            }
            if source.backend != destination.backend
                || source.embedder.as_ref().map(|value| value.to_value())
                    != destination.embedder.as_ref().map(|value| value.to_value())
            {
                return Err("clone runtime backend or embedding configuration mismatch".into());
            }
        }
        let staged_activation = if let Some(records) = activation_records {
            if self.config.act_mem.backend != cloned.config.act_mem.backend
                || self
                    .config
                    .act_mem
                    .extractor_llm
                    .as_ref()
                    .map(|model| model.to_value())
                    != cloned
                        .config
                        .act_mem
                        .extractor_llm
                        .as_ref()
                        .map(|model| model.to_value())
            {
                return Err("clone activation backend or extractor mismatch".into());
            }
            let mut activation = cloned
                .act_mem
                .as_ref()
                .ok_or("clone activation slot missing")?
                .clone();
            let snapshot = match &activation {
                ActivationMemory::Native(_) => records,
                ActivationMemory::Vllm(_) => {
                    serde_json::json!({"format":"memos-vllm-cache-v1","kv_cache_memories":records})
                }
            };
            activation
                .import(&serde_json::to_vec(&snapshot).map_err(|error| error.to_string())?)?;
            Some(activation)
        } else {
            None
        };
        for (kind, snapshot) in &snapshots {
            for item in snapshot_items(snapshot)? {
                cloned.validate_item_scope(&item)?;
            }
            if cloned.memory(*kind).is_none() {
                return Err("clone destination memory is not initialized".into());
            }
        }
        for (kind, snapshot) in snapshots {
            cloned.memory_mut(kind).unwrap().import(snapshot)?;
        }
        if let Some(activation) = staged_activation {
            cloned.act_mem = Some(activation);
        }
        Ok(cloned)
    }
}
/// Only memory metadata carries Cube scope. Do not rewrite arbitrary user data,
/// relation attributes, collection names, or graph node identifiers.
fn rebind_snapshot_cube(snapshot: &mut serde_json::Value, cube_id: &str) -> Result<(), String> {
    fn rebind_records(
        records: &mut serde_json::Value,
        cube_id: &str,
        textual_vectors: bool,
    ) -> Result<(), String> {
        for record in records
            .as_array_mut()
            .ok_or("snapshot collection must be an array")?
        {
            let record = if textual_vectors {
                record
                    .get_mut("payload")
                    .ok_or("snapshot vector payload missing")?
            } else {
                record
            };
            for field in ["metadata", "payload"] {
                if let Some(metadata) = record
                    .get_mut(field)
                    .and_then(serde_json::Value::as_object_mut)
                {
                    if metadata
                        .get("mem_cube_id")
                        .is_some_and(|value| !value.is_null())
                    {
                        metadata.insert("mem_cube_id".into(), serde_json::json!(cube_id));
                    }
                }
            }
        }
        Ok(())
    }
    if snapshot.is_array() {
        let textual_vectors = snapshot
            .as_array()
            .unwrap()
            .iter()
            .any(|record| record.get("payload").is_some());
        rebind_records(snapshot, cube_id, textual_vectors)
    } else if let Some(nodes) = snapshot.get_mut("nodes") {
        rebind_records(nodes, cube_id, false)
    } else {
        for records in snapshot
            .as_object_mut()
            .ok_or("snapshot must be an object or array")?
            .values_mut()
        {
            rebind_records(records, cube_id, false)?;
        }
        Ok(())
    }
}
fn remap_snapshot_ids(
    snapshot: &mut serde_json::Value,
    ids: &BTreeMap<String, String>,
) -> Result<(), String> {
    use serde_json::Value;
    fn reference(value: &mut Value, ids: &BTreeMap<String, String>) {
        if let Some(replacement) = value.as_str().and_then(|id| ids.get(id)) {
            *value = Value::String(replacement.clone());
        }
    }
    fn records(
        records: &mut Value,
        ids: &BTreeMap<String, String>,
        textual_vectors: bool,
    ) -> Result<(), String> {
        for record in records
            .as_array_mut()
            .ok_or("snapshot collection must be an array")?
        {
            reference(
                record.get_mut("id").ok_or("snapshot record ID missing")?,
                ids,
            );
            let record = if textual_vectors {
                let payload = record
                    .get_mut("payload")
                    .ok_or("snapshot vector payload missing")?;
                reference(
                    payload.get_mut("id").ok_or("snapshot textual ID missing")?,
                    ids,
                );
                payload
            } else {
                record
            };
            for field in ["metadata", "payload"] {
                let Some(metadata) = record.get_mut(field).and_then(Value::as_object_mut) else {
                    continue;
                };
                for key in ["working_binding", "parent_id", "original_memory_id"] {
                    if let Some(value) = metadata.get_mut(key) {
                        reference(value, ids);
                    }
                }
                for key in ["evolve_to", "children_ids", "related_ids", "summary_ids"] {
                    if let Some(values) = metadata.get_mut(key).and_then(Value::as_array_mut) {
                        for value in values {
                            reference(value, ids);
                        }
                    }
                }
                if let Some(history) = metadata.get_mut("history").and_then(Value::as_array_mut) {
                    for entry in history {
                        if let Some(id) = entry.get_mut("archived_memory_id") {
                            reference(id, ids);
                        }
                    }
                }
            }
        }
        Ok(())
    }
    if snapshot.is_array() {
        let textual_vectors = snapshot
            .as_array()
            .unwrap()
            .iter()
            .any(|record| record.get("payload").is_some());
        return records(snapshot, ids, textual_vectors);
    }
    if snapshot.get("nodes").is_some() {
        records(&mut snapshot["nodes"], ids, false)?;
        if let Some(edges) = snapshot.get_mut("edges") {
            for edge in edges
                .as_array_mut()
                .ok_or("snapshot edges must be an array")?
            {
                for key in ["source", "target"] {
                    let endpoint = edge.get_mut(key).ok_or("snapshot edge endpoint missing")?;
                    let id = endpoint
                        .as_str()
                        .ok_or("snapshot edge endpoint must be a string")?;
                    // An incomplete export must not attach cloned nodes to source nodes.
                    if !ids.contains_key(id) {
                        return Err("clone edge references a node outside the snapshot".into());
                    }
                    reference(endpoint, ids);
                }
            }
        }
        if let Some(vectors) = snapshot.get_mut("embeddings") {
            let vectors = vectors
                .as_object_mut()
                .ok_or("snapshot embeddings must be an object")?;
            let mut remapped = serde_json::Map::new();
            for (id, vector) in std::mem::take(vectors) {
                remapped.insert(ids.get(&id).cloned().unwrap_or(id), vector);
            }
            *vectors = remapped;
        }
        Ok(())
    } else {
        for collection in snapshot
            .as_object_mut()
            .ok_or("snapshot must be an object or array")?
            .values_mut()
        {
            records(collection, ids, false)?;
        }
        Ok(())
    }
}
fn validate_owner(user: &str, cube: &str) -> Result<(), String> {
    if user.trim().is_empty() || cube.trim().is_empty() {
        Err("cube and user identifiers must not be empty".into())
    } else {
        Ok(())
    }
}
fn relative_filename(filename: &str) -> Result<&Path, String> {
    let path = Path::new(filename);
    if filename.is_empty()
        || path
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err("cube filenames must remain inside the cube directory".into());
    }
    Ok(path)
}
fn read_cube_file(directory: &Path, filename: &str) -> Result<Vec<u8>, String> {
    std::fs::read(cube_file_path(directory, filename)?).map_err(|error| error.to_string())
}
fn cube_file_path(directory: &Path, filename: &str) -> Result<std::path::PathBuf, String> {
    let root = directory
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let path = root
        .join(relative_filename(filename)?)
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if !path.starts_with(&root) {
        return Err("cube file escapes cube directory".into());
    }
    Ok(path)
}
fn dump_files_atomic(
    directory: &Path,
    files: &[(String, Vec<u8>)],
    allow_empty: bool,
) -> Result<(), String> {
    for (filename, _) in files {
        relative_filename(filename)?;
    }
    let existed = match std::fs::symlink_metadata(directory) {
        Ok(metadata) => {
            if !allow_empty
                || metadata.file_type().is_symlink()
                || !metadata.is_dir()
                || std::fs::read_dir(directory)
                    .map_err(|error| error.to_string())?
                    .next()
                    .is_some()
            {
                return Err("cube dump directory must be empty".into());
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.to_string()),
    };
    let parent = directory
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let staging = tempfile::Builder::new()
        .prefix(".memos-cube-")
        .tempdir_in(parent)
        .map_err(|error| error.to_string())?;
    for (filename, bytes) in files {
        let path = staging.path().join(filename);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)
            .map_err(|error| error.to_string())?;
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|error| error.to_string())?;
    }
    if existed {
        std::fs::remove_dir(directory).map_err(|error| error.to_string())?;
    }
    if let Err(error) = std::fs::rename(staging.path(), directory) {
        if existed {
            let _ = std::fs::create_dir(directory);
        }
        return Err(error.to_string());
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextCubeConfig {
    pub user_id: String,
    pub cube_id: String,
    pub model_schema: String,
}

#[derive(Debug, Clone)]
pub struct TextCube {
    pub config: TextCubeConfig,
    pub memory: NaiveTextMemory,
}

impl TextCube {
    pub fn new(user_id: impl Into<String>, cube_id: impl Into<String>) -> Result<Self, String> {
        let config = TextCubeConfig {
            user_id: user_id.into(),
            cube_id: cube_id.into(),
            model_schema: "poem.memos.TextCube.v1".into(),
        };
        Self::validate(&config)?;
        Ok(Self {
            config,
            memory: Default::default(),
        })
    }
    fn validate(config: &TextCubeConfig) -> Result<(), String> {
        if config.user_id.trim().is_empty() || config.cube_id.trim().is_empty() {
            return Err("cube and user identifiers must not be empty".into());
        }
        if config.model_schema != "poem.memos.TextCube.v1" {
            return Err("unsupported textual cube schema".into());
        }
        Ok(())
    }
    /// Create a new directory and never overwrite an existing cube.
    pub fn dump(&self, directory: &Path) -> Result<(), String> {
        Self::validate(&self.config)?;
        let config = serde_json::to_vec_pretty(&self.config).map_err(|e| e.to_string())?;
        let memory = self.memory.dump_json().map_err(|e| e.to_string())?;
        dump_files_atomic(
            directory,
            &[
                ("config.json".into(), config),
                ("textual_memory.json".into(), memory.into_bytes()),
            ],
            false,
        )
    }
    pub fn load(directory: &Path) -> Result<Self, String> {
        let config: TextCubeConfig =
            serde_json::from_slice(&read_cube_file(directory, "config.json")?)
                .map_err(|e| e.to_string())?;
        Self::validate(&config)?;
        let mut memory = NaiveTextMemory::default();
        memory
            .load_json(
                &String::from_utf8(read_cube_file(directory, "textual_memory.json")?)
                    .map_err(|error| error.to_string())?,
            )
            .map_err(|e| e.to_string())?;
        Ok(Self { config, memory })
    }
}

/// Explicit user ownership is checked for registration, removal, ingestion and retrieval.
#[derive(Default)]
pub struct CubeRegistry {
    cubes: BTreeMap<String, TextCube>,
}
impl CubeRegistry {
    pub fn register(&mut self, user: &str, cube: TextCube) -> Result<(), String> {
        TextCube::validate(&cube.config)?;
        if cube.config.user_id != user {
            return Err("cube belongs to another user".into());
        }
        if self.cubes.contains_key(&cube.config.cube_id) {
            return Err("cube is already registered".into());
        }
        self.cubes.insert(cube.config.cube_id.clone(), cube);
        Ok(())
    }
    fn owned(&self, user: &str, id: &str) -> Result<&TextCube, String> {
        self.cubes
            .get(id)
            .filter(|cube| cube.config.user_id == user)
            .ok_or_else(|| "cube unavailable to user".into())
    }
    pub fn unregister(&mut self, user: &str, id: &str) -> Result<TextCube, String> {
        self.owned(user, id)?;
        self.cubes
            .remove(id)
            .ok_or_else(|| "cube unavailable".into())
    }
    pub fn add(
        &mut self,
        user: &str,
        id: &str,
        items: Vec<TextualMemoryItem>,
    ) -> Result<(), String> {
        self.owned(user, id)?;
        self.cubes
            .get_mut(id)
            .ok_or_else(|| "cube unavailable".to_string())?
            .memory
            .add(items)?;
        Ok(())
    }
    pub fn search(
        &self,
        user: &str,
        ids: &[String],
        query: &str,
        top_k: usize,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        let mut merged = NaiveTextMemory::default();
        for id in ids {
            merged.add(self.owned(user, id)?.memory.get_all())?;
        }
        Ok(merged.search(query, top_k))
    }
    pub fn list(&self, user: &str) -> Vec<String> {
        self.cubes
            .values()
            .filter(|cube| cube.config.user_id == user)
            .map(|cube| cube.config.cube_id.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cube_roundtrip_routing_and_owner_boundaries() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("cube");
        let mut cube = TextCube::new("alice", "one").unwrap();
        cube.memory
            .add([TextualMemoryItem::new("Rust memory")])
            .unwrap();
        cube.dump(&path).unwrap();
        assert!(cube.dump(&path).is_err());
        let loaded = TextCube::load(&path).unwrap();
        assert_eq!(loaded.memory.get_all(), cube.memory.get_all());
        let mut registry = CubeRegistry::default();
        registry.register("alice", loaded).unwrap();
        assert!(registry.register("alice", cube.clone()).is_err());
        assert!(registry.search("bob", &["one".into()], "Rust", 1).is_err());
        assert!(registry.unregister("bob", "one").is_err());
        assert_eq!(
            registry
                .search("alice", &["one".into()], "Rust", 1)
                .unwrap()[0]
                .memory,
            "Rust memory"
        );
        registry.unregister("alice", "one").unwrap();
        assert!(registry.list("alice").is_empty());
    }
}

#[cfg(test)]
mod general_tests {
    use super::*;
    use serde_json::{Value, json};
    fn fixture() -> Value {
        serde_json::from_str(include_str!("../tests/fixtures/memos-general-cube.json")).unwrap()
    }
    fn configured() -> GeneralMemCube {
        GeneralMemCube::from_value(
            &fixture()["cases"][1]["input"],
            &BTreeMap::new(),
            Path::new("."),
        )
        .unwrap()
    }
    #[test]
    fn shared_runtime_policy_rechecks_reads_and_fences_all_mutating_lifecycle() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let granted = Arc::new(AtomicBool::new(true));
        let policy_grant = granted.clone();
        let mut source = configured();
        let item = TextualMemoryItem::new("shared memory");
        let id = item.id.clone();
        source.add("alice", vec![item.clone()]).unwrap();
        let mut cube = source.with_access_validator(Arc::new(move |user, write| {
            if user == "bob" && !write && policy_grant.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err("runtime policy denied".into())
            }
        }));
        assert!(
            cube.get_from("bob", MemoryType::Text, &id)
                .unwrap()
                .is_some()
        );
        assert_eq!(cube.get_all("bob").unwrap().len(), 1);
        assert_eq!(cube.search("bob", "shared", 1).unwrap().len(), 1);
        assert!(cube.export_of("bob", MemoryType::Text).is_ok());
        // Even supplying the owner's name cannot bypass the runtime policy.
        assert!(cube.get_all("alice").is_err());
        assert!(cube.add("bob", vec![]).is_err());
        assert!(cube.update("bob", &id, item).is_err());
        assert!(
            cube.delete_from("bob", MemoryType::Text, &[id.clone()])
                .is_err()
        );
        assert!(cube.initialize("bob", MemoryType::Text).is_err());
        assert!(
            cube.get_memory(
                "bob",
                MemoryType::Text,
                &[],
                "chat",
                &serde_json::Map::new(),
                1
            )
            .is_err()
        );
        assert!(cube.clone_as("bob", "copy").is_err());
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("unwritten");
        assert!(cube.dump(&target, None).is_err());
        assert!(!target.exists());
        assert_eq!(
            cube.load(&target, None).unwrap_err(),
            "runtime policy denied"
        );
        granted.store(false, Ordering::SeqCst);
        assert!(cube.get_from("bob", MemoryType::Text, &id).is_err());
        assert!(cube.get_all("bob").is_err());
        assert!(cube.search("bob", "shared", 1).is_err());
        assert!(cube.export_of("bob", MemoryType::Text).is_err());
    }
    #[test]
    fn actual_general_configuration_factory_and_naive_dump_match_original_python() {
        let fixture = fixture();
        let directory = tempfile::tempdir().unwrap();
        for (index, case) in fixture["cases"].as_array().unwrap().iter().enumerate() {
            let mut cube =
                GeneralMemCube::from_value(&case["input"], &BTreeMap::new(), directory.path())
                    .unwrap();
            assert_eq!(cube.config().to_value(), case["config"]);
            if let Some(items) = case["memory"].as_array() {
                cube.add(
                    "alice",
                    items
                        .iter()
                        .map(|item| serde_json::from_value(item.clone()).unwrap())
                        .collect(),
                )
                .unwrap();
            }
            let target = directory.path().join(format!("cube-{index}"));
            cube.dump(&target, None).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(
                    &std::fs::read(target.join(cube.config().settings.config_filename.clone()))
                        .unwrap()
                )
                .unwrap(),
                case["config"]
            );
            if cube.text_mem().is_some() {
                assert_eq!(
                    serde_json::from_slice::<Value>(
                        &std::fs::read(
                            target.join(cube.config().text_mem.memory_filename.clone().unwrap())
                        )
                        .unwrap()
                    )
                    .unwrap(),
                    case["memory"]
                );
            }
            let restored = GeneralMemCube::init_from_config_file(
                &target,
                &cube.config().settings.config_filename,
                None,
                None,
                &BTreeMap::new(),
            )
            .unwrap();
            assert_eq!(restored.config().to_value(), case["config"]);
            if cube.text_mem().is_some() {
                assert_eq!(
                    restored.get_all("alice").unwrap(),
                    cube.get_all("alice").unwrap()
                );
                assert_eq!(
                    restored.search("alice", "tea", 1).unwrap()[0].memory,
                    "user likes tea"
                );
            } else {
                assert!(restored.text_mem().is_none());
            }
        }
        assert_eq!(fixture["default_cube_id_shared"], true);
        let first = GeneralMemCubeConfig::parse(&json!({}), &BTreeMap::new()).unwrap();
        let second = GeneralMemCubeConfig::parse(&json!({}), &BTreeMap::new()).unwrap();
        assert_eq!(first.settings.cube_id, second.settings.cube_id);
    }
    #[test]
    fn load_batch_is_atomic_and_schema_scope_and_selection_precede_mutation() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("cube");
        let mut cube = configured();
        let known = TextualMemoryItem::new("existing");
        cube.add("alice", vec![known.clone()]).unwrap();
        cube.dump(&target, None).unwrap();
        let new = TextualMemoryItem::new("valid");
        std::fs::write(
            target.join("textual_memory.json"),
            json!([serde_json::to_value(new).unwrap(),{"id":"invalid","memory":"bad"}]).to_string(),
        )
        .unwrap();
        assert!(cube.load(&target, None).is_err());
        assert_eq!(cube.get_all("alice").unwrap(), vec![known.clone()]);
        cube.load(&target, Some(&[])).unwrap();
        assert_eq!(cube.get_all("alice").unwrap(), vec![known]);
        let mut config = cube.config().to_value();
        config["model_schema"] = json!("wrong");
        std::fs::write(target.join("config.json"), config.to_string()).unwrap();
        assert!(cube.load(&target, Some(&[])).is_err());
        config["model_schema"] = json!(GeneralMemCubeConfig::MODEL_SCHEMA);
        config["user_id"] = json!("bob");
        std::fs::write(target.join("config.json"), config.to_string()).unwrap();
        assert!(cube.load(&target, None).is_err());
        let mut other = TextualMemoryItem::new("other");
        other.metadata["user_id"] = json!("bob");
        assert!(
            cube.add("alice", vec![TextualMemoryItem::new("first"), other])
                .is_err()
        );
        assert_eq!(cube.get_all("alice").unwrap().len(), 1);
        assert!(cube.get_all("bob").is_err());
    }
    #[test]
    fn atomic_dump_preserves_existing_data_and_rejects_unsafe_or_colliding_paths() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("cube");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("history"), "keep").unwrap();
        assert!(configured().dump(&target, None).is_err());
        assert_eq!(
            std::fs::read_to_string(target.join("history")).unwrap(),
            "keep"
        );
        let mut value = fixture()["cases"][1]["input"].clone();
        value["text_mem"]["config"]["memory_filename"] = json!("config.json/nested");
        let cube = GeneralMemCube::from_value(&value, &BTreeMap::new(), directory.path()).unwrap();
        let empty = directory.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        assert!(cube.dump(&empty, None).is_err());
        assert!(std::fs::read_dir(&empty).unwrap().next().is_none());
        value["text_mem"]["config"]["memory_filename"] = json!("../escape.json");
        assert!(GeneralMemCube::from_value(&value, &BTreeMap::new(), directory.path()).is_err());
        value["text_mem"]["config"]["memory_filename"] = json!("config.json");
        assert!(GeneralMemCube::from_value(&value, &BTreeMap::new(), directory.path()).is_err());
        let selected = directory.path().join("selected");
        configured()
            .dump(&selected, Some(&[MemoryType::Activation]))
            .unwrap();
        assert!(selected.join("config.json").exists());
        assert!(!selected.join("textual_memory.json").exists());
    }
    #[test]
    fn default_config_merge_and_owned_snapshot_clone_run_real_lifecycle() {
        let fixture = fixture();
        let directory = tempfile::tempdir().unwrap();
        let env = BTreeMap::new();
        for case in fixture["graph_merges"].as_array().unwrap() {
            let existing = GeneralMemCubeConfig::parse(&case["existing"], &env).unwrap();
            let default = GeneralMemCubeConfig::parse(&case["default"], &env).unwrap();
            assert_eq!(
                existing
                    .merge_with_default(&default, &env, directory.path())
                    .unwrap()
                    .to_value(),
                case["expected"]
            );
        }
        let existing = GeneralMemCubeConfig::parse(&fixture["merge"]["existing"], &env).unwrap();
        let default = GeneralMemCubeConfig::parse(&fixture["merge"]["default"], &env).unwrap();
        assert_eq!(
            existing
                .merge_with_default(&default, &env, directory.path())
                .unwrap()
                .to_value(),
            fixture["merge"]["expected"]
        );
        let mut cube = GeneralMemCube::from_config(existing).unwrap();
        let mut item = TextualMemoryItem::new("history");
        item.metadata["mem_cube_id"] = json!("one");
        cube.add("alice", vec![item.clone()]).unwrap();
        let source = directory.path().join("source");
        cube.dump(&source, None).unwrap();
        let merged = GeneralMemCube::init_from_dir(&source, None, Some(&default), &env).unwrap();
        assert_eq!(merged.config().to_value(), fixture["merge"]["expected"]);
        assert_eq!(merged.get_all("alice").unwrap(), vec![item.clone()]);
        assert!(cube.clone_as("bob", "two").is_err());
        assert!(cube.clone_as("alice", "one").is_err());
        let cloned = cube.clone_as("alice", "two").unwrap();
        assert_eq!(cloned.get_all("alice").unwrap()[0].id, item.id);
        assert_eq!(
            cloned.get_all("alice").unwrap()[0].metadata["mem_cube_id"],
            "two"
        );
        assert_eq!(
            cube.get_all("alice").unwrap()[0].metadata["mem_cube_id"],
            "one"
        );
        let target = directory.path().join("clone");
        cloned.dump(&target, None).unwrap();
        let restored = GeneralMemCube::init_from_dir(&target, None, None, &env).unwrap();
        assert_eq!(restored.config().settings.cube_id, "two");
    }
    #[test]
    fn unsupported_gpu_and_remote_slots_cannot_be_silently_ignored() {
        let env = BTreeMap::new();
        for slot in ["act_mem"] {
            let backend = "kv_cache";
            let value = json!({"user_id":"alice","cube_id":"one",slot:{"backend":backend,"config":{"extractor_llm":{"backend":"huggingface","config":{"model_name_or_path":"model"}}}}});
            assert!(
                GeneralMemCube::from_value(&value, &env, Path::new("."))
                    .err()
                    .unwrap()
                    .contains("not implemented")
            );
        }
        let lora = json!({"user_id":"alice","cube_id":"one","para_mem":{"backend":"lora","config":{"extractor_llm":{"backend":"huggingface","config":{"model_name_or_path":"model"}}}}});
        let directory = tempfile::tempdir().unwrap();
        let cube = GeneralMemCube::from_value(&lora, &env, directory.path()).unwrap();
        let target = directory.path().join("lora-cube");
        cube.dump(&target, None).unwrap();
        assert_eq!(
            std::fs::read(target.join("parametric_memory.adapter")).unwrap(),
            b"Placeholder"
        );
        // Upstream LoRAMemory.load is intentionally a no-op; the file is
        // accepted but no adapter state is exposed by the Rust Cube either.
        let restored = GeneralMemCube::init_from_dir(&target, None, None, &env).unwrap();
        assert_eq!(restored.config().para_mem.backend, "lora");
        let value = json!({"backend":"general_text","config":{"extractor_llm":{"backend":"ollama","config":{"model_name_or_path":"extract"}},"embedder":{"backend":"ollama","config":{"model_name_or_path":"embed"}},"vector_db":{"backend":"qdrant","config":{"collection_name":"memories","url":"https://example.com"}}}});
        let config = MemoryConfigFactory::parse(&value, &env).unwrap();
        assert!(
            MemoryFactory::textual_from_config(&config)
                .err()
                .unwrap()
                .contains("bound graph/model runtime")
        );
        let value = fixture()["graph_merges"][0]["existing"].clone();
        assert!(
            GeneralMemCube::from_value(&value, &env, Path::new("."))
                .err()
                .unwrap()
                .contains("bound graph/model runtime")
        );
        let mut invalid =
            GeneralMemCubeConfig::parse(&json!({"user_id":"alice","cube_id":"one"}), &env).unwrap();
        invalid.text_mem.memory_filename = Some("undeclared.json".into());
        assert!(GeneralMemCube::from_config(invalid).is_err());
        assert!(MemoryType::parse("unknown").is_err());
    }
}

#[cfg(test)]
mod bound_lifecycle_tests {
    use super::*;
    use serde_json::{Value, json};
    use std::sync::Mutex;

    struct GraphSnapshot(Mutex<Value>);
    impl TextualMemoryBackend for GraphSnapshot {
        fn add(&self, _: Vec<TextualMemoryItem>) -> Result<(), String> {
            Err("test graph requires snapshot import".into())
        }
        fn update(&self, _: &str, _: TextualMemoryItem) -> Result<(), String> {
            Err("test graph requires snapshot import".into())
        }
        fn get_all(&self) -> Result<Vec<TextualMemoryItem>, String> {
            snapshot_items(&self.export_snapshot()?)
        }
        fn search(&self, _: &str, top_k: usize) -> Result<Vec<TextualMemoryItem>, String> {
            Ok(self.get_all()?.into_iter().take(top_k).collect())
        }
        fn export_snapshot(&self) -> Result<Value, String> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn import_snapshot(&self, snapshot: Value) -> Result<(), String> {
            *self.0.lock().unwrap() = snapshot;
            Ok(())
        }
    }
    fn bound(config: GeneralMemCubeConfig) -> Result<GeneralMemCube, String> {
        GeneralMemCube::from_config_with_factory(config, |component| {
            if component.backend == "uninitialized" {
                return Ok(None);
            }
            Ok(Some(TextualMemory::Bound(Arc::new(GraphSnapshot(
                Mutex::new(json!({"nodes":[], "edges":[]})),
            )))))
        })
    }
    #[test]
    fn bound_clone_and_disk_roundtrip_preserve_graph_edges_vectors_and_scope() {
        let fixture: Value =
            serde_json::from_str(include_str!("../tests/fixtures/memos-general-cube.json"))
                .unwrap();
        let config =
            GeneralMemCubeConfig::parse(&fixture["graph_merges"][0]["existing"], &BTreeMap::new())
                .unwrap();
        let owner = config.settings.user_id.clone();
        let original_id = config.settings.cube_id.clone();
        let mut cube = bound(config).unwrap();
        let mut item = TextualMemoryItem::new("connected memory");
        item.metadata["mem_cube_id"] = json!(original_id);
        item.metadata["user_id"] = json!(owner);
        let snapshot = json!({
            "nodes":[item],
            "edges":[{"source":item.id,"target":item.id,"type":"RELATED","attributes":{"mem_cube_id":"user data"}}],
            "embeddings":{item.id.clone():[0.2,0.8]}
        });
        cube.text_mem
            .as_mut()
            .unwrap()
            .import(snapshot.clone())
            .unwrap();
        let cloned = cube
            .clone_as_with_runtime(&owner, "destination", bound)
            .unwrap();
        let exported = cloned.text_mem().unwrap().snapshot().unwrap();
        assert_eq!(exported["edges"], snapshot["edges"]);
        assert_eq!(exported["embeddings"], snapshot["embeddings"]);
        assert_eq!(
            exported["nodes"][0]["metadata"]["mem_cube_id"],
            "destination"
        );
        assert_eq!(cube.text_mem().unwrap().snapshot().unwrap(), snapshot);
        assert!(cube.clone_as(&owner, "requires-runtime").is_err());
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("cube");
        cloned.dump(&path, None).unwrap();
        let restored = GeneralMemCube::init_from_config_file_with_runtime(
            &path,
            &cloned.config().settings.config_filename,
            None,
            None,
            &BTreeMap::new(),
            bound,
        )
        .unwrap();
        assert_eq!(restored.text_mem().unwrap().snapshot().unwrap(), exported);
        assert_eq!(
            restored.search(&owner, "connected", 1).unwrap()[0].id,
            item.id
        );
        assert!(restored.search("other", "connected", 1).is_err());
    }
    #[test]
    fn shared_backend_clone_allocates_ids_and_preserves_only_structured_references() {
        // Model a vector/graph service where upserting an existing UUID overwrites
        // that record globally, even when callers use different Cube scopes.
        struct SharedBackend {
            records: Arc<Mutex<BTreeMap<String, Value>>>,
            cube: String,
            snapshot: Mutex<Value>,
        }
        impl TextualMemoryBackend for SharedBackend {
            fn add(&self, _: Vec<TextualMemoryItem>) -> Result<(), String> {
                unreachable!()
            }
            fn update(&self, _: &str, _: TextualMemoryItem) -> Result<(), String> {
                unreachable!()
            }
            fn get_all(&self) -> Result<Vec<TextualMemoryItem>, String> {
                snapshot_items(&self.export_snapshot()?)
            }
            fn search(&self, _: &str, _: usize) -> Result<Vec<TextualMemoryItem>, String> {
                self.get_all()
            }
            fn export_snapshot(&self) -> Result<Value, String> {
                let mut snapshot = self.snapshot.lock().unwrap().clone();
                snapshot["nodes"] = Value::Array(
                    self.records
                        .lock()
                        .unwrap()
                        .values()
                        .filter(|node| node["metadata"]["mem_cube_id"] == self.cube)
                        .cloned()
                        .collect(),
                );
                Ok(snapshot)
            }
            fn import_snapshot(&self, snapshot: Value) -> Result<(), String> {
                for node in snapshot["nodes"].as_array().unwrap() {
                    self.records
                        .lock()
                        .unwrap()
                        .insert(node["id"].as_str().unwrap().into(), node.clone());
                }
                *self.snapshot.lock().unwrap() = snapshot;
                Ok(())
            }
        }
        let fixture: Value =
            serde_json::from_str(include_str!("../tests/fixtures/memos-general-cube.json"))
                .unwrap();
        let config =
            GeneralMemCubeConfig::parse(&fixture["graph_merges"][0]["existing"], &BTreeMap::new())
                .unwrap();
        let owner = config.settings.user_id.clone();
        let original_id = config.settings.cube_id.clone();
        let records = Arc::new(Mutex::new(BTreeMap::new()));
        let build = |config: GeneralMemCubeConfig| {
            let cube = config.settings.cube_id.clone();
            GeneralMemCube::from_config_with_factory(config, |component| {
                if component.backend == "uninitialized" {
                    return Ok(None);
                }
                Ok(Some(TextualMemory::Bound(Arc::new(SharedBackend {
                    records: records.clone(),
                    cube: cube.clone(),
                    snapshot: Mutex::new(json!({"nodes":[],"edges":[]})),
                }))))
            })
        };
        let mut source = build(config).unwrap();
        let mut item = TextualMemoryItem::new("a UUID in user text must not be rewritten");
        let old = item.id.clone();
        item.memory = old.clone();
        item.metadata["mem_cube_id"] = json!(original_id);
        item.metadata["working_binding"] = json!(old);
        item.metadata["evolve_to"] = json!([old]);
        item.metadata["background"] = json!(old);
        let snapshot = json!({"nodes":[item],"edges":[{"source":old,"target":old,"type":"RELATED"}],"embeddings":{old.clone():[0.3,0.7]}});
        source
            .text_mem
            .as_mut()
            .unwrap()
            .import(snapshot.clone())
            .unwrap();
        let cloned = source
            .clone_as_with_runtime_and_ids(&owner, "destination", CloneMemoryIds::Regenerate, build)
            .unwrap();
        let result = cloned.text_mem().unwrap().snapshot().unwrap();
        let new = result["nodes"][0]["id"].as_str().unwrap();
        assert_ne!(new, old);
        assert_eq!(records.lock().unwrap().len(), 2);
        assert_eq!(source.text_mem().unwrap().snapshot().unwrap(), snapshot);
        assert_eq!(result["nodes"][0]["memory"], old);
        assert_eq!(result["nodes"][0]["metadata"]["background"], old);
        assert_eq!(result["nodes"][0]["metadata"]["working_binding"], new);
        assert_eq!(result["nodes"][0]["metadata"]["evolve_to"], json!([new]));
        assert_eq!(result["edges"][0]["source"], new);
        assert_eq!(result["edges"][0]["target"], new);
        assert_eq!(result["embeddings"][new], json!([0.3, 0.7]));
    }
    #[test]
    fn vector_snapshot_ids_remap_without_rewriting_payload_text_or_collection_names() {
        let id = uuid::Uuid::new_v4().to_string();
        let target = uuid::Uuid::new_v4().to_string();
        let mut snapshot = json!({id.clone():[{"id":id,"vector":[1.0],"payload":{"memory":id,"topic":id,"mem_cube_id":"source"}}]});
        remap_snapshot_ids(
            &mut snapshot,
            &BTreeMap::from([(id.clone(), target.clone())]),
        )
        .unwrap();
        assert_eq!(snapshot[&id][0]["id"], target);
        assert_eq!(snapshot[&id][0]["payload"]["memory"], id);
        assert_eq!(snapshot[&id][0]["payload"]["topic"], id);
        let mut incomplete =
            json!({"nodes":[],"edges":[{"source":id,"target":id,"type":"RELATED"}]});
        assert!(remap_snapshot_ids(&mut incomplete, &BTreeMap::new()).is_err());
    }
    #[test]
    fn general_vector_clone_rewrites_both_ids_and_nested_scope_without_changing_user_data() {
        let config = GeneralMemCubeConfig::parse(&json!({"user_id":"alice","cube_id":"source","text_mem":{"backend":"general_text","config":{
            "extractor_llm":{"backend":"ollama","config":{"model_name_or_path":"extract"}},
            "embedder":{"backend":"ollama","config":{"model_name_or_path":"embed"}},
            "vector_db":{"backend":"qdrant","config":{"collection_name":"memories","vector_dimension":2}}
        }}}), &BTreeMap::new()).unwrap();
        let mut item = TextualMemoryItem::new("unchanged");
        let id = item.id.clone();
        item.memory = id.clone();
        item.metadata["user_id"] = json!("alice");
        item.metadata["mem_cube_id"] = json!("source");
        item.metadata["working_binding"] = json!(id);
        item.metadata["evolve_to"] = json!([id]);
        item.metadata["children_ids"] = json!([id]);
        item.metadata["summary_ids"] = json!([id, "external-summary"]);
        item.metadata["parent_id"] = json!(id);
        item.metadata["info"] =
            json!({"id":id,"mem_cube_id":"source","metadata":{"mem_cube_id":"source"}});
        let snapshot =
            json!([{"id":id,"vector":[0.2,0.8],"payload":item.to_dict_checked().unwrap()}]);
        let mut source = bound(config).unwrap();
        source
            .text_mem
            .as_mut()
            .unwrap()
            .import(snapshot.clone())
            .unwrap();
        for policy in [CloneMemoryIds::Preserve, CloneMemoryIds::Regenerate] {
            let cloned = source
                .clone_as_with_runtime_and_ids("alice", "destination", policy, bound)
                .unwrap();
            let exported = cloned.text_mem.as_ref().unwrap().snapshot().unwrap();
            let new_id = exported[0]["id"].as_str().unwrap();
            assert_eq!(exported[0]["payload"]["id"], new_id);
            assert_eq!(
                exported[0]["payload"]["metadata"]["mem_cube_id"],
                "destination"
            );
            assert_eq!(
                exported[0]["payload"]["metadata"]["working_binding"],
                new_id
            );
            assert_eq!(
                exported[0]["payload"]["metadata"]["evolve_to"],
                json!([new_id])
            );
            assert_eq!(
                exported[0]["payload"]["metadata"]["children_ids"],
                json!([new_id])
            );
            assert_eq!(
                exported[0]["payload"]["metadata"]["summary_ids"],
                json!([new_id, "external-summary"])
            );
            assert_eq!(exported[0]["payload"]["metadata"]["parent_id"], new_id);
            assert_eq!(exported[0]["payload"]["memory"], id);
            assert_eq!(
                exported[0]["payload"]["metadata"]["info"],
                item.metadata["info"]
            );
            assert_eq!(exported[0]["vector"], json!([0.2, 0.8]));
            assert_eq!(new_id == id, policy == CloneMemoryIds::Preserve);
        }
        assert_eq!(
            source.text_mem.as_ref().unwrap().snapshot().unwrap(),
            snapshot
        );
        assert!(copy_textual_items_to_cube(&[item.clone(), item.clone()], "destination").is_err());
        let mut malformed = snapshot;
        malformed[0]["payload"]["id"] = json!(uuid::Uuid::new_v4().to_string());
        assert!(snapshot_items(&malformed).is_err());
    }
    #[test]
    fn bound_clone_rejects_wrong_runtime_scope_before_import() {
        let config = GeneralMemCubeConfig::parse(
            &json!({"user_id":"alice","cube_id":"source"}),
            &BTreeMap::new(),
        )
        .unwrap();
        let cube = bound(config).unwrap();
        assert!(
            cube.clone_as_with_runtime("alice", "destination", |mut config| {
                config.settings.cube_id = "wrong".into();
                bound(config)
            })
            .err()
            .unwrap()
            .contains("ownership mismatch")
        );
    }
    #[test]
    fn bound_clone_rejects_changed_embedding_space_before_destination_import() {
        let fixture: Value =
            serde_json::from_str(include_str!("../tests/fixtures/memos-general-cube.json"))
                .unwrap();
        let config =
            GeneralMemCubeConfig::parse(&fixture["graph_merges"][0]["existing"], &BTreeMap::new())
                .unwrap();
        let owner = config.settings.user_id.clone();
        let cube = bound(config).unwrap();
        let initial = json!({"nodes":[],"edges":[],"sentinel":"destination untouched"});
        let destination = Arc::new(GraphSnapshot(Mutex::new(initial.clone())));
        let target = destination.clone();
        let result = cube.clone_as_with_runtime_and_ids(
            &owner,
            "destination",
            CloneMemoryIds::Regenerate,
            move |config| {
                let mut value = config.to_value();
                value["text_mem"]["config"]["embedder"]["config"]["model_name_or_path"] =
                    json!("incompatible-embedding-model");
                let config = GeneralMemCubeConfig::parse(&value, &BTreeMap::new())?;
                GeneralMemCube::from_config_with_factory(config, |component| {
                    if component.backend == "uninitialized" {
                        Ok(None)
                    } else {
                        Ok(Some(TextualMemory::Bound(target.clone())))
                    }
                })
            },
        );
        assert!(
            result
                .err()
                .unwrap()
                .contains("embedding configuration mismatch")
        );
        assert_eq!(destination.export_snapshot().unwrap(), initial);
    }
}
