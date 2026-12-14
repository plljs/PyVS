//! Typed local MemOS service facade.
use crate::{CliContext, CliError, memory};
pub use poem_db::MemoryEntry;
use poem_db::sqlite_async::SqliteMemoryStore;
use poem_db::{MemoryAccessContext, MemoryScope, MemoryStore};
use poem_i18n::{t, t_with_params};
use poem_protocol::SessionId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReaderRequest {
    pub key: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReaderResponse {
    pub entries: Vec<MemoryEntry>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatRequest {
    pub prompt: String,
    #[serde(default)]
    pub limit: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatResponse {
    pub prompt: String,
    pub context: Vec<MemoryEntry>,
    pub remote: bool,
}

/// Inputs to the application-owned equivalent of mem_os.core.MOS.search.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MosSearchRequest {
    pub query: String,
    pub install_cube_ids: Option<Vec<String>>,
    pub top_k: Option<i64>,
    pub mode: Option<String>,
    pub internet_search: bool,
    /// Deprecated upstream kwargs flag; TreeMemory accepts and ignores it.
    pub moscube: bool,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MosSearchGroup {
    pub cube_id: String,
    pub memories: Vec<poem_memory::memos::TextualMemoryItem>,
}

/// Upstream core search leaves activation/parametric results empty; their
/// consumption belongs to the dedicated activation/model execution path.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MosSearchResponse {
    pub text_mem: Vec<MosSearchGroup>,
    pub act_mem: Vec<Value>,
    pub para_mem: Vec<Value>,
    pub pref_mem: Vec<MosSearchGroup>,
}
#[derive(Serialize)]
pub struct CubeIngestionResponse {
    pub ids: Vec<String>,
    pub extraction: poem_memory::memos_cube::CubeExtraction,
    pub complete: bool,
}
#[derive(Debug, Serialize)]
pub struct LegacyCubeMigration {
    pub source_cube_id: String,
    pub target_cube_id: String,
    pub source_version: i64,
    pub ids: Vec<String>,
    pub already_present: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedbackRequest {
    pub key: String,
    pub value: String,
    #[serde(default = "default_feedback_source")]
    pub source: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub history: Vec<Value>,
    #[serde(default)]
    pub retrieved_memory_ids: Vec<String>,
    #[serde(default)]
    pub feedback_time: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
}
fn default_feedback_source() -> String {
    "feedback".into()
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskRequest {
    pub id: String,
    pub label: String,
    pub content: String,
    #[serde(default)]
    pub metadata: Value,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskLease {
    pub token: String,
    pub lease_seconds: i64,
}
/// The queue supplies fencing receipts. Redis receipts also carry stream IDs,
/// so callers must return this token unchanged when acknowledging a batch.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TaskClaimBatch {
    pub fencing_token: String,
    pub tasks: Vec<poem_memory::memos_scheduler::ScheduleMessageItem>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskAcknowledgement {
    pub task_id: String,
    pub acknowledged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceRuntimeError {
    Unsupported(&'static str),
    Execution(String),
}
impl std::fmt::Display for ServiceRuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported(op) => write!(
                f,
                "{}",
                t_with_params("cli.memosService.remoteUnsupported", &[("op", *op)])
            ),
            Self::Execution(reason) => write!(
                f,
                "{}",
                t_with_params(
                    "cli.memosService.remoteFailed",
                    &[("reason", reason.as_str())]
                )
            ),
        }
    }
}
impl std::error::Error for ServiceRuntimeError {}
#[derive(Clone)]
pub struct MosFacade {
    context: CliContext,
    session_id: SessionId,
}
impl MosFacade {
    /// Search loaded Cube views with the core MOS Text/Preference contract.
    /// Every selected backend still performs its normal read authorization.
    pub fn search_with_config(
        &self,
        config: &poem_config::memos_os_config::MosConfig,
        request: &MosSearchRequest,
        history: &[Value],
    ) -> Result<MosSearchResponse, CliError> {
        let invalid = |reason: &str| CliError::InvalidInput {
            reason: reason.into(),
        };
        let access = self.access();
        if access.user_id.as_deref() != Some(config.settings.user_id.as_str()) {
            return Err(CliError::PermissionDenied);
        }
        let path = memory::persistent_memory_database_path(&self.context);
        if !path.is_file() {
            return Err(CliError::PermissionDenied);
        }
        let user = config.settings.user_id.clone();
        if !self.run(async move {
            SqliteMemoryStore::new(path)
                .await?
                .validate_memos_user(&access, &user)
                .await
        })? {
            return Err(CliError::PermissionDenied);
        }
        // Python uses `top_k if top_k else config.top_k`.
        let top_k = request
            .top_k
            .filter(|value| *value != 0)
            .unwrap_or(config.settings.top_k);
        if !(0..=10000).contains(&top_k) {
            return Err(invalid(&t("cli.memosService.mosTopKRange")));
        }
        let mode = request.mode.as_deref().unwrap_or("fast");
        if !matches!(mode, "fast" | "fine") {
            return Err(invalid(&t("cli.memosService.mosModeInvalid")));
        }
        if let Some(session) = &request.session_id {
            SessionId::new(session).map_err(|error| CliError::InvalidInput {
                reason: error.to_string(),
            })?;
        }
        let mut loaded = std::collections::BTreeSet::new();
        loaded.extend(
            self.cube_registrations()?
                .into_iter()
                .map(|view| view.cube_id),
        );
        loaded.extend(self.cube_aliases()?.into_iter().map(|view| view.alias));
        // The upstream dictionary only searches currently loaded views and
        // ignores requested names which are absent. Keep explicit order.
        let cubes = match &request.install_cube_ids {
            Some(ids) => {
                let mut seen = std::collections::BTreeSet::new();
                ids.iter()
                    .filter(|id| loaded.contains(*id) && seen.insert((*id).clone()))
                    .cloned()
                    .collect::<Vec<_>>()
            }
            None => loaded.into_iter().collect(),
        };
        let target_session = request
            .session_id
            .as_deref()
            .unwrap_or(self.session_id.as_str());
        let info = serde_json::json!({"user_id":config.settings.user_id,
            "session_id":target_session,"chat_history":history});
        let text_search = poem_memory::memos_cube::SearchContext {
            info: info.as_object().unwrap().clone(),
            search_filter: request
                .session_id
                .as_ref()
                .map(|session| serde_json::json!({"session_id":session})),
            manual_close_internet: Some(!request.internet_search),
            ..Default::default()
        };
        let preference_search = poem_memory::memos_cube::SearchContext {
            // Core preference search uses the instance's consumption session,
            // without applying the textual request's explicit session filter.
            info: serde_json::json!({"user_id":config.settings.user_id,
                "session_id":self.session_id.as_str(),"chat_history":history})
            .as_object()
            .unwrap()
            .clone(),
            ..Default::default()
        };
        let mut result = MosSearchResponse::default();
        for cube in cubes {
            let cube_config = self.configured_cube_config(&cube, false)?;
            let text_enabled = config.settings.enable_textual_memory
                && cube_config.text_mem.backend != "uninitialized";
            let pref_enabled = config.settings.enable_preference_memory
                && cube_config.pref_mem.backend != "uninitialized";
            let (text, preference) = std::thread::scope(|scope| {
                let text = scope.spawn(|| {
                    if !text_enabled {
                        return Ok(None);
                    }
                    self.cube_search_context(
                        &cube,
                        poem_memory::memos_cube::MemoryType::Text,
                        &request.query,
                        top_k as usize,
                        mode,
                        &text_search,
                    )
                    .map(Some)
                });
                let preference = scope.spawn(|| {
                    if !pref_enabled {
                        return Ok(None);
                    }
                    self.cube_search_context(
                        &cube,
                        poem_memory::memos_cube::MemoryType::Preference,
                        &request.query,
                        top_k as usize,
                        "fast",
                        &preference_search,
                    )
                    .map(Some)
                });
                let join = |thread: std::thread::ScopedJoinHandle<
                    '_,
                    Result<Option<Vec<poem_memory::memos::TextualMemoryItem>>, CliError>,
                >| {
                    thread
                        .join()
                        .map_err(|_| invalid(&t("cli.memosService.mosWorkerPanicked")))?
                };
                Ok::<_, CliError>((join(text)?, join(preference)?))
            })?;
            // Check authorization again before exposing either result group.
            self.configured_cube_config(&cube, false)?;
            if let Some(memories) = text {
                result.text_mem.push(MosSearchGroup {
                    cube_id: cube.clone(),
                    memories,
                });
            }
            if let Some(memories) = preference {
                result.pref_mem.push(MosSearchGroup {
                    cube_id: cube,
                    memories,
                });
            }
        }
        Ok(result)
    }

    /// Execute the ordinary textual MOS chat path. History is caller-owned and
    /// is updated only after a successful text completion. Advanced modes must
    /// use their dedicated runners rather than silently losing their effects.
    pub fn chat_with_model(
        &self,
        config: &poem_config::memos_os_config::MosConfig,
        query: &str,
        history: &mut Vec<Value>,
        base_prompt: Option<&str>,
    ) -> Result<String, CliError> {
        if self.access().user_id.as_deref() != Some(config.settings.user_id.as_str()) {
            return Err(CliError::PermissionDenied);
        }
        let path = memory::persistent_memory_database_path(&self.context);
        if !path.is_file() {
            return Err(CliError::PermissionDenied);
        }
        let access = self.access();
        let user = config.settings.user_id.clone();
        if !self.run(async move {
            SqliteMemoryStore::new(path)
                .await?
                .validate_memos_user(&access, &user)
                .await
        })? {
            return Err(CliError::PermissionDenied);
        }
        let invalid = |reason: String| CliError::Config { reason };
        if config.settings.enable_mem_scheduler {
            if !self.context.allow_write {
                return Err(CliError::PermissionDenied);
            }
            let scheduler = config
                .mem_scheduler
                .as_ref()
                .ok_or_else(|| invalid(t("cli.memosService.schedulerConfigRequired")))?;
            crate::memos_redis_scheduler::validate_transport_binding(&self.context, scheduler)?;
        }
        if query.trim().is_empty() || !(0..=10000).contains(&config.settings.top_k) {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosService.chatQueryInvalid"),
            });
        }
        for message in history.iter() {
            if !matches!(message["role"].as_str(), Some("user" | "assistant"))
                || !message["content"].is_string()
            {
                return Err(CliError::InvalidInput {
                    reason: t("cli.memosService.chatHistoryInvalid"),
                });
            }
        }
        if config.settings.pro_mode {
            match crate::memos_pro_runtime::try_response(self, config, query, history, base_prompt)
            {
                Ok(Some((text, scopes))) => {
                    if config.settings.enable_mem_scheduler && scopes.len() == 1 {
                        self.enqueue_cube_chat_events(
                            &scopes,
                            poem_memory::memos_scheduler::ANSWER_TASK_LABEL,
                            &text,
                        )?;
                    }
                    history.push(serde_json::json!({"role":"user","content":query}));
                    history.push(serde_json::json!({"role":"assistant","content":text}));
                    return Ok(text);
                }
                Ok(None) => {}
                Err(error) => tracing::warn!(%error, "{}", t("cli.log.proChatFellBack")),
            }
        }
        let mut memories = Vec::new();
        let search=poem_memory::memos_cube::SearchContext {
            info:serde_json::json!({"user_id":config.settings.user_id,"session_id":self.session_id.as_str(),"chat_history":history}).as_object().unwrap().clone(),
            ..Default::default()
        };
        let mut scopes = std::collections::BTreeSet::new();
        if config.settings.enable_textual_memory || config.settings.enable_mem_scheduler {
            for registration in self.cube_registrations()? {
                scopes.insert(self.resolve_cube_name(&registration.cube_id)?);
            }
            for alias in self.cube_aliases()? {
                scopes.insert(self.resolve_cube_name(&alias.alias)?);
            }
            if config.settings.enable_textual_memory {
                for cube in &scopes {
                    if self.configured_cube_config(cube, false)?.text_mem.backend == "uninitialized"
                    {
                        continue;
                    }
                    if config.settings.enable_mem_scheduler {
                        self.enqueue_cube_chat_events(
                            std::slice::from_ref(cube),
                            poem_memory::memos_scheduler::QUERY_TASK_LABEL,
                            query,
                        )?;
                    }
                    memories.extend(self.cube_search_context(
                        cube,
                        poem_memory::memos_cube::MemoryType::Text,
                        query,
                        config.settings.top_k as usize,
                        "fast",
                        &search,
                    )?);
                }
            }
        }
        let system = poem_memory::memos_chat::system_prompt(
            &memories
                .iter()
                .map(|item| item.memory.as_str())
                .collect::<Vec<_>>(),
            base_prompt,
        )
        .map_err(invalid)?;
        let mut messages = vec![serde_json::json!({"role":"system","content":system})];
        messages.extend(history.iter().cloned());
        messages.push(serde_json::json!({"role":"user","content":query}));
        let model = crate::memos_llm_factory::ModelLlm::from_context(
            &self.context,
            config.chat_model.clone(),
        )
        .map_err(invalid)?;
        // Recheck scopes immediately before transmitting retrieved data.
        for cube in &scopes {
            self.configured_cube_config(cube, false)?;
        }
        let completion = self.generate_chat_completion(config, &model, &Value::Array(messages))?;
        let poem_memory::memos_openai::Completion::Text(text) = completion else {
            return Err(invalid(t("cli.memosService.ordinaryChatTextRequired")));
        };
        if config.settings.enable_mem_scheduler {
            self.enqueue_cube_chat_events(
                &scopes.into_iter().collect::<Vec<_>>(),
                poem_memory::memos_scheduler::ANSWER_TASK_LABEL,
                &text,
            )?;
        }
        history.push(serde_json::json!({"role":"user","content":query}));
        history.push(serde_json::json!({"role":"assistant","content":text}));
        Ok(text)
    }
    /// Reuse the first registered accessible Cube's native activation cache,
    /// matching ordinary Python MOS selection rather than merging all Cubes.
    pub(crate) fn generate_chat_completion(
        &self,
        config: &poem_config::memos_os_config::MosConfig,
        model: &crate::memos_llm_factory::ModelLlm,
        messages: &Value,
    ) -> Result<poem_memory::memos_openai::Completion, CliError> {
        let invalid = |reason| CliError::Config { reason };
        let crate::memos_llm_factory::ModelLlm::HuggingFace(hf) = model else {
            if config.settings.enable_activation_memory {
                tracing::warn!("{}", t("cli.log.mosActivationNativeHfOnly"));
            }
            return model
                .generate_for_operation("memory_answer", messages, &Default::default())
                .map_err(invalid);
        };
        if !config.settings.enable_activation_memory {
            return model
                .generate_for_operation("memory_answer", messages, &Default::default())
                .map_err(invalid);
        }
        let mut cubes = self
            .cube_registrations()?
            .into_iter()
            .map(|registration| registration.cube_id)
            .collect::<Vec<_>>();
        for alias in self.cube_aliases()? {
            if !cubes.contains(&alias.cube_id) {
                cubes.push(alias.cube_id);
            }
        }
        let cache = if let Some(cube) = cubes.first() {
            let cube_config = self.configured_cube_config(cube, false)?;
            if cube_config.act_mem.backend == "kv_cache" {
                let access = self.access();
                let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
                let cube = cube.clone();
                let path = memory::persistent_memory_database_path(&self.context);
                let snapshot = self.run(async move {
                    SqliteMemoryStore::new(path)
                        .await?
                        .activation_cache(&access, &user, &cube)
                        .await
                })?;
                match snapshot {
                    Some((_, payload)) if payload["activation_deleted"] == true => None,
                    Some((_, payload)) => {
                        if payload["cache"]["backend"] != "kv_cache" {
                            return Err(invalid(t("cli.memosService.mosActivationNotNativeKv")));
                        }
                        let cache: poem_memory::memos_hf_cache::Cache = serde_json::from_value(
                            payload["cache"]["memory"].clone(),
                        )
                        .map_err(|error| {
                            invalid(t_with_params(
                                "cli.memosService.mosKvSnapshotInvalid",
                                &[("error", error.to_string().as_str())],
                            ))
                        })?;
                        cache.validate().map_err(invalid)?;
                        if cache.model_identity != hf.model_identity() {
                            return Err(invalid(t("cli.memosService.mosActivationModelMismatch")));
                        }
                        Some(cache)
                    }
                    None => None,
                }
            } else {
                None
            }
        } else {
            None
        };
        let messages = crate::memos_llm_factory::operation_messages(
            hf.model_name(),
            "memory_answer",
            messages,
        )
        .map_err(invalid)?;
        let result = hf
            .generate_with_cache(&messages, cache, &Default::default())
            .map_err(invalid)?;
        Ok(poem_memory::memos_openai::Completion::Text(result.text))
    }
    pub fn cube_activation_get_all(
        &self,
        cube_id: &str,
    ) -> Result<Vec<poem_memory::memos_cube::ActivationItem>, CliError> {
        let cube = self.configured_cube(
            cube_id,
            poem_memory::memos_cube::MemoryType::Activation,
            false,
        )?;
        let caller = self.access().user_id.ok_or(CliError::PermissionDenied)?;
        cube.activation_get_all(&caller)
            .map_err(|reason| CliError::Config { reason })
    }
    /// Return a backend-ready cache for selected activation IDs. Native HF
    /// caches concatenate in request order; vLLM returns the last requested
    /// cached prompt, matching the underlying Python activation memories.
    pub fn cube_activation_cache(
        &self,
        cube_id: &str,
        ids: &[String],
    ) -> Result<Option<Value>, CliError> {
        let cube = self.configured_cube(
            cube_id,
            poem_memory::memos_cube::MemoryType::Activation,
            false,
        )?;
        let caller = self.access().user_id.ok_or(CliError::PermissionDenied)?;
        cube.activation_cache(&caller, ids)
            .map_err(|reason| CliError::Config { reason })
    }
    pub fn cube_activation_extract(
        &self,
        cube_id: &str,
        text: &str,
    ) -> Result<poem_memory::memos_cube::ActivationItem, CliError> {
        use poem_memory::memos_cube::ActivationItem;
        let invalid = |reason| CliError::Config { reason };
        let config = self.configured_cube_config(cube_id, false)?;
        let runtime =
            crate::memos_vllm_runtime::activation_from_config(&self.context, &config.act_mem)
                .map_err(invalid)?;
        let extracted = runtime.extract_activation(text).map_err(invalid)?;
        let item = match config.act_mem.backend.as_str() {
            "kv_cache" => ActivationItem::Native(poem_memory::memos_hf_cache_memory::Item {
                id: uuid::Uuid::new_v4().to_string(),
                memory: serde_json::from_value(extracted["memory"].clone()).map_err(|error| invalid(error.to_string()))?,
                metadata: serde_json::json!({"source_text":text,"extracted_at":chrono::Utc::now().to_rfc3339()}).as_object().unwrap().clone(),
                records: Default::default(),
            }),
            "vllm_kv_cache" => ActivationItem::Vllm(serde_json::from_value(extracted).map_err(|error| invalid(error.to_string()))?),
            _ => return Err(invalid(t("cli.memosService.cubeActivationSourceInvalid"))),
        };
        // Long model work must not allow a revoked grant to publish its result.
        self.configured_cube_config(cube_id, false)?;
        Ok(item)
    }
    pub fn cube_activation_from_textual(
        &self,
        cube_id: &str,
        memory: &poem_memory::memos::TextualMemoryItem,
    ) -> Result<poem_memory::memos_cube::ActivationItem, CliError> {
        let metadata = memory
            .metadata
            .as_object()
            .ok_or_else(|| CliError::InvalidInput {
                reason: t("cli.memosService.textualMetadataNotObject"),
            })?
            .clone();
        let mut item = self.cube_activation_extract(cube_id, &memory.memory)?;
        match &mut item {
            poem_memory::memos_cube::ActivationItem::Native(item) => item.metadata = metadata,
            poem_memory::memos_cube::ActivationItem::Vllm(item) => item.metadata = metadata,
        }
        Ok(item)
    }
    pub fn cube_activation_ingest(&self, cube_id: &str, text: &str) -> Result<String, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        self.configured_cube_config(cube_id, true)?;
        let item = self.cube_activation_extract(cube_id, text)?;
        let id = match &item {
            poem_memory::memos_cube::ActivationItem::Native(item) => item.id.clone(),
            poem_memory::memos_cube::ActivationItem::Vllm(item) => item.id.clone(),
        };
        self.cube_activation_add(cube_id, vec![item])?;
        Ok(id)
    }
    pub fn cube_activation_add(
        &self,
        cube_id: &str,
        items: Vec<poem_memory::memos_cube::ActivationItem>,
    ) -> Result<(), CliError> {
        self.change_activation(cube_id, move |cube, caller| {
            cube.activation_add(caller, items)
        })
    }
    pub fn cube_activation_delete(&self, cube_id: &str, ids: &[String]) -> Result<(), CliError> {
        self.change_activation(cube_id, |cube, caller| cube.activation_delete(caller, ids))
    }
    pub fn cube_activation_delete_all(&self, cube_id: &str) -> Result<(), CliError> {
        self.change_activation(cube_id, |cube, caller| cube.activation_delete_all(caller))
    }
    pub fn cube_activation_import(&self, cube_id: &str, snapshot: &Value) -> Result<(), CliError> {
        self.change_activation(cube_id, |cube, caller| {
            cube.activation_import(caller, snapshot)
        })
    }
    fn change_activation(
        &self,
        cube_id: &str,
        change: impl FnOnce(&mut poem_memory::memos_cube::GeneralMemCube, &str) -> Result<(), String>,
    ) -> Result<(), CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let cube_id = self.resolve_cube_name(cube_id)?;
        self.configured_cube_config(&cube_id, true)?;
        let access = self.access();
        let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
        let path = memory::persistent_memory_database_path(&self.context);
        let expected = {
            let (access, user, path, cube) =
                (access.clone(), user.clone(), path.clone(), cube_id.clone());
            self.run(async move {
                Ok(SqliteMemoryStore::new(path)
                    .await?
                    .activation_cache(&access, &user, &cube)
                    .await?
                    .map_or(0, |(version, _)| version))
            })?
        };
        let mut cube = self.configured_cube(
            &cube_id,
            poem_memory::memos_cube::MemoryType::Activation,
            true,
        )?;
        change(&mut cube, &user).map_err(|reason| CliError::Config { reason })?;
        let items = cube
            .activation_get_all(&user)
            .map_err(|reason| CliError::Config { reason })?;
        let mut payload = if let Some(first) = items.first() {
            use poem_memory::memos_cube::ActivationItem;
            let (cache, records) = match first {
                ActivationItem::Native(item) => (
                    serde_json::json!({"backend":"kv_cache","memory":item.memory}),
                    &item.records,
                ),
                ActivationItem::Vllm(item) => (
                    serde_json::to_value(item).map_err(|error| CliError::Config {
                        reason: error.to_string(),
                    })?,
                    &item.records,
                ),
            };
            serde_json::json!({"cache":cache,"text_memories":records.text_memories,
                "composed_text_memory":records.composed_text_memory,
                "timestamp":records.timestamp})
        } else {
            serde_json::json!({"activation_deleted":true,"cache":null,"text_memories":[],"composed_text_memory":"","timestamp":chrono::Utc::now().to_rfc3339()})
        };
        payload["cube_items"] = serde_json::to_value(items).map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?;
        self.run(async move {
            SqliteMemoryStore::new(path)
                .await?
                .replace_activation_cache_with_event(
                    &access, &user, &cube_id, expected, &payload, None,
                )
                .await?;
            Ok(())
        })
    }
    fn enqueue_cube_chat_events(
        &self,
        cubes: &[String],
        label: &str,
        content: &str,
    ) -> Result<(), CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let access = self.access();
        let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
        let mut payloads = Vec::with_capacity(cubes.len());
        for cube in cubes {
            self.configured_cube_config(cube, false)?;
            let id = uuid::Uuid::new_v4().to_string();
            let message: poem_memory::memos_scheduler::ScheduleMessageItem =
                serde_json::from_value(serde_json::json!({
                    "item_id":id,"task_id":id,"user_id":user,"mem_cube_id":cube,
                    "session_id":self.session_id.as_str(),"label":label,"content":content
                }))
                .map_err(|error| CliError::InvalidInput {
                    reason: error.to_string(),
                })?;
            message
                .validate()
                .map_err(|reason| CliError::InvalidInput { reason })?;
            payloads.push(serde_json::to_value(message).map_err(|error| {
                CliError::InvalidInput {
                    reason: error.to_string(),
                }
            })?);
        }
        if payloads.is_empty() {
            return Ok(());
        }
        if crate::memos_redis_scheduler::runtime_config(&self.context)?.is_some() {
            // Cross-Cube publication is per-stream durable, not one transaction.
            for payload in payloads {
                let message: poem_memory::memos_scheduler::ScheduleMessageItem =
                    serde_json::from_value(payload).map_err(|error| CliError::InvalidInput {
                        reason: error.to_string(),
                    })?;
                crate::memos_scheduler_runtime::DurableSchedulerQueue::for_cube(
                    self.context.clone(),
                    self.session_id.clone(),
                    message.mem_cube_id.clone(),
                )?
                .enqueue(&message)?;
            }
            return Ok(());
        }
        let path = memory::persistent_memory_database_path(&self.context);
        self.run(async move {
            SqliteMemoryStore::new(path)
                .await?
                .enqueue_scheduler_tasks(&access, &payloads)
                .await
        })
    }
    /// Consume answer events through the native handler, durable logs and leases.
    pub fn cube_dispatch_queries(
        &self,
        cube: &str,
        lease_seconds: i64,
        limit: usize,
    ) -> Result<Vec<crate::memos_scheduler_runtime::DurableDispatchOutcome>, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let cube = self.resolve_cube_name(cube)?;
        self.configured_cube_config(&cube, false)?;
        crate::memos_scheduler_runtime::dispatch_cube_queries(
            &self.context,
            &self.session_id,
            &cube,
            lease_seconds,
            limit,
        )
    }
    pub fn cube_dispatch_updates(
        &self,
        cube: &str,
        settings: &poem_config::memory_scheduler::MemorySchedulerSettings,
        provider: std::sync::Arc<dyn poem_memory::SideQueryProvider>,
        lease_seconds: i64,
        limit: usize,
    ) -> Result<Vec<crate::memos_scheduler_runtime::DurableDispatchOutcome>, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        if !settings.enabled
            || settings
                .activation_config()
                .map_err(|reason| CliError::Config { reason })?
                .is_some()
        {
            return Err(CliError::Config {
                reason: t("cli.memosService.cubeUpdateRequiresScheduler"),
            });
        }
        let cube = self.resolve_cube_name(cube)?;
        self.configured_cube_config(&cube, false)?;
        let handler = crate::memos_cube_update_runtime::routed_handler(
            self.clone(),
            cube.clone(),
            settings.clone(),
            provider,
        );
        let mut handlers = std::collections::BTreeMap::<
            String,
            std::sync::Arc<dyn poem_memory::memos_dispatcher::MessageHandler>,
        >::new();
        handlers.insert("mem_update".into(), handler);
        crate::memos_scheduler_runtime::DurableSchedulerQueue::for_cube(
            self.context.clone(),
            self.session_id.clone(),
            cube,
        )?
        .dispatch_registered(lease_seconds, limit, &handlers)
    }
    pub fn cube_dispatch_answers(
        &self,
        cube: &str,
        lease_seconds: i64,
        limit: usize,
    ) -> Result<Vec<crate::memos_scheduler_runtime::DurableDispatchOutcome>, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let cube = self.resolve_cube_name(cube)?;
        self.configured_cube_config(&cube, false)?;
        crate::memos_scheduler_runtime::dispatch_cube_answers(
            &self.context,
            &self.session_id,
            &cube,
            lease_seconds,
            limit,
        )
    }
    /// Claim a particular registered Cube without rewriting the workspace identity.
    pub fn cube_claim_tasks(
        &self,
        cube: &str,
        lease: TaskLease,
        limit: usize,
    ) -> Result<Vec<Value>, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        if crate::memos_redis_scheduler::runtime_config(&self.context)?.is_some() {
            return Err(CliError::Config {
                reason: t("cli.memosService.cubeClaimsRequireSqlite"),
            });
        }
        let cube = self.resolve_cube_name(cube)?;
        self.configured_cube_config(&cube, false)?;
        let access = self.access();
        let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
        let path = memory::persistent_memory_database_path(&self.context);
        self.run(async move {
            SqliteMemoryStore::new(path)
                .await?
                .claim_scheduler_tasks(
                    &access,
                    &user,
                    &cube,
                    &lease.token,
                    chrono::Utc::now().timestamp(),
                    lease.lease_seconds,
                    limit,
                )
                .await
        })
    }
    pub fn cube_acknowledge_tasks(
        &self,
        cube: &str,
        ids: &[String],
        token: &str,
    ) -> Result<bool, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        if crate::memos_redis_scheduler::runtime_config(&self.context)?.is_some() {
            return Err(CliError::Config {
                reason: t("cli.memosService.cubeAcksRequireSqlite"),
            });
        }
        let cube = self.resolve_cube_name(cube)?;
        self.configured_cube_config(&cube, false)?;
        let access = self.access();
        let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
        let ids = ids.to_vec();
        let token = token.to_owned();
        let path = memory::persistent_memory_database_path(&self.context);
        self.run(async move {
            SqliteMemoryStore::new(path)
                .await?
                .acknowledge_scheduler_tasks(
                    &access,
                    &user,
                    &cube,
                    &ids,
                    &token,
                    chrono::Utc::now().timestamp(),
                )
                .await
        })
    }
    /// Resolve a registered name to a scheduler API bound to its canonical Cube.
    pub fn cube_scheduler(
        &self,
        cube: &str,
    ) -> Result<crate::memos_scheduler_api::SchedulerApi, CliError> {
        let cube = self.resolve_cube_name(cube)?;
        crate::memos_scheduler_api::SchedulerApi::for_cube(
            self.context.clone(),
            self.session_id.clone(),
            cube,
        )
    }
    /// Claim canonical Cube work with the actual configured transport receipt.
    pub fn cube_claim_task_batch(
        &self,
        cube: &str,
        lease_seconds: i64,
        limit: usize,
    ) -> Result<TaskClaimBatch, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let cube = self.resolve_cube_name(cube)?;
        let claimed = if let Some(claimed) = crate::memos_redis_scheduler::runtime_claim_for_cube(
            &self.context,
            &self.session_id,
            Some(&cube),
            None,
            lease_seconds,
            limit,
        )? {
            claimed
        } else {
            crate::memos_scheduler_runtime::DurableSchedulerQueue::for_cube(
                self.context.clone(),
                self.session_id.clone(),
                cube,
            )?
            .claim(lease_seconds, limit)?
        };
        Ok(TaskClaimBatch {
            fencing_token: claimed.token,
            tasks: claimed.messages,
        })
    }
    /// Report each settlement independently; Redis streams are not one transaction.
    pub fn cube_acknowledge_task_batch(
        &self,
        cube: &str,
        ids: &[String],
        token: &str,
    ) -> Result<Vec<TaskAcknowledgement>, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        if ids.is_empty()
            || ids.len() > 1000
            || ids.iter().any(|id| id.trim().is_empty())
            || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len()
        {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosService.invalidAckIds"),
            });
        }
        let cube = self.resolve_cube_name(cube)?;
        let redis = crate::memos_redis_scheduler::runtime_config(&self.context)?.is_some();
        let sqlite = if redis {
            None
        } else {
            Some(
                crate::memos_scheduler_runtime::DurableSchedulerQueue::for_cube(
                    self.context.clone(),
                    self.session_id.clone(),
                    cube.clone(),
                )?,
            )
        };
        Ok(ids
            .iter()
            .map(|id| {
                let result = match &sqlite {
                    Some(queue) => queue.acknowledge(id, token),
                    None => crate::memos_redis_scheduler::runtime_acknowledge_for_cube(
                        &self.context,
                        &self.session_id,
                        Some(&cube),
                        id,
                        token,
                    )
                    .and_then(|value| {
                        value.ok_or_else(|| CliError::Config {
                            reason: t("cli.memosService.redisTransportChangedDuringAck"),
                        })
                    }),
                };
                match result {
                    Ok(acknowledged) => TaskAcknowledgement {
                        task_id: id.clone(),
                        acknowledged,
                        error: None,
                    },
                    Err(error) => TaskAcknowledgement {
                        task_id: id.clone(),
                        acknowledged: false,
                        error: Some(error.to_string()),
                    },
                }
            })
            .collect())
    }
    /// Bind a generated default Cube to this execution context and register its
    /// durable loaded view. This does not initialize remote collections or start
    /// a scheduler. Retain the returned facade for subsequent Cube operations.
    pub fn with_default_cube_registration(
        &self,
        request: &poem_config::memos_defaults::DefaultConfigRequest,
        environment: &std::collections::BTreeMap<String, String>,
        qdrant_url: Option<&str>,
    ) -> Result<(Self, poem_config::memos_os_config::MosConfig), CliError> {
        if !self.context.allow_write
            || self.access().user_id.as_deref() != Some(request.user_id.as_str())
        {
            return Err(CliError::PermissionDenied);
        }
        let (mos, cube) = request
            .runtime_configs(&self.context.workspace_root, environment)
            .map_err(|reason| CliError::Config { reason })?;
        let id = cube.settings.cube_id.clone();
        let mut value = cube.to_value();
        if cube.text_mem.backend == "general_text" {
            let url = qdrant_url.ok_or_else(|| CliError::Config {
                reason: t("cli.memosService.defaultCubeQdrantUrlRequired"),
            })?;
            let vector = &mut value["text_mem"]["config"]["vector_db"]["config"];
            vector["path"] = Value::Null;
            vector["url"] = Value::String(url.into());
        } else if qdrant_url.is_some() {
            return Err(CliError::Config {
                reason: t("cli.memosService.qdrantOverrideRequiresGeneralText"),
            });
        }
        let mut execution = self.clone();
        let cubes = execution
            .context
            .runtime_config
            .project
            .legacy_extra
            .entry("memoryCubes".into())
            .or_insert_with(|| serde_json::json!({}));
        let cubes = cubes.as_object_mut().ok_or_else(|| CliError::Config {
            reason: t("cli.memosService.memoryCubesNotObject"),
        })?;
        if cubes.get(&id).is_some_and(|existing| existing != &value) {
            return Err(CliError::Config {
                reason: t("cli.memosService.defaultCubeConflictsOperator"),
            });
        }
        cubes.insert(id.clone(), value);
        execution.cube_register(&id, poem_memory::memos_cube::MemoryType::Text, None)?;
        Ok((execution, mos))
    }
    /// Explicitly recover a legacy general_text snapshot that older versions
    /// incorrectly installed as local naive memory. Source bytes stay intact.
    pub fn cube_migrate_legacy_local(
        &self,
        source_cube: &str,
        target_name: &str,
    ) -> Result<LegacyCubeMigration, CliError> {
        use sha2::{Digest, Sha256};
        let invalid = |reason| CliError::Config { reason };
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let target = self.configured_cube_config(target_name, true)?;
        let owner = self.access().user_id.ok_or(CliError::PermissionDenied)?;
        if target.settings.user_id != owner || target.text_mem.backend != "general_text" {
            return Err(invalid(t("cli.memosService.migrationTargetInvalid")));
        }
        let path = memory::persistent_memory_database_path(&self.context);
        let access = self.access();
        let source_id = source_cube.to_owned();
        let read_path = path.clone();
        let read_access = access.clone();
        let read_id = source_id.clone();
        let source = self
            .run(async move {
                SqliteMemoryStore::new(read_path)
                    .await?
                    .local_memos_cube(&read_access, &read_id)
                    .await
            })?
            .ok_or_else(|| invalid(t("cli.memosService.legacySourceUnavailable")))?;
        if source.config["text_mem"]["backend"] != "general_text"
            || source.config["user_id"] != owner
            || source.config["cube_id"] != source_cube
        {
            return Err(invalid(t("cli.memosService.migrationOwnerRequired")));
        }
        let raw = source
            .snapshot
            .as_array()
            .ok_or_else(|| invalid(t("cli.memosService.legacySnapshotNotArray")))?;
        let mut items = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for value in raw {
            let mut item =
                poem_memory::memos::TextualMemoryItem::from_dict_checked(value).map_err(invalid)?;
            if !seen.insert(item.id.clone()) {
                return Err(invalid(t("cli.memosService.legacyDuplicateId")));
            }
            for (key, expected) in [("user_id", owner.as_str()), ("mem_cube_id", source_cube)] {
                if item
                    .metadata
                    .get(key)
                    .is_some_and(|v| !v.is_null() && v.as_str() != Some(expected))
                {
                    return Err(invalid(t("cli.memosService.legacyOwnerMismatch")));
                }
                item.metadata[key] = serde_json::json!(expected);
            }
            items.push(item);
        }
        let proposed =
            poem_memory::memos_cube::copy_textual_items_to_cube(&items, &target.settings.cube_id)
                .map_err(invalid)?;
        let proposed =
            serde_json::to_value(proposed).map_err(|error| invalid(error.to_string()))?;
        let target_id = target.settings.cube_id.clone();
        let plan_target = target_id.clone();
        let version = source.version;
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(target.to_value().to_string().as_bytes())
        );
        let plan = self.run(async move {
            SqliteMemoryStore::new(path)
                .await?
                .prepare_legacy_local_migration(
                    &access,
                    &source_id,
                    &plan_target,
                    &source,
                    &fingerprint,
                    &proposed,
                )
                .await
        })?;
        let items = serde_json::from_value(plan).map_err(|error| invalid(error.to_string()))?;
        let backend = crate::memos_general_cube_runtime::GeneralBackend::new(
            &self.context,
            &target.text_mem,
            &owner,
            &target_id,
        )
        .map_err(invalid)?;
        let (ids, already_present) = backend.copy_missing_items(items).map_err(invalid)?;
        Ok(LegacyCubeMigration {
            source_cube_id: source_cube.into(),
            target_cube_id: target_id,
            source_version: version,
            ids,
            already_present,
        })
    }
    /// Install a new local textual Cube, atomically publishing its registry,
    /// content and loaded view. Remote endpoints require operator configuration.
    pub fn cube_install_from_dir(&self, directory: &std::path::Path) -> Result<String, CliError> {
        self.install_local_cube_directory(directory, None, None)
    }
    /// Upstream path registration defaults to the supplied path as loaded name.
    pub fn cube_install_from_dir_as(
        &self,
        directory: &std::path::Path,
        alias: Option<&str>,
    ) -> Result<String, CliError> {
        let alias = alias
            .map(str::to_owned)
            .unwrap_or_else(|| directory.to_string_lossy().into_owned());
        self.install_local_cube_directory(directory, None, Some(alias))
    }
    /// Download and durably install a new local textual Cube. The checkout is
    /// staging only; registry provenance retains the repository URL instead.
    pub fn cube_install_from_repo(
        &self,
        repository: &str,
        base_url: Option<&str>,
    ) -> Result<String, CliError> {
        self.install_repository(repository, base_url, None)
    }
    pub fn cube_install_from_repo_as(
        &self,
        repository: &str,
        base_url: Option<&str>,
        alias: Option<&str>,
    ) -> Result<String, CliError> {
        self.install_repository(
            repository,
            base_url,
            Some(alias.unwrap_or(repository).to_owned()),
        )
    }
    fn install_repository(
        &self,
        repository: &str,
        base_url: Option<&str>,
        alias: Option<String>,
    ) -> Result<String, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let access = self.access();
        let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
        let path = memory::persistent_memory_database_path(&self.context);
        if !path.is_file() {
            return Err(CliError::PermissionDenied);
        }
        let allowed = self.run(async move {
            let store = SqliteMemoryStore::new(path).await?;
            Ok(store
                .memos_user(&access, &user)
                .await?
                .is_some_and(|user| user.is_active && user.role != "GUEST"))
        })?;
        if !allowed {
            return Err(CliError::PermissionDenied);
        }
        let base = base_url.unwrap_or("https://huggingface.co/datasets");
        let source = crate::memos_cube_repository::repository_url(repository, base)
            .map_err(|reason| CliError::Config { reason })?
            .to_string();
        let directory = crate::memos_cube_repository::download(&self.context, repository, base)
            .map_err(|reason| CliError::Config { reason })?;
        let installed = self.install_local_cube_directory(
            &directory.path().join("repository"),
            Some(source),
            alias,
        );
        let cleaned = crate::memos_cube_repository::cleanup_staging(directory);
        match (installed, cleaned) {
            (Ok(id), Ok(())) => Ok(id),
            (Err(error), Ok(())) => Err(error),
            (Ok(id), Err(reason)) => Err(CliError::Config {
                reason: t_with_params(
                    "cli.memosService.installCompletedWithCleanupError",
                    &[("id", id.as_str()), ("reason", reason.as_str())],
                ),
            }),
            (Err(error), Err(cleanup)) => Err(CliError::Config {
                reason: t_with_params(
                    "cli.memosService.installFailed",
                    &[
                        ("error", error.to_string().as_str()),
                        ("cleanup", cleanup.as_str()),
                    ],
                ),
            }),
        }
    }
    fn install_local_cube_directory(
        &self,
        directory: &std::path::Path,
        source: Option<String>,
        alias: Option<String>,
    ) -> Result<String, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let caller = self.access().user_id.ok_or(CliError::PermissionDenied)?;
        let directory = self.cube_directory(directory, false)?;
        let cube = poem_memory::memos_cube::GeneralMemCube::init_from_config_file_with_runtime(
            &directory,
            "config.json",
            None,
            None,
            &std::env::vars().collect(),
            |config| {
                if config.settings.user_id != caller {
                    return Err(t("cli.memosService.installOwnerOnly"));
                }
                if config.text_mem.backend != "naive_text"
                    || [&config.act_mem, &config.para_mem, &config.pref_mem]
                        .iter()
                        .any(|slot| slot.backend != "uninitialized")
                {
                    return Err(t("cli.memosService.installDirectoryRequiresTextual"));
                }
                poem_memory::memos_cube::GeneralMemCube::from_config(config)
            },
        )
        .map_err(|reason| CliError::Config { reason })?;
        let id = cube.config().settings.cube_id.clone();
        if self.operator_cube(&id).is_some() {
            return Err(CliError::Config {
                reason: t("cli.memosService.localInstallShadowsOperator"),
            });
        }
        if alias
            .as_deref()
            .is_some_and(|alias| self.operator_cube(alias).is_some())
        {
            return Err(CliError::Config {
                reason: t("cli.memosService.installNameShadowsOperator"),
            });
        }
        let snapshot = cube
            .export_of(&caller, poem_memory::memos_cube::MemoryType::Text)
            .map_err(|reason| CliError::Config { reason })?;
        let config = cube.config().to_value();
        let access = self.access();
        let path = memory::persistent_memory_database_path(&self.context);
        let source = source.unwrap_or_else(|| directory.to_string_lossy().into_owned());
        let registered_name = alias.clone().unwrap_or_else(|| id.clone());
        self.run(async move {
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let store = SqliteMemoryStore::new(path).await?;
            store
                .install_local_memos_cube_as(&access, &config, &snapshot, &source, alias.as_deref())
                .await
        })?;
        Ok(registered_name)
    }
    fn operator_cube(&self, cube: &str) -> Option<&Value> {
        self.context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryCubes")
            .and_then(Value::as_object)
            .and_then(|cubes| cubes.get(cube))
    }
    fn installed_local_config(&self, cube: &str) -> Result<Option<Value>, CliError> {
        let path = memory::persistent_memory_database_path(&self.context);
        if !path.is_file() {
            return Ok(None);
        }
        let access = self.access();
        let cube = cube.to_owned();
        self.run(async move {
            let store = SqliteMemoryStore::new(path).await?;
            let installed = store.local_memos_cube(&access, &cube).await?;
            if installed
                .as_ref()
                .is_some_and(|installed| installed.config["text_mem"]["backend"] != "naive_text")
            {
                return Err(poem_db::DatabaseError::InvalidInput(t(
                    "cli.memosService.legacyNonNaiveRequiresMigration",
                )));
            }
            Ok(installed.map(|installed| installed.config))
        })
    }
    /// Open an immutable local snapshot using the operator's Cube config.
    /// Disk configuration supplies identity/schema only, never runtime endpoints.
    pub fn cube_open_local_snapshot(
        &self,
        cube_id: &str,
        directory: &std::path::Path,
        memory_types: Option<&[poem_memory::memos_cube::MemoryType]>,
    ) -> Result<poem_memory::memos_cube::GeneralMemCube, CliError> {
        let config = self.configured_cube_config(cube_id, false)?;
        if [&config.text_mem, &config.pref_mem]
            .iter()
            .any(|slot| !matches!(slot.backend.as_str(), "uninitialized" | "naive_text"))
        {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosService.localSnapshotRequiresTextual"),
            });
        }
        let caller = self.access().user_id.ok_or(CliError::PermissionDenied)?;
        let directory = self.cube_directory(directory, false)?;
        let mut execution = self.context.clone();
        execution
            .config
            .insert("currentSessionId".into(), self.session_id.as_str().into());
        let mut cube = crate::memos_cube_runtime::from_config(&execution, config)
            .map_err(|reason| CliError::Config { reason })?;
        cube.protect_local_reads(&caller)
            .map_err(|reason| CliError::Config { reason })?;
        cube.load_readonly(&caller, &directory, memory_types)
            .map_err(|reason| CliError::Config { reason })?;
        Ok(cube)
    }
    /// Fetch an upstream git repository and import its snapshot data into this
    /// operator-configured Cube. Downloaded endpoints never replace the runtime.
    pub fn cube_load_from_repo(
        &self,
        cube_id: &str,
        repository: &str,
        base_url: Option<&str>,
        memory_types: Option<&[poem_memory::memos_cube::MemoryType]>,
    ) -> Result<(), CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let mut cube = self.configured_snapshot_cube(cube_id)?;
        let directory = crate::memos_cube_repository::download(
            &self.context,
            repository,
            base_url.unwrap_or("https://huggingface.co/datasets"),
        )
        .map_err(|reason| CliError::Config { reason })?;
        let imported = cube
            .load(&directory.path().join("repository"), memory_types)
            .and_then(|_| {
                self.commit_loaded_activation(&cube, memory_types)
                    .map_err(|error| error.to_string())
            });
        let cleaned = crate::memos_cube_repository::cleanup_staging(directory);
        match (imported, cleaned) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(reason), Ok(())) => Err(CliError::Config { reason }),
            (Ok(()), Err(reason)) => Err(CliError::Config {
                reason: t_with_params(
                    "cli.memosService.importCompletedWithCleanupError",
                    &[("reason", reason.as_str())],
                ),
            }),
            (Err(error), Err(cleanup)) => Err(CliError::Config {
                reason: t_with_params(
                    "cli.memosService.importFailed",
                    &[("error", error.as_str()), ("cleanup", cleanup.as_str())],
                ),
            }),
        }
    }
    fn configured_snapshot_cube(
        &self,
        cube_id: &str,
    ) -> Result<poem_memory::memos_cube::GeneralMemCube, CliError> {
        let config = self.configured_cube_config(cube_id, true)?;
        let slot = if config.text_mem.backend != "uninitialized" {
            poem_memory::memos_cube::MemoryType::Text
        } else if config.pref_mem.backend != "uninitialized" {
            poem_memory::memos_cube::MemoryType::Preference
        } else if config.act_mem.backend != "uninitialized" {
            poem_memory::memos_cube::MemoryType::Activation
        } else {
            return Err(CliError::Config {
                reason: t("cli.memosService.cubeSnapshotSlotMissing"),
            });
        };
        self.configured_cube(cube_id, slot, true)
    }
    fn commit_loaded_activation(
        &self,
        cube: &poem_memory::memos_cube::GeneralMemCube,
        memory_types: Option<&[poem_memory::memos_cube::MemoryType]>,
    ) -> Result<(), CliError> {
        use poem_memory::memos_cube::MemoryType;
        if cube.config().act_mem.backend == "uninitialized"
            || memory_types.is_some_and(|types| !types.contains(&MemoryType::Activation))
        {
            return Ok(());
        }
        let caller = self.access().user_id.ok_or(CliError::PermissionDenied)?;
        let snapshot = cube
            .export_of(&caller, MemoryType::Activation)
            .map_err(|reason| CliError::Config { reason })?;
        self.cube_activation_import(&cube.config().settings.cube_id, &snapshot)
    }
    fn cube_directory(
        &self,
        directory: &std::path::Path,
        write: bool,
    ) -> Result<std::path::PathBuf, CliError> {
        let directory = if directory.is_absolute() {
            directory.to_path_buf()
        } else {
            self.context.workspace_root.join(directory)
        };
        let guard = poem_permission::PathGuard::new([self.context.workspace_root.clone()])
            .map_err(|error| CliError::Config {
                reason: error.to_string(),
            })?;
        let guarded = if write {
            guard.guard_resolve_for_write(&directory)
        } else {
            guard.guard_resolve(&directory)
        }
        .map_err(|error| CliError::InvalidInput {
            reason: error.to_string(),
        })?;
        Ok(guarded.normalized)
    }
    /// Export a complete snapshot under the workspace. Filesystem publication
    /// and remote reads use the same owner-scoped runtime as normal operations.
    pub fn cube_dump_to_dir(
        &self,
        cube_id: &str,
        directory: &std::path::Path,
        memory_types: Option<&[poem_memory::memos_cube::MemoryType]>,
    ) -> Result<(), CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let directory = self.cube_directory(directory, true)?;
        let cube = self.configured_snapshot_cube(cube_id)?;
        cube.dump(&directory, memory_types)
            .map_err(|reason| CliError::Config { reason })
    }
    /// Import snapshot data into the trusted configured runtime. Snapshot
    /// configuration is never used to select model or database endpoints.
    pub fn cube_load_from_dir(
        &self,
        cube_id: &str,
        directory: &std::path::Path,
        memory_types: Option<&[poem_memory::memos_cube::MemoryType]>,
    ) -> Result<(), CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let directory = self.cube_directory(directory, false)?;
        let mut cube = self.configured_snapshot_cube(cube_id)?;
        cube.load(&directory, memory_types)
            .map_err(|reason| CliError::Config { reason })?;
        self.commit_loaded_activation(&cube, memory_types)
    }
    /// Register an operator-configured persistent slot in the caller's durable
    /// loaded view. A missing Cube may be created by its configured owner;
    /// registration never grants shared access or adopts another owner's Cube.
    pub fn cube_register(
        &self,
        cube_id: &str,
        memory_type: poem_memory::memos_cube::MemoryType,
        source: Option<&str>,
    ) -> Result<(), CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let configuration = self.configured_cube_config(cube_id, false)?;
        if configuration.text_mem.backend == "naive_text"
            && [
                &configuration.pref_mem,
                &configuration.act_mem,
                &configuration.para_mem,
            ]
            .iter()
            .all(|slot| slot.backend == "uninitialized")
        {
            // A freshly configured local Cube needs durable backing before
            // its loaded view can be opened. Reopening preserves all data.
            let access = self.access();
            let path = memory::persistent_memory_database_path(&self.context);
            let config = configuration.to_value();
            let canonical = configuration.settings.cube_id.clone();
            let source = source.unwrap_or(&canonical).to_owned();
            self.run(async move {
                let store = SqliteMemoryStore::new(path).await?;
                if let Some(existing) = store.local_memos_cube(&access, &canonical).await? {
                    if existing.config != config {
                        return Err(poem_db::DatabaseError::InvalidInput(t(
                            "cli.memosService.configuredLocalConflicts",
                        )));
                    }
                } else {
                    if access.user_id.as_deref() != config["user_id"].as_str()
                        || source != canonical
                    {
                        return Err(poem_db::DatabaseError::InvalidInput(t(
                            "cli.memosService.newLocalRequiresOwnerSource",
                        )));
                    }
                    store
                        .install_local_memos_cube(
                            &access,
                            &config,
                            &serde_json::json!([]),
                            &canonical,
                        )
                        .await?;
                }
                Ok(())
            })?;
        }
        let cube = self.configured_cube(cube_id, memory_type, false)?;
        let owner = cube.config().settings.user_id.clone();
        let canonical = cube.config().settings.cube_id.clone();
        let cube_id = canonical.as_str();
        let access = self.access();
        let path = memory::persistent_memory_database_path(&self.context);
        let cube_id = cube_id.to_owned();
        let source = source.unwrap_or(&cube_id).to_owned();
        self.run(async move {
            let store = SqliteMemoryStore::new(path).await?;
            if !store.memos_cube_is_registered(&access, &cube_id).await? {
                if access.user_id.as_deref() != Some(owner.as_str()) || source != cube_id {
                    return Err(poem_db::DatabaseError::InvalidInput(t(
                        "cli.memosService.newCubeRequiresOwnerSource",
                    )));
                }
                return store
                    .create_and_register_owned_memos_cube(&access, &cube_id)
                    .await;
            }
            let record = store.memos_cube(&access, &cube_id).await?.ok_or_else(|| {
                poem_db::DatabaseError::InvalidInput(t(
                    "cli.memosService.registeredCubeUnavailable",
                ))
            })?;
            if record.owner_id != owner {
                return Err(poem_db::DatabaseError::InvalidInput(t(
                    "cli.memosService.registeredCubeOwnerMismatch",
                )));
            }
            store
                .register_memos_cube_view(&access, &cube_id, &source)
                .await
        })
    }
    pub fn cube_registrations(
        &self,
    ) -> Result<Vec<poem_db::memos_cube_registration::CubeRegistration>, CliError> {
        let access = self.access();
        let path = memory::persistent_memory_database_path(&self.context);
        if !path.is_file() {
            return Ok(Vec::new());
        }
        self.run(async move {
            SqliteMemoryStore::new(path)
                .await?
                .registered_memos_cube_views(&access)
                .await
        })
    }
    /// Register a trusted/installed Cube under a per-user MOS name. Object
    /// registration defaults to upstream's cube_<user> convention.
    pub fn cube_register_as(
        &self,
        cube_id: &str,
        alias: Option<&str>,
        memory_type: poem_memory::memos_cube::MemoryType,
    ) -> Result<String, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let user = self.access().user_id.ok_or(CliError::PermissionDenied)?;
        let alias = alias
            .map(str::to_owned)
            .unwrap_or_else(|| format!("cube_{user}"));
        let cube = self.configured_cube(cube_id, memory_type, false)?;
        let canonical = cube.config().settings.cube_id.clone();
        if alias == canonical {
            self.cube_register(&canonical, memory_type, None)?;
            return Ok(alias);
        }
        let owner = cube.config().settings.user_id.clone();
        if self.operator_cube(&alias).is_some() {
            return Err(CliError::Config {
                reason: t("cli.memosService.aliasConflictsOperator"),
            });
        }
        let access = self.access();
        let path = memory::persistent_memory_database_path(&self.context);
        let loaded_alias = alias.clone();
        self.run(async move {
            let store = SqliteMemoryStore::new(path).await?;
            if !store.memos_cube_is_registered(&access, &canonical).await? {
                if access.user_id.as_deref() != Some(owner.as_str()) {
                    return Err(poem_db::DatabaseError::InvalidInput(t(
                        "cli.memosService.aliasOwnerOnly",
                    )));
                }
                return store
                    .create_and_register_owned_memos_cube_as(
                        &access,
                        &canonical,
                        Some(&loaded_alias),
                    )
                    .await;
            }
            store
                .register_memos_cube_alias(&access, &canonical, &loaded_alias)
                .await
        })?;
        Ok(alias)
    }
    pub fn cube_aliases(
        &self,
    ) -> Result<Vec<poem_db::memos_cube_registration::CubeAlias>, CliError> {
        let access = self.access();
        let path = memory::persistent_memory_database_path(&self.context);
        if !path.is_file() {
            return Ok(Vec::new());
        }
        self.run(async move {
            SqliteMemoryStore::new(path)
                .await?
                .memos_cube_aliases(&access)
                .await
        })
    }
    fn resolve_cube_name(&self, name: &str) -> Result<String, CliError> {
        if let Some(entry) = self
            .cube_aliases()?
            .into_iter()
            .find(|entry| entry.alias == name)
        {
            // Policy and installations can change after alias creation. Never
            // silently redirect a previously loaded name to a different Cube.
            if self.operator_cube(name).is_some() || self.installed_local_config(name)?.is_some() {
                return Err(CliError::Config {
                    reason: t("cli.memosService.cubeNameAmbiguous"),
                });
            }
            return Ok(entry.cube_id);
        }
        Ok(name.into())
    }
    /// Unload only this caller's view; stored records and ACLs remain intact.
    pub fn cube_unregister(&self, cube_id: &str) -> Result<bool, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let access = self.access();
        let path = memory::persistent_memory_database_path(&self.context);
        let cube_id = cube_id.to_owned();
        if !path.is_file() {
            return Ok(false);
        }
        self.run(async move {
            let store = SqliteMemoryStore::new(path).await?;
            if store.unregister_memos_cube_alias(&access, &cube_id).await? {
                return Ok(true);
            }
            store.unregister_memos_cube_view(&access, &cube_id).await
        })
    }
    /// Search the caller's currently loaded views. Each Cube independently
    /// rechecks access and retains its own ranking and result budget.
    pub fn cube_search_registered(
        &self,
        memory_type: poem_memory::memos_cube::MemoryType,
        query: &str,
        top_k: usize,
    ) -> Result<
        std::collections::BTreeMap<String, Vec<poem_memory::memos::TextualMemoryItem>>,
        CliError,
    > {
        if top_k > 10000 {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosService.cubeTopKExceeded"),
            });
        }
        let mut results = std::collections::BTreeMap::new();
        for registration in self.cube_registrations()? {
            let items = self.cube_search(&registration.cube_id, memory_type, query, top_k)?;
            results.insert(registration.cube_id, items);
        }
        for registration in self.cube_aliases()? {
            let items = self.cube_search(&registration.alias, memory_type, query, top_k)?;
            results.insert(registration.alias, items);
        }
        Ok(results)
    }
    /// Resolve only operator-configured Cube targets. Request data cannot supply
    /// new graph/model endpoints or switch the facade's session and owner.
    fn configured_cube(
        &self,
        cube_id: &str,
        memory_type: poem_memory::memos_cube::MemoryType,
        write: bool,
    ) -> Result<poem_memory::memos_cube::GeneralMemCube, CliError> {
        let invalid = |reason| CliError::Config { reason };
        let config = self.configured_cube_config(cube_id, write)?;
        let mut execution = self.context.clone();
        execution
            .config
            .insert("currentSessionId".into(), self.session_id.as_str().into());
        if config.text_mem.backend == "naive_text"
            && self
                .installed_local_config(&config.settings.cube_id)?
                .is_some()
        {
            return crate::memos_local_cube_runtime::from_config(&execution, config)
                .map_err(invalid);
        }
        let backend = match memory_type {
            poem_memory::memos_cube::MemoryType::Text => &config.text_mem.backend,
            poem_memory::memos_cube::MemoryType::Preference => &config.pref_mem.backend,
            poem_memory::memos_cube::MemoryType::Activation => &config.act_mem.backend,
            _ => return Err(invalid(t("cli.memosService.serviceSlotNotBound"))),
        };
        if !matches!(
            backend.as_str(),
            "general_text"
                | "tree_text"
                | "simple_tree_text"
                | "pref_text"
                | "simple_pref_text"
                | "kv_cache"
                | "vllm_kv_cache"
        ) {
            return Err(invalid(t("cli.memosService.serviceRequiresPersistent")));
        }
        crate::memos_cube_runtime::from_config(&execution, config).map_err(invalid)
    }
    pub(crate) fn configured_cube_config(
        &self,
        cube_id: &str,
        write: bool,
    ) -> Result<poem_config::memos_cube_config::GeneralMemCubeConfig, CliError> {
        let resolved = self.resolve_cube_name(cube_id)?;
        let cube_id = resolved.as_str();
        let invalid = |reason| CliError::Config { reason };
        let installed;
        let value = if let Some(value) = self.operator_cube(cube_id) {
            value
        } else {
            installed = self
                .installed_local_config(cube_id)?
                .ok_or_else(|| invalid(t("cli.memosService.cubeNotConfiguredForService")))?;
            &installed
        };
        let config = poem_config::memos_cube_config::GeneralMemCubeConfig::parse_with_directory(
            value,
            &std::env::vars().collect(),
            &self.context.workspace_root,
        )
        .map_err(invalid)?;
        if config.settings.cube_id != cube_id {
            return Err(CliError::PermissionDenied);
        }
        memory::validate_graph_scope_access(
            &self.context,
            &config.settings.user_id,
            cube_id,
            write,
        )
        .map_err(|_| CliError::PermissionDenied)?;
        Ok(config)
    }
    pub fn cube_search(
        &self,
        cube_id: &str,
        memory_type: poem_memory::memos_cube::MemoryType,
        query: &str,
        top_k: usize,
    ) -> Result<Vec<poem_memory::memos::TextualMemoryItem>, CliError> {
        self.cube_search_mode(cube_id, memory_type, query, top_k, "fast")
    }
    pub fn cube_search_mode(
        &self,
        cube_id: &str,
        memory_type: poem_memory::memos_cube::MemoryType,
        query: &str,
        top_k: usize,
        mode: &str,
    ) -> Result<Vec<poem_memory::memos::TextualMemoryItem>, CliError> {
        if top_k > 10000 {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosService.cubeTopKExceeded"),
            });
        }
        let cube = self.configured_cube(cube_id, memory_type, false)?;
        let caller = self.access().user_id.ok_or(CliError::PermissionDenied)?;
        cube.search_in_mode(&caller, memory_type, query, top_k, mode)
            .map_err(|reason| CliError::Config { reason })
    }
    pub fn cube_search_context(
        &self,
        cube_id: &str,
        memory_type: poem_memory::memos_cube::MemoryType,
        query: &str,
        top_k: usize,
        mode: &str,
        search: &poem_memory::memos_cube::SearchContext,
    ) -> Result<Vec<poem_memory::memos::TextualMemoryItem>, CliError> {
        if top_k > 10000 || !matches!(mode, "fast" | "fine") {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosService.cubeSearchInvalid"),
            });
        }
        search
            .validate()
            .map_err(|reason| CliError::InvalidInput { reason })?;
        let cube = self.configured_cube(cube_id, memory_type, false)?;
        let caller = self.access().user_id.ok_or(CliError::PermissionDenied)?;
        cube.search_in_context(&caller, memory_type, query, top_k, mode, search)
            .map_err(|reason| CliError::Config { reason })
    }
    pub fn cube_initialize(
        &self,
        cube_id: &str,
        memory_type: poem_memory::memos_cube::MemoryType,
    ) -> Result<(), CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let cube = self.configured_cube(cube_id, memory_type, true)?;
        cube.initialize(&cube.config().settings.user_id, memory_type)
            .map_err(|reason| CliError::Config { reason })
    }
    pub fn cube_get_all(
        &self,
        cube_id: &str,
        memory_type: poem_memory::memos_cube::MemoryType,
    ) -> Result<Vec<poem_memory::memos::TextualMemoryItem>, CliError> {
        let cube = self.configured_cube(cube_id, memory_type, false)?;
        let caller = self.access().user_id.ok_or(CliError::PermissionDenied)?;
        cube.get_all_of(&caller, memory_type)
            .map_err(|reason| CliError::Config { reason })
    }
    pub fn cube_get_memory(
        &self,
        cube_id: &str,
        memory_type: poem_memory::memos_cube::MemoryType,
        conversations: &[Vec<Value>],
        msg_type: &str,
        info: &serde_json::Map<String, Value>,
        max_workers: usize,
    ) -> Result<poem_memory::memos_cube::CubeExtraction, CliError> {
        let cube = self.configured_cube(cube_id, memory_type, true)?;
        cube.get_memory(
            &cube.config().settings.user_id,
            memory_type,
            conversations,
            msg_type,
            info,
            max_workers,
        )
        .map_err(|reason| CliError::Config { reason })
    }
    pub fn cube_get(
        &self,
        cube_id: &str,
        memory_type: poem_memory::memos_cube::MemoryType,
        id: &str,
    ) -> Result<Option<poem_memory::memos::TextualMemoryItem>, CliError> {
        let cube = self.configured_cube(cube_id, memory_type, false)?;
        let caller = self.access().user_id.ok_or(CliError::PermissionDenied)?;
        cube.get_from(&caller, memory_type, id)
            .map_err(|reason| CliError::Config { reason })
    }
    pub fn cube_update(
        &self,
        cube_id: &str,
        memory_type: poem_memory::memos_cube::MemoryType,
        id: &str,
        item: poem_memory::memos::TextualMemoryItem,
    ) -> Result<(), CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let mut cube = self.configured_cube(cube_id, memory_type, true)?;
        let owner = cube.config().settings.user_id.clone();
        cube.update_to(&owner, memory_type, id, item)
            .map_err(|reason| CliError::Config { reason })
    }
    pub fn cube_delete(
        &self,
        cube_id: &str,
        memory_type: poem_memory::memos_cube::MemoryType,
        ids: &[String],
    ) -> Result<(), CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let mut cube = self.configured_cube(cube_id, memory_type, true)?;
        let owner = cube.config().settings.user_id.clone();
        cube.delete_from(&owner, memory_type, ids)
            .map_err(|reason| CliError::Config { reason })
    }
    pub fn cube_export(
        &self,
        cube_id: &str,
        memory_type: poem_memory::memos_cube::MemoryType,
    ) -> Result<Value, CliError> {
        let cube = self.configured_cube(cube_id, memory_type, false)?;
        let caller = self.access().user_id.ok_or(CliError::PermissionDenied)?;
        cube.export_of(&caller, memory_type)
            .map_err(|reason| CliError::Config { reason })
    }
    pub fn cube_add(
        &self,
        cube_id: &str,
        memory_type: poem_memory::memos_cube::MemoryType,
        items: Vec<poem_memory::memos::TextualMemoryItem>,
    ) -> Result<Vec<String>, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let mut cube = self.configured_cube(cube_id, memory_type, true)?;
        let owner = cube.config().settings.user_id.clone();
        let ids = cube
            .add_to_with_ids(&owner, memory_type, items)
            .map_err(|reason| CliError::Config { reason })?;
        crate::memos_dream_signals::record_committed_cube_add(
            &self.context,
            &self.session_id,
            &cube.config().settings.cube_id,
            memory_type,
            &ids,
        )?;
        Ok(ids)
    }
    pub fn cube_ingest(
        &self,
        cube_id: &str,
        memory_type: poem_memory::memos_cube::MemoryType,
        conversations: &[Vec<Value>],
        msg_type: &str,
        info: &serde_json::Map<String, Value>,
        max_workers: usize,
    ) -> Result<CubeIngestionResponse, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        // One bound configuration/session covers extraction and persistence.
        let mut cube = self.configured_cube(cube_id, memory_type, true)?;
        let owner = cube.config().settings.user_id.clone();
        let extraction = cube
            .get_memory(
                &owner,
                memory_type,
                conversations,
                msg_type,
                info,
                max_workers,
            )
            .map_err(|reason| CliError::Config { reason })?;
        let ids = cube
            .add_to_with_ids(&owner, memory_type, extraction.memories.clone())
            .map_err(|reason| CliError::Config { reason })?;
        crate::memos_dream_signals::record_committed_cube_add(
            &self.context,
            &self.session_id,
            &cube.config().settings.cube_id,
            memory_type,
            &ids,
        )?;
        Ok(CubeIngestionResponse {
            ids,
            complete: extraction.failures.is_empty(),
            extraction,
        })
    }
    pub fn new(mut context: CliContext, session_id: SessionId) -> Self {
        context
            .config
            .insert("currentSessionId".into(), session_id.as_str().into());
        Self {
            context,
            session_id,
        }
    }
    pub fn context(&self) -> &CliContext {
        &self.context
    }
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }
    fn access(&self) -> MemoryAccessContext {
        memory::memory_access_context(&self.context, &self.session_id)
    }
    fn run<T, F>(&self, future: F) -> Result<T, CliError>
    where
        T: Send + 'static,
        F: std::future::Future<Output = Result<T, poem_db::DatabaseError>> + Send + 'static,
    {
        memory::run_memory_async(future, self.context.timeout)
    }
    pub fn save_memory(&self, mut entry: MemoryEntry) -> Result<MemoryEntry, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let access = self.access();
        if entry.workspace_id.is_empty() {
            entry.workspace_id = access.workspace_id.clone();
        }
        if entry.workspace_id != access.workspace_id
            || entry
                .owner_user_id
                .as_ref()
                .is_some_and(|v| Some(v) != access.user_id.as_ref())
            || entry
                .owner_agent_id
                .as_ref()
                .is_some_and(|v| Some(v) != access.agent_id.as_ref())
        {
            return Err(CliError::PermissionDenied);
        }
        entry.thread_id = self.session_id.clone();
        entry
            .validate()
            .map_err(|reason| CliError::InvalidInput { reason })?;
        let key = entry.key.clone();
        let session = self.session_id.clone();
        let workspace = self.context.workspace_root.clone();
        let path = memory::persistent_memory_database_path(&self.context);
        self.run(async move {
            let store = SqliteMemoryStore::new(path).await?;
            store.ensure_session(&session, &workspace).await?;
            store.ensure_memos_identity(&access).await?;
            store.save_memory(entry).await?;
            store
                .read_memory_authorized(&access, &session, &key)
                .await?
                .ok_or_else(|| {
                    poem_db::DatabaseError::InvalidInput(t(
                        "cli.memosService.savedMemoryUnreadable",
                    ))
                })
        })
    }
    pub fn read_memory(&self, key: &str) -> Result<Option<MemoryEntry>, CliError> {
        let access = self.access();
        let key = key.to_owned();
        let path = memory::persistent_memory_database_path(&self.context);
        self.run(async move {
            Ok(SqliteMemoryStore::new(path)
                .await?
                .read_memory_authorized_any_session(&access, &key)
                .await?)
        })
    }
    pub fn reader(&self, request: ReaderRequest) -> Result<ReaderResponse, CliError> {
        let access = self.access();
        let path = memory::persistent_memory_database_path(&self.context);
        self.run(async move {
            let store = SqliteMemoryStore::new(path).await?;
            let entries = if let Some(key) = request.key {
                store
                    .read_memory_authorized_any_session(&access, &key)
                    .await?
                    .into_iter()
                    .collect()
            } else {
                store.list_memories_authorized(&access).await?
            };
            Ok(ReaderResponse { entries })
        })
    }
    pub fn chat(&self, request: ChatRequest) -> Result<ChatResponse, CliError> {
        if request.prompt.trim().is_empty() {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosService.chatPromptEmpty"),
            });
        }
        let mut context = self.reader(ReaderRequest { key: None })?.entries;
        if request.limit > 0 {
            context.truncate(request.limit);
        }
        Ok(ChatResponse {
            prompt: request.prompt,
            context,
            remote: false,
        })
    }
    pub fn feedback(&self, request: FeedbackRequest) -> Result<MemoryEntry, CliError> {
        self.feedback_with_tags(request, None)
    }

    pub(crate) fn feedback_with_tags(
        &self,
        request: FeedbackRequest,
        tags: Option<Value>,
    ) -> Result<MemoryEntry, CliError> {
        // Python MemFeedback treats blank feedback as a no-op.  Rejecting it
        // here prevents creating an unusable memory entry while preserving the
        // same fail-fast behavior for the synchronous Rust facade.
        if request.key.trim().is_empty() {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosService.feedbackKeyEmpty"),
            });
        }
        if request.value.trim().is_empty() {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosService.feedbackValueEmpty"),
            });
        }
        let access = self.access();
        if let Some(task_id) = request.task_id.clone() {
            if task_id.trim().is_empty() {
                return Err(CliError::InvalidInput {
                    reason: t("cli.memosService.feedbackTaskIdEmpty"),
                });
            }
            let path = memory::persistent_memory_database_path(&self.context);
            let access_snapshot = access.clone();
            if let Some(existing) = self.run(async move {
                SqliteMemoryStore::new(path)
                    .await?
                    .find_feedback_task(&access_snapshot, &task_id)
                    .await
            })? {
                return Ok(existing);
            }
        }
        let mut entry = MemoryEntry::new(
            self.session_id.clone(),
            MemoryScope::Session,
            request.key,
            request.value,
        )
        .with_ownership(access.workspace_id, access.user_id, access.agent_id)
        .with_source(request.source);
        if let Some(task_id) = request.task_id.as_deref() {
            let identity = serde_json::json!([
                entry.workspace_id,
                entry.owner_user_id,
                entry.owner_agent_id,
                task_id,
            ]);
            entry.id =
                uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, identity.to_string().as_bytes())
                    .to_string();
        }
        entry.metadata["feedback"] = Value::Bool(true);
        if let Some(tags) = tags {
            entry.metadata["feedback_tags"] = tags;
        }
        if let Some(session_id) = request.session_id {
            entry.metadata["feedback_session_id"] = Value::String(session_id);
        }
        if !request.history.is_empty() {
            entry.metadata["feedback_history"] = Value::Array(request.history);
        }
        if !request.retrieved_memory_ids.is_empty() {
            entry.metadata["feedback_retrieved_memory_ids"] = Value::Array(
                request
                    .retrieved_memory_ids
                    .into_iter()
                    .map(Value::String)
                    .collect(),
            );
        }
        if let Some(feedback_time) = request.feedback_time {
            entry.metadata["feedback_time"] = Value::String(feedback_time);
        }
        if let Some(task_id) = request.task_id {
            entry.metadata["feedback_task_ids"] = serde_json::json!([task_id]);
            entry.metadata["feedback_task_id"] = Value::String(task_id);
        }
        self.save_memory(entry)
    }

    /// Update one currently authorized SQLite memory as a judged correction.
    /// The existing row identity and thread are retained so the store's normal
    /// version-history logic records the superseded value.
    pub(crate) fn update_feedback_memory(
        &self,
        mut target: MemoryEntry,
        request: FeedbackRequest,
        tags: Value,
    ) -> Result<MemoryEntry, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        if request.value.trim().is_empty() {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosService.feedbackCorrectionEmpty"),
            });
        }
        let access = self.access();
        if !target.is_authorized_for(&access) || target.deleted_at.is_some() {
            return Err(CliError::PermissionDenied);
        }
        if let Some(task_id) = request.task_id.as_deref() {
            if task_id.trim().is_empty() {
                return Err(CliError::InvalidInput {
                    reason: t("cli.memosService.feedbackTaskIdEmpty"),
                });
            }
            let path = memory::persistent_memory_database_path(&self.context);
            let access_snapshot = access.clone();
            let task_id = task_id.to_owned();
            if let Some(existing) = self.run(async move {
                SqliteMemoryStore::new(path)
                    .await?
                    .find_feedback_task(&access_snapshot, &task_id)
                    .await
            })? {
                return Ok(existing);
            }
        }
        let path = memory::persistent_memory_database_path(&self.context);
        let key = target.key.clone();
        let thread = target.thread_id.clone();
        let target_id = target.id.clone();
        let access_snapshot = access.clone();
        let current = self.run(async move {
            SqliteMemoryStore::new(path)
                .await?
                .read_memory_authorized(&access_snapshot, &thread, &key)
                .await
        })?;
        let Some(current) =
            current.filter(|entry| entry.id == target_id && entry.deleted_at.is_none())
        else {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosService.feedbackTargetInactive"),
            });
        };
        // Fence the record the judgement actually saw, not a newer row read
        // after model generation. Keep the preimage before constructing edits.
        if current.value != target.value || current.metadata != target.metadata {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosService.feedbackTargetChanged"),
            });
        }
        let snapshot = current.clone();
        target = current;
        target.value = request.value;
        target.updated_at = chrono::Utc::now().timestamp();
        target.metadata["feedback"] = Value::Bool(true);
        target.metadata["feedback_tags"] = tags;
        if let Some(session_id) = request.session_id {
            target.metadata["feedback_session_id"] = Value::String(session_id);
        }
        if !request.history.is_empty() {
            target.metadata["feedback_history"] = Value::Array(request.history);
        }
        if !request.retrieved_memory_ids.is_empty() {
            target.metadata["feedback_retrieved_memory_ids"] = Value::Array(
                request
                    .retrieved_memory_ids
                    .into_iter()
                    .map(Value::String)
                    .collect(),
            );
        }
        if let Some(feedback_time) = request.feedback_time {
            target.metadata["feedback_time"] = Value::String(feedback_time);
        }
        if let Some(task_id) = request.task_id {
            let mut completed = target.metadata["feedback_task_ids"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if let Some(previous) = target.metadata["feedback_task_id"].as_str() {
                let previous = Value::String(previous.to_owned());
                if !completed.contains(&previous) {
                    completed.push(previous);
                }
            }
            let completed_id = Value::String(task_id.clone());
            if !completed.contains(&completed_id) {
                completed.push(completed_id);
            }
            target.metadata["feedback_task_ids"] = Value::Array(completed);
            target.metadata["feedback_task_id"] = Value::String(task_id);
        }
        let version = target.metadata["version"].as_u64().unwrap_or(1);
        let change = (
            target.id.clone(),
            version,
            Some(target.value.clone()),
            serde_json::json!({
                "source": "mem_feedback",
                "feedback": true,
                "feedback_tags": target.metadata["feedback_tags"],
                "feedback_session_id": target.metadata["feedback_session_id"],
                "feedback_history": target.metadata["feedback_history"],
                "feedback_retrieved_memory_ids": target.metadata["feedback_retrieved_memory_ids"],
                "feedback_time": target.metadata["feedback_time"],
                "feedback_task_id": target.metadata["feedback_task_id"],
                "feedback_task_ids": target.metadata["feedback_task_ids"],
            }),
        );
        let path = memory::persistent_memory_database_path(&self.context);
        let access_snapshot = access.clone();
        let target_id = target.id.clone();
        self.run(async move {
            if !snapshot.is_authorized_for(&access_snapshot) || snapshot.deleted_at.is_some() {
                return Err(poem_db::DatabaseError::InvalidInput(t(
                    "cli.memosService.feedbackTargetUnauthorized",
                )));
            }
            let store = SqliteMemoryStore::new(path).await?;
            store
                .revise_memory_batch_with_snapshots(&access_snapshot, &[change], Some(&[snapshot]))
                .await?;
            store
                .list_memories_authorized(&access_snapshot)
                .await?
                .into_iter()
                .find(|entry| entry.id == target_id)
                .ok_or_else(|| {
                    poem_db::DatabaseError::InvalidInput(t(
                        "cli.memosService.correctedFeedbackUnreadable",
                    ))
                })
        })
    }

    /// Queue an upstream-compatible MemFeedback job. The actual semantic
    /// correction consumer requires configured LLM/embedder/graph components;
    /// enqueueing through the configured SQLite/Redis transport is still a
    /// real production path and preserves all feedback context.
    pub fn enqueue_feedback(
        &self,
        request: poem_memory::memos_scheduler::FeedbackTaskPayload,
    ) -> Result<(), CliError> {
        let user_id = self.access().user_id.ok_or(CliError::PermissionDenied)?;
        let payload = serde_json::to_string(&request).map_err(|error| CliError::InvalidInput {
            reason: t_with_params(
                "cli.memosService.feedbackPayloadInvalid",
                &[("error", error.to_string().as_str())],
            ),
        })?;
        self.enqueue_task(TaskRequest {
            id: request
                .task_id
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            label: poem_memory::memos_scheduler::MEM_FEEDBACK_TASK_LABEL.into(),
            content: payload,
            metadata: serde_json::json!({"feedback_user_id": user_id}),
        })
    }
    pub fn delete_memory(&self, key: &str, reason: &str) -> Result<bool, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let access = self.access();
        let session = self.session_id.clone();
        let key = key.to_owned();
        let reason = reason.to_owned();
        let path = memory::persistent_memory_database_path(&self.context);
        self.run(async move {
            Ok(SqliteMemoryStore::new(path)
                .await?
                .tombstone_memory(&access, &session, &key, &reason)
                .await?)
        })
    }
    pub fn enqueue_task(&self, request: TaskRequest) -> Result<(), CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        let access = self.access();
        let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
        let cube = access.workspace_id.clone();
        let path = memory::persistent_memory_database_path(&self.context);
        let invalid = |reason| CliError::InvalidInput { reason };
        let info = match request.metadata {
            Value::Null => None,
            Value::Object(info) => Some(info),
            _ => return Err(invalid(t("cli.memosService.taskMetadataInvalid"))),
        };
        let message: poem_memory::memos_scheduler::ScheduleMessageItem = serde_json::from_value(
            serde_json::json!({"item_id":request.id,"task_id":request.id,"user_id":user,
                "mem_cube_id":cube,"session_id":self.session_id.as_str(),"label":request.label,
                "content":request.content,"info":info}),
        )
        .map_err(|e| invalid(e.to_string()))?;
        message.validate().map_err(invalid)?;
        if crate::memos_redis_scheduler::runtime_config(&self.context)?.is_some() {
            return crate::memos_scheduler_runtime::DurableSchedulerQueue::new(
                self.context.clone(),
                self.session_id.clone(),
            )
            .enqueue(&message);
        }
        let payload = serde_json::to_value(message).map_err(|e| invalid(e.to_string()))?;
        self.run(async move {
            SqliteMemoryStore::new(path)
                .await?
                .enqueue_scheduler_task(&access, &payload)
                .await
        })
    }
    pub fn claim_tasks(&self, lease: TaskLease, limit: usize) -> Result<Vec<Value>, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        if crate::memos_redis_scheduler::runtime_config(&self.context)?.is_some() {
            return Err(CliError::Config {
                reason: t("cli.memosService.redisClaimsFencing"),
            });
        }
        let access = self.access();
        let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
        let cube = access.workspace_id.clone();
        let token = lease.token;
        let now = chrono::Utc::now().timestamp();
        let path = memory::persistent_memory_database_path(&self.context);
        self.run(async move {
            SqliteMemoryStore::new(path)
                .await?
                .claim_scheduler_tasks(
                    &access,
                    &user,
                    &cube,
                    &token,
                    now,
                    lease.lease_seconds,
                    limit,
                )
                .await
        })
    }
    /// Claim through the configured queue. Both transports return their actual
    /// fencing token; user-selected tokens cannot override Redis ownership.
    pub fn claim_task_batch(
        &self,
        lease_seconds: i64,
        limit: usize,
    ) -> Result<TaskClaimBatch, CliError> {
        let claimed = crate::memos_scheduler_runtime::DurableSchedulerQueue::new(
            self.context.clone(),
            self.session_id.clone(),
        )
        .claim(lease_seconds, limit)?;
        Ok(TaskClaimBatch {
            fencing_token: claimed.token,
            tasks: claimed.messages,
        })
    }
    /// Acknowledgements are reported individually because Redis streams may be
    /// distributed across keys and cannot promise one cross-stream transaction.
    pub fn acknowledge_task_batch(
        &self,
        ids: &[String],
        fencing_token: &str,
    ) -> Result<Vec<TaskAcknowledgement>, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        if ids.is_empty()
            || ids.len() > 1000
            || ids.iter().any(|id| id.trim().is_empty())
            || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len()
        {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosService.invalidAckIds"),
            });
        }
        let queue = crate::memos_scheduler_runtime::DurableSchedulerQueue::new(
            self.context.clone(),
            self.session_id.clone(),
        );
        Ok(ids
            .iter()
            .map(|id| match queue.acknowledge(id, fencing_token) {
                Ok(acknowledged) => TaskAcknowledgement {
                    task_id: id.clone(),
                    acknowledged,
                    error: None,
                },
                Err(error) => TaskAcknowledgement {
                    task_id: id.clone(),
                    acknowledged: false,
                    error: Some(error.to_string()),
                },
            })
            .collect())
    }
    /// Run the same registered durable handlers as the frontend worker, with
    /// this facade's pinned session and configuration.
    pub fn dispatch_tasks(
        &self,
        lease_seconds: i64,
        limit: usize,
    ) -> Result<Vec<crate::memos_scheduler_runtime::DurableDispatchOutcome>, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        crate::memos_scheduler_runtime::dispatch_durable_record_tasks(
            &self.context,
            &self.session_id,
            lease_seconds,
            limit,
        )
    }
    pub fn acknowledge_tasks(&self, ids: &[String], token: &str) -> Result<bool, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        if crate::memos_redis_scheduler::runtime_config(&self.context)?.is_some() {
            return Err(CliError::Config {
                reason: t("cli.memosService.redisAcksPerTask"),
            });
        }
        let access = self.access();
        let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
        let cube = access.workspace_id.clone();
        let ids = ids.to_vec();
        let token = token.to_owned();
        let now = chrono::Utc::now().timestamp();
        let path = memory::persistent_memory_database_path(&self.context);
        self.run(async move {
            SqliteMemoryStore::new(path)
                .await?
                .acknowledge_scheduler_tasks(&access, &user, &cube, &ids, &token, now)
                .await
        })
    }
    pub fn fail_tasks(
        &self,
        ids: &[String],
        token: &str,
        error: &str,
        retry_delay: i64,
    ) -> Result<bool, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        if let Some(result) = crate::memos_redis_scheduler::runtime_fail(
            &self.context,
            &self.session_id,
            ids,
            token,
            error,
            retry_delay,
        )? {
            return Ok(result);
        }
        let access = self.access();
        let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
        let cube = access.workspace_id.clone();
        let ids = ids.to_vec();
        let token = token.to_owned();
        let error = error.to_owned();
        let now = chrono::Utc::now().timestamp();
        let path = memory::persistent_memory_database_path(&self.context);
        self.run(async move {
            SqliteMemoryStore::new(path)
                .await?
                .fail_scheduler_tasks(
                    &access,
                    &user,
                    &cube,
                    &ids,
                    &token,
                    &error,
                    now,
                    retry_delay,
                )
                .await
        })
    }
    /// Compatibility entry point for callers that used to cross the HTTP
    /// service boundary.  The Rust port keeps the same request/response shape
    /// but executes against the local facade so desktop/CLI users do not need
    /// a separately running MemOS server.
    pub fn remote_reader(
        &self,
        request: ReaderRequest,
    ) -> Result<ReaderResponse, ServiceRuntimeError> {
        self.reader(request)
            .map_err(|error| ServiceRuntimeError::Execution(error.to_string()))
    }
    /// In-process replacement for the legacy remote chat call.  Keeping this
    /// adapter here preserves the service API while routing work through the
    /// same authorization and persistence checks as ordinary local chat.
    pub fn remote_chat(&self, request: ChatRequest) -> Result<ChatResponse, ServiceRuntimeError> {
        self.chat(request)
            .map_err(|error| ServiceRuntimeError::Execution(error.to_string()))
    }
    pub fn remote_task_queue(&self, request: TaskRequest) -> Result<(), ServiceRuntimeError> {
        self.enqueue_task(request)
            .map_err(|error| ServiceRuntimeError::Execution(error.to_string()))
    }
}
pub type LocalServiceRuntime = MosFacade;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn feedback_revision_preserves_preimage_replays_and_rejects_stale_judgement() {
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path());
        context.allow_write = true;
        context.config.insert("userId".into(), "alice".into());
        let session = SessionId::new("feedback-revision").unwrap();
        let access = memory::memory_access_context(&context, &session);
        let facade = MosFacade::new(context, session.clone());
        let original = facade
            .save_memory(
                MemoryEntry::new(
                    session,
                    MemoryScope::Session,
                    "favorite".into(),
                    "likes tea".into(),
                )
                .with_ownership(access.workspace_id, access.user_id, access.agent_id)
                .with_source("reader"),
            )
            .unwrap();
        let request = |task: &str, value: &str| FeedbackRequest {
            key: "favorite".into(),
            value: value.into(),
            source: "mem_feedback".into(),
            session_id: None,
            history: vec![],
            retrieved_memory_ids: vec![],
            feedback_time: None,
            task_id: Some(task.into()),
        };
        let updated = facade
            .update_feedback_memory(
                original.clone(),
                request("correction-1", "likes coffee"),
                serde_json::json!(["drink"]),
            )
            .unwrap();
        assert_eq!(updated.id, original.id);
        assert_eq!(updated.value, "likes coffee");
        assert_eq!(updated.source, "reader");
        assert_eq!(updated.metadata["version"], 2);
        assert!(updated.metadata["feedback_session_id"].is_null());
        assert!(updated.metadata["feedback_time"].is_null());
        let metadata_wire = serde_json::to_string(&updated.metadata).unwrap();
        let metadata_roundtrip: Value = serde_json::from_str(&metadata_wire).unwrap();
        assert!(metadata_roundtrip["feedback_session_id"].is_null());
        assert_eq!(
            updated.metadata["history"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()["memory"],
            "likes tea"
        );
        let replay = facade
            .update_feedback_memory(
                original.clone(),
                request("correction-1", "likes coffee"),
                serde_json::json!([]),
            )
            .unwrap();
        assert_eq!(replay, updated);
        assert!(
            facade
                .update_feedback_memory(
                    original,
                    request("correction-2", "stale overwrite"),
                    serde_json::json!([]),
                )
                .is_err()
        );
        let mut read_back = facade.read_memory("favorite").unwrap().unwrap();
        assert!(read_back.accessed_at >= updated.accessed_at);
        // Reading records access time; the stored revision must otherwise stay unchanged.
        read_back.accessed_at = updated.accessed_at;
        assert_eq!(read_back, updated);
        let next = facade
            .update_feedback_memory(
                updated.clone(),
                request("correction-2", "likes water"),
                serde_json::json!([]),
            )
            .unwrap();
        assert_eq!(next.metadata["version"], 3);
        let old_replay = facade
            .update_feedback_memory(
                updated,
                request("correction-1", "likes coffee"),
                serde_json::json!([]),
            )
            .unwrap();
        assert_eq!(old_replay, next);
        let added = facade
            .feedback_with_tags(
                FeedbackRequest {
                    key: "new-fact".into(),
                    ..request("addition-1", "likes hiking")
                },
                Some(serde_json::json!(["hobby"])),
            )
            .unwrap();
        assert_eq!(
            added.metadata["feedback_tags"],
            serde_json::json!(["hobby"])
        );
    }

    #[test]
    fn composed_chat_transmits_prompt_history_and_commits_only_text_success() {
        use std::io::{BufRead, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for message in [
                serde_json::json!({"role":"assistant","content":"answer"}),
                serde_json::json!({"role":"assistant","content":null,"tool_calls":[{"id":"tool","type":"function","function":{"name":"lookup","arguments":"{}"}}]}),
            ] {
                let (socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                    .unwrap();
                let mut reader = std::io::BufReader::new(socket);
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((key, value)) = line.split_once(':') {
                        if key.eq_ignore_ascii_case("content-length") {
                            length = value.trim().parse().unwrap();
                        }
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                requests.push(serde_json::from_slice::<Value>(&body).unwrap());
                let body = serde_json::json!({"choices":[{"message":message}]}).to_string();
                write!(reader.get_mut(), "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
            }
            requests
        });
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context.config.insert("userId".into(), "alice".into());
        let access = memory::memory_access_context(&context, &SessionId::new("chat").unwrap());
        context.runtime_config.project.api.provider = Some("openai".into());
        context.runtime_config.project.api.format = "openai".into();
        context.runtime_config.project.api.base_url = Some(base.clone());
        context.runtime_config.project.api.api_key = Some("fixture".into());
        context.runtime_config.project.api.model = Some("fixture".into());
        context.runtime_config.project.api.retry_count = Some(0);
        let path = memory::persistent_memory_database_path(&context);
        memory::run_memory_async(
            async move {
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                SqliteMemoryStore::new(path)
                    .await?
                    .ensure_memos_identity(&access)
                    .await
            },
            context.timeout,
        )
        .unwrap();
        let facade = MosFacade::new(context, SessionId::new("chat").unwrap());
        let local_config = poem_config::memos_cube_config::GeneralMemCubeConfig::parse(&serde_json::json!({
            "user_id":"alice", "cube_id":"chat-local", "text_mem":{"backend":"naive_text","config":{"extractor_llm":{"backend":"openai","config":{"model_name_or_path":"fixture","api_key":"fixture","api_base":base}}}}
        }), &Default::default()).unwrap();
        let mut local = poem_memory::memos_cube::GeneralMemCube::from_config(local_config).unwrap();
        let mut item = poem_memory::memos::TextualMemoryItem::new("hello orchid");
        item.metadata["user_id"] = serde_json::json!("alice");
        item.metadata["mem_cube_id"] = serde_json::json!("chat-local");
        local.add("alice", vec![item]).unwrap();
        let source = directory.path().join("source");
        local.dump(&source, None).unwrap();
        facade.cube_install_from_dir(&source).unwrap();
        facade
            .cube_register_as(
                "chat-local",
                Some("alias"),
                poem_memory::memos_cube::MemoryType::Text,
            )
            .unwrap();
        let mut request = poem_config::memos_defaults::DefaultConfigRequest::new("fixture");
        request.api_base = base;
        request.user_id = "alice".into();
        request
            .overrides
            .insert("enable_mem_scheduler".into(), serde_json::json!(true));
        let mut config = request
            .mos_config(directory.path(), &Default::default())
            .unwrap();
        let mut history = vec![
            serde_json::json!({"role":"user","content":"before"}),
            serde_json::json!({"role":"assistant","content":"earlier"}),
        ];
        let search_request = MosSearchRequest {
            query: "orchid".into(),
            install_cube_ids: Some(vec!["not-loaded".into(), "alias".into(), "alias".into()]),
            top_k: Some(0),
            mode: Some("fine".into()),
            session_id: Some("chat".into()),
            ..Default::default()
        };
        let found = facade
            .search_with_config(&config, &search_request, &history)
            .unwrap();
        assert_eq!(found.text_mem.len(), 1);
        assert_eq!(found.text_mem[0].cube_id, "alias");
        assert_eq!(found.text_mem[0].memories[0].memory, "hello orchid");
        assert!(found.pref_mem.is_empty() && found.act_mem.is_empty() && found.para_mem.is_empty());
        let mut disabled = config.clone();
        disabled.settings.enable_textual_memory = false;
        assert!(
            facade
                .search_with_config(&disabled, &search_request, &history)
                .unwrap()
                .text_mem
                .is_empty()
        );
        assert!(
            facade
                .chat_with_model(&config, " ", &mut history, None)
                .is_err()
        );
        assert_eq!(
            facade
                .chat_with_model(&config, "hello", &mut history, Some("context {memories}"))
                .unwrap(),
            "answer"
        );
        let saved = history.clone();
        assert!(
            facade
                .chat_with_model(&config, "tools", &mut history, None)
                .is_err()
        );
        assert_eq!(history, saved);
        config.settings.user_id = "bob".into();
        assert!(
            facade
                .search_with_config(&config, &search_request, &history)
                .is_err()
        );
        assert!(
            facade
                .chat_with_model(&config, "foreign", &mut history, None)
                .is_err()
        );
        let requests = server.join().unwrap();
        let first = requests[0]["messages"].as_array().unwrap();
        assert_eq!(first[0]["role"], "system");
        let system = first[0]["content"].as_str().unwrap();
        assert!(
            system.starts_with(
                poem_agent::builtin_prompts::for_model("fixture")
                    .role
                    .trim()
            )
        );
        assert!(system.contains("Host memory_answer output contract"));
        assert!(system.ends_with("context 1. hello orchid"));
        assert_eq!(first[1]["role"], "user");
        assert_eq!(first[1]["content"], "before");
        assert_eq!(first[2]["role"], "assistant");
        assert_eq!(first[2]["content"], "earlier");
        assert_eq!(first.last().unwrap()["content"], "hello");
        let prior_answer = requests[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "assistant")
            .last()
            .unwrap();
        assert_eq!(prior_answer["content"], "answer");
        let reopened = MosFacade::new(facade.context().clone(), facade.session_id().clone());
        let tasks = reopened
            .cube_claim_tasks(
                "alias",
                TaskLease {
                    token: "chat-worker".into(),
                    lease_seconds: 30,
                },
                10,
            )
            .unwrap();
        assert_eq!(tasks.len(), 3);
        assert_eq!(
            tasks.iter().filter(|task| task["label"] == "query").count(),
            2
        );
        assert_eq!(
            tasks
                .iter()
                .filter(|task| task["label"] == "answer")
                .count(),
            1
        );
        assert!(tasks.iter().all(|task| task["mem_cube_id"] == "chat-local"
            && task["session_id"] == "chat"
            && task["user_id"] == "alice"));
        assert_eq!(
            tasks.iter().find(|task| task["label"] == "answer").unwrap()["content"],
            "answer"
        );
        let ids = tasks
            .iter()
            .map(|task| task["item_id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert!(
            !reopened
                .cube_acknowledge_tasks("chat-local", &ids, "wrong-token")
                .unwrap()
        );
        assert!(
            reopened
                .cube_acknowledge_tasks("alias", &ids, "chat-worker")
                .unwrap()
        );
        assert!(
            reopened
                .cube_claim_tasks(
                    "chat-local",
                    TaskLease {
                        token: "next".into(),
                        lease_seconds: 30
                    },
                    10
                )
                .unwrap()
                .is_empty()
        );
        reopened
            .enqueue_cube_chat_events(&["chat-local".into()], "query", "preserved query")
            .unwrap();
        reopened
            .enqueue_cube_chat_events(&["chat-local".into()], "answer", "durable reply")
            .unwrap();
        let outcomes = reopened.cube_dispatch_answers("alias", 30, 10).unwrap();
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].label, "answer");
        assert!(outcomes[0].error.is_none(), "{:?}", outcomes[0].error);
        assert_eq!(outcomes[0].result.as_ref().unwrap()["logged"], 1);
        assert!(
            reopened
                .cube_dispatch_answers("chat-local", 30, 10)
                .unwrap()
                .is_empty()
        );
        let access = reopened.access();
        let path = memory::persistent_memory_database_path(reopened.context());
        let logs = reopened
            .run(async move {
                SqliteMemoryStore::new(path)
                    .await?
                    .memory_events(&access, "alice", "chat-local", 0, 100)
                    .await
            })
            .unwrap();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].1["mem_cube_id"], "chat-local");
        assert_eq!(
            logs[0].1["memcube_log_content"][0]["content"],
            "[Assistant] durable reply"
        );
        let queue = crate::memos_scheduler_runtime::DurableSchedulerQueue::for_cube(
            reopened.context().clone(),
            reopened.session_id().clone(),
            "chat-local".into(),
        )
        .unwrap();
        let claimed = queue.claim(30, 10).unwrap();
        assert_eq!(claimed.messages.len(), 1);
        assert_eq!(claimed.messages[0].label, "query");
        assert!(
            queue
                .renew(&claimed.messages[0].item_id, &claimed.token, 30)
                .unwrap()
        );
        let wrong = crate::memos_scheduler_runtime::DurableSchedulerQueue::for_cube(
            reopened.context().clone(),
            reopened.session_id().clone(),
            "other".into(),
        )
        .unwrap();
        let handler =
            |_: &[poem_memory::memos_scheduler::ScheduleMessageItem]| -> Result<Value, String> {
                panic!("wrong Cube handler must not execute")
            };
        assert!(wrong.execute_claimed(&claimed, 30, &handler).is_err());
        let failure =
            |_: &[poem_memory::memos_scheduler::ScheduleMessageItem]| -> Result<Value, String> {
                Err("injected scoped failure".into())
            };
        let error = queue
            .execute_claimed(&claimed, 30, &failure)
            .unwrap_err()
            .to_string();
        assert!(error.contains("injected scoped failure"), "{error}");
        assert!(!error.contains("lease lost"), "{error}");
        reopened
            .enqueue_cube_chat_events(&["chat-local".into()], "query", "native follow-up")
            .unwrap();
        let outcomes = reopened.cube_dispatch_queries("alias", 30, 10).unwrap();
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].error.is_none(), "{:?}", outcomes[0].error);
        assert_eq!(outcomes[0].result.as_ref().unwrap()["submitted_updates"], 1);
        let source_id = outcomes[0].task_ids[0].clone();
        let restarted = MosFacade::new(reopened.context().clone(), reopened.session_id().clone());
        let next = restarted
            .cube_claim_tasks(
                "chat-local",
                TaskLease {
                    token: "update-worker".into(),
                    lease_seconds: 30,
                },
                10,
            )
            .unwrap();
        assert_eq!(next.len(), 1);
        assert_eq!(next[0]["item_id"], format!("{source_id}:mem_update"));
        assert_eq!(next[0]["label"], "mem_update");
        assert_eq!(next[0]["content"], "native follow-up");
        assert_eq!(next[0]["mem_cube_id"], "chat-local");
        assert_eq!(next[0]["session_id"], "chat");
        assert!(
            restarted
                .cube_acknowledge_tasks(
                    "alias",
                    &[format!("{source_id}:mem_update")],
                    "update-worker"
                )
                .unwrap()
        );
        struct UpdateProvider;
        impl poem_memory::SideQueryProvider for UpdateProvider {
            fn query(&self, _: &str, prompt: &str) -> Result<String, poem_memory::SideQueryError> {
                Ok(if prompt.contains("Memory Reranking Task") {
                    r#"{"new_order":[0],"reasoning":"hello"}"#
                } else if prompt.contains("trigger_retrieval") {
                    r#"{"trigger_retrieval":true,"missing_evidences":["hello"]}"#
                } else if prompt.contains("relevant_memories") {
                    r#"{"relevant_memories":[0],"filtered_count":0,"reasoning":"hello"}"#
                } else {
                    r#"["hello"]"#
                }
                .into())
            }
        }
        let settings = poem_config::memory_scheduler::MemorySchedulerSettings::parse(
            &serde_json::json!({"enabled":true,"capacity":10,"retention":0,"retrieval_interval":0}),
        )
        .unwrap();
        restarted
            .enqueue_cube_chat_events(&["chat-local".into()], "mem_update", "hello")
            .unwrap();
        let outcomes = restarted
            .cube_dispatch_updates(
                "alias",
                &settings,
                std::sync::Arc::new(UpdateProvider),
                30,
                10,
            )
            .unwrap();
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].error.is_none(), "{:?}", outcomes[0].error);
        assert_eq!(
            outcomes[0].result.as_ref().unwrap()["working_ids"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let services = crate::memos_cube_update_runtime::CubeUpdateServices::new(
            restarted.clone(),
            "chat-local".into(),
            std::sync::Arc::new(UpdateProvider),
            10,
            0,
            0.0,
            None,
            0.0,
            1,
        )
        .unwrap();
        let working = poem_memory::memos_memory_update::SessionTurnServices::working_memory(
            &services,
            "alice",
            "chat-local",
        )
        .unwrap();
        assert_eq!(working.len(), 1);
        assert_eq!(working[0].memory, "hello orchid");
        let mut changed = working[0].clone();
        changed.memory = "edited hello orchid".into();
        restarted
            .cube_update(
                "chat-local",
                poem_memory::memos_cube::MemoryType::Text,
                &changed.id.clone(),
                changed,
            )
            .unwrap();
        let error = poem_memory::memos_memory_update::MemoryUpdateServices::replace_working_memory(
            &services,
            "alice",
            "chat-local",
            &working,
            &working,
        )
        .unwrap_err();
        assert!(error.contains("source changed"), "{error}");
        let refreshed = poem_memory::memos_memory_update::SessionTurnServices::working_memory(
            &services,
            "alice",
            "chat-local",
        )
        .unwrap();
        assert_eq!(refreshed[0].memory, "edited hello orchid");
        for session in ["original-one", "original-two"] {
            MosFacade::new(
                restarted.context().clone(),
                SessionId::new(session).unwrap(),
            )
            .enqueue_cube_chat_events(&["chat-local".into()], "mem_update", "hello")
            .unwrap();
        }
        let access = restarted.access();
        let path = memory::persistent_memory_database_path(restarted.context());
        let invalid: poem_memory::memos_scheduler::ScheduleMessageItem = serde_json::from_value(serde_json::json!({
            "user_id":"alice","mem_cube_id":"chat-local","session_id":"","label":"mem_update","content":"invalid session"
        })).unwrap();
        let invalid = serde_json::to_value(invalid).unwrap();
        restarted
            .run(async move {
                SqliteMemoryStore::new(path)
                    .await?
                    .enqueue_scheduler_task(&access, &invalid)
                    .await
            })
            .unwrap();
        let worker = MosFacade::new(
            restarted.context().clone(),
            SessionId::new("worker-after-restart").unwrap(),
        );
        let outcomes = worker
            .cube_dispatch_updates(
                "alias",
                &settings,
                std::sync::Arc::new(UpdateProvider),
                30,
                10,
            )
            .unwrap();
        assert_eq!(outcomes.len(), 3);
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| outcome.error.is_none())
                .count(),
            2
        );
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| outcome.error.is_some())
                .count(),
            1
        );
        assert!(
            outcomes
                .iter()
                .filter_map(|outcome| outcome.result.as_ref())
                .all(|result| result["queries"] == 1)
        );
        let monitor = crate::memos_scheduler_runtime::load_cube_query_monitor(
            worker.context(),
            worker.session_id(),
            "chat-local",
            1000,
        )
        .unwrap();
        assert_eq!(
            monitor
                .snapshot()
                .unwrap()
                .iter()
                .filter(|item| item.query_text == "hello")
                .count(),
            3
        );
        restarted
            .enqueue_cube_chat_events(&["chat-local".into()], "query", "worker hello")
            .unwrap();
        restarted
            .enqueue_cube_chat_events(&["chat-local".into()], "answer", "worker reply")
            .unwrap();
        let (control_tx, control_rx) = std::sync::mpsc::channel();
        let (observed_tx, observed_rx) = std::sync::mpsc::channel();
        let worker_facade = worker.clone();
        let worker_settings = settings.clone();
        let handle = std::thread::spawn(move || {
            crate::memos_cube_worker::run_cube_worker(
                worker_facade,
                "alias".into(),
                worker_settings,
                std::sync::Arc::new(UpdateProvider),
                crate::memos_cube_worker::CubeWorkerOptions {
                    lease_seconds: 30,
                    batch_size: 10,
                    idle_interval: std::time::Duration::from_secs(30),
                },
                &control_rx,
                move |pass| {
                    let _ = observed_tx.send(pass);
                },
            )
        });
        let pass = observed_rx
            .recv_timeout(std::time::Duration::from_secs(15))
            .unwrap();
        control_tx
            .send(crate::memos_scheduler_runtime::DurableWorkerControl::Stop)
            .unwrap();
        handle.join().unwrap().unwrap();
        assert!(pass.errors.is_empty(), "{:?}", pass.errors);
        assert_eq!(pass.outcomes.len(), 3);
        assert!(pass.outcomes.iter().all(|outcome| outcome.error.is_none()));
        assert!(pass.outcomes.iter().any(|outcome| outcome.label == "query"));
        assert!(
            pass.outcomes
                .iter()
                .any(|outcome| outcome.label == "answer")
        );
        assert!(
            pass.outcomes
                .iter()
                .any(|outcome| outcome.label == "mem_update")
        );
        restarted
            .enqueue_cube_chat_events(&["chat-local".into()], "query", "leave queued")
            .unwrap();
        let (stopped_tx, stopped_rx) = std::sync::mpsc::channel();
        drop(stopped_tx);
        crate::memos_cube_worker::run_cube_worker(
            worker.clone(),
            "chat-local".into(),
            settings.clone(),
            std::sync::Arc::new(UpdateProvider),
            crate::memos_cube_worker::CubeWorkerOptions {
                lease_seconds: 30,
                batch_size: 10,
                idle_interval: std::time::Duration::from_secs(30),
            },
            &stopped_rx,
            |_| panic!("disconnected worker must not consume tasks"),
        )
        .unwrap();
        let remaining = worker
            .cube_claim_tasks(
                "chat-local",
                TaskLease {
                    token: "after-stop".into(),
                    lease_seconds: 30,
                },
                10,
            )
            .unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0]["content"], "leave queued");
        restarted
            .enqueue_cube_chat_events(&["chat-local".into()], "answer", "managed reply")
            .unwrap();
        let options = || crate::memos_cube_worker::CubeWorkerOptions {
            lease_seconds: 30,
            batch_size: 10,
            idle_interval: std::time::Duration::from_secs(30),
        };
        let (managed_tx, managed_rx) = std::sync::mpsc::channel();
        let managed = crate::memos_cube_worker::CubeWorkerHandle::spawn(
            worker.clone(),
            "alias".into(),
            settings.clone(),
            std::sync::Arc::new(UpdateProvider),
            options(),
            move |pass| {
                let _ = managed_tx.send(pass);
            },
        )
        .unwrap();
        let pass = managed_rx
            .recv_timeout(std::time::Duration::from_secs(15))
            .unwrap();
        assert!(pass.errors.is_empty(), "{:?}", pass.errors);
        assert!(
            pass.outcomes
                .iter()
                .any(|outcome| outcome.label == "answer" && outcome.error.is_none())
        );
        managed.wake().unwrap();
        managed.shutdown().unwrap();
        // Drop owns shutdown too: no observer sender survives after it returns.
        let (drop_tx, drop_rx) = std::sync::mpsc::channel();
        let managed = crate::memos_cube_worker::CubeWorkerHandle::spawn(
            worker.clone(),
            "chat-local".into(),
            settings.clone(),
            std::sync::Arc::new(UpdateProvider),
            options(),
            move |_| {
                let _ = drop_tx.send(());
            },
        )
        .unwrap();
        drop_rx
            .recv_timeout(std::time::Duration::from_secs(15))
            .unwrap();
        drop(managed);
        while drop_rx.try_recv().is_ok() {}
        assert!(matches!(
            drop_rx.recv_timeout(std::time::Duration::from_secs(1)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        ));
        let mut readonly = worker.clone();
        readonly.context.allow_write = false;
        assert!(
            crate::memos_cube_worker::CubeWorkerHandle::spawn(
                readonly,
                "chat-local".into(),
                settings.clone(),
                std::sync::Arc::new(UpdateProvider),
                options(),
                |_| panic!("startup failure cannot observe a pass")
            )
            .is_err()
        );
        restarted
            .enqueue_cube_chat_events(&["chat-local".into()], "query", "discovered hello")
            .unwrap();
        restarted
            .enqueue_cube_chat_events(&["chat-local".into()], "answer", "discovered reply")
            .unwrap();
        let sessions = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed_sessions = sessions.clone();
        let discovered = crate::memos_cube_worker::dispatch_registered_cubes(
            &worker,
            &settings,
            std::sync::Arc::new(move |session| {
                observed_sessions
                    .lock()
                    .unwrap()
                    .push(session.as_str().to_owned());
                Ok(std::sync::Arc::new(UpdateProvider))
            }),
            30,
            10,
        )
        .unwrap();
        assert_eq!(discovered.len(), 3);
        assert!(
            discovered.iter().all(|outcome| outcome.error.is_none()),
            "{:?}",
            discovered
                .iter()
                .filter_map(|outcome| outcome.error.as_ref())
                .collect::<Vec<_>>()
        );
        assert_eq!(*sessions.lock().unwrap(), vec!["chat".to_owned()]);
        // A broken installed Cube must not starve a different registered Cube.
        let mut second_config = restarted
            .configured_cube_config("chat-local", false)
            .unwrap()
            .to_value();
        second_config["cube_id"] = serde_json::json!("chat-second");
        let second = poem_memory::memos_cube::GeneralMemCube::from_config(
            poem_config::memos_cube_config::GeneralMemCubeConfig::parse(
                &second_config,
                &Default::default(),
            )
            .unwrap(),
        )
        .unwrap();
        let second_source = directory.path().join("second-source");
        second.dump(&second_source, None).unwrap();
        restarted.cube_install_from_dir(&second_source).unwrap();
        restarted
            .enqueue_cube_chat_events(&["chat-second".into()], "answer", "other Cube reply")
            .unwrap();
        let mut broken_context = worker.context().clone();
        broken_context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryCubes".into(), serde_json::json!({"chat-local":{}}));
        let broken = MosFacade::new(broken_context, worker.session_id().clone());
        let isolated = crate::memos_cube_worker::dispatch_registered_cubes(
            &broken,
            &settings,
            std::sync::Arc::new(|_| panic!("answer-only Cube must not create model provider")),
            30,
            10,
        )
        .unwrap();
        assert!(
            isolated
                .iter()
                .any(|outcome| outcome.label == "cube_config" && outcome.error.is_some())
        );
        assert_eq!(
            isolated
                .iter()
                .filter(|outcome| outcome.label == "answer" && outcome.error.is_none())
                .count(),
            1
        );
        let access = restarted.access();
        let path = memory::persistent_memory_database_path(restarted.context());
        let logs = restarted
            .run(async move {
                SqliteMemoryStore::new(path)
                    .await?
                    .memory_events(&access, "alice", "chat-second", 0, 100)
                    .await
            })
            .unwrap();
        assert_eq!(logs.len(), 1);
        assert_eq!(
            logs[0].1["memcube_log_content"][0]["content"],
            "[Assistant] other Cube reply"
        );
        let mut redis_settings = settings.clone();
        redis_settings.transport = Some(
            serde_json::json!({"backend":"general_scheduler","config":{"use_redis_queue":true}}),
        );
        assert!(
            crate::memos_cube_worker::dispatch_registered_cubes(
                &worker,
                &redis_settings,
                std::sync::Arc::new(|_| panic!("unsupported transport cannot create provider")),
                30,
                10
            )
            .is_err()
        );
    }
    #[test]
    fn default_cube_registration_binds_canonical_scope_and_rejects_conflicts() {
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path().to_path_buf());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context.config.insert("userId".into(), "alice".into());
        let session = SessionId::new("default-registration").unwrap();
        let access = memory::memory_access_context(&context, &session);
        let path = memory::persistent_memory_database_path(&context);
        memory::run_memory_async(
            async move {
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                SqliteMemoryStore::new(path)
                    .await?
                    .ensure_memos_identity(&access)
                    .await
            },
            context.timeout,
        )
        .unwrap();
        let facade = MosFacade::new(context, session);
        let mut request = poem_config::memos_defaults::DefaultConfigRequest::new("fixture");
        request.user_id = "alice".into();
        assert!(
            facade
                .with_default_cube_registration(&request, &Default::default(), None)
                .is_err()
        );
        let endpoint = Some("http://localhost:6333");
        let (bound, mos) = facade
            .with_default_cube_registration(&request, &Default::default(), endpoint)
            .unwrap();
        assert_eq!(mos.settings.user_id, "alice");
        let config = bound
            .configured_cube_config("alice_default_cube", false)
            .unwrap();
        assert_eq!(
            config.text_mem.cube_id.as_deref(),
            Some("alice_default_cube")
        );
        assert_eq!(bound.cube_registrations().unwrap().len(), 1);
        assert!(facade.operator_cube("alice_default_cube").is_none());
        let (again, _) = bound
            .with_default_cube_registration(&request, &Default::default(), endpoint)
            .unwrap();
        assert_eq!(again.cube_registrations().unwrap().len(), 1);
        request
            .overrides
            .insert("collection_name".into(), serde_json::json!("different"));
        assert!(
            bound
                .with_default_cube_registration(&request, &Default::default(), endpoint)
                .is_err()
        );
        request.user_id = "bob".into();
        assert!(
            facade
                .with_default_cube_registration(&request, &Default::default(), endpoint)
                .is_err()
        );
        let mut readonly = bound;
        readonly.context.allow_write = false;
        request.user_id = "alice".into();
        assert!(
            readonly
                .with_default_cube_registration(&request, &Default::default(), endpoint)
                .is_err()
        );
    }
    #[test]
    fn installed_local_extraction_ingests_partial_results_and_reopens() {
        use poem_memory::memos_cube::{GeneralMemCube, MemoryType};
        use serde_json::json;
        use std::io::{BufRead, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut prompts = Vec::new();
            for output in [
                r#"[{"memory":"orchid likes sunlight"}]"#,
                r#"[{"memory":42}]"#,
            ] {
                let (socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                    .unwrap();
                let mut reader = std::io::BufReader::new(socket);
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("content-length") {
                            length = value.trim().parse().unwrap();
                        }
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                prompts.push(serde_json::from_slice::<Value>(&body).unwrap());
                let body = json!({"choices":[{"message":{"role":"assistant","content":output},"finish_reason":"stop"}]}).to_string();
                write!(reader.get_mut(), "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
            }
            prompts
        });
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &base, "fixture");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context.config.insert("userId".into(), "alice".into());
        let session = SessionId::new("local-extraction").unwrap();
        let access = memory::memory_access_context(&context, &session);
        let path = memory::persistent_memory_database_path(&context);
        memory::run_memory_async(
            async move {
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                SqliteMemoryStore::new(path)
                    .await?
                    .ensure_memos_identity(&access)
                    .await
            },
            context.timeout,
        )
        .unwrap();
        let config = poem_config::memos_cube_config::GeneralMemCubeConfig::parse(&json!({
            "user_id":"alice", "cube_id":"extract",
            "text_mem":{"backend":"naive_text","config":{"extractor_llm":{"backend":"openai","config":{
                "model_name_or_path":"fixture", "api_key":"fixture", "api_base":base,"rate_limit":{"enabled":false}
            }}}}
        }), &Default::default()).unwrap();
        let cube = GeneralMemCube::from_config(config).unwrap();
        let source = directory.path().join("source");
        cube.dump(&source, None).unwrap();
        let facade = MosFacade::new(context.clone(), session.clone());
        facade.cube_install_from_dir(&source).unwrap();
        // Validate the entire batch before contacting the model.
        assert!(
            facade
                .cube_ingest(
                    "extract",
                    MemoryType::Text,
                    &[
                        vec![json!({"role":"user","content":"valid"})],
                        vec![json!({"content":"bad"})]
                    ],
                    "conversation",
                    &Default::default(),
                    1
                )
                .is_err()
        );
        let result = facade
            .cube_ingest(
                "extract",
                MemoryType::Text,
                &[
                    vec![json!({"role":"user","content":"orchid"})],
                    vec![json!({"role":"user","content":"broken"})],
                ],
                "conversation",
                json!({"fixture_label":"fixture"}).as_object().unwrap(),
                1,
            )
            .unwrap();
        assert!(!result.complete);
        assert_eq!(
            result.ids.len(),
            1,
            "failures: {:?}",
            result.extraction.failures
        );
        assert_eq!(result.extraction.failures.len(), 1);
        assert_eq!(result.extraction.failures[0]["conversation_index"], 1);
        assert!(
            facade
                .cube_ingest(
                    "extract",
                    MemoryType::Text,
                    &[vec![json!({"role":"user","content":"forged"})]],
                    "conversation",
                    json!({"user_id":"mallory"}).as_object().unwrap(),
                    1
                )
                .is_err()
        );
        let mut readonly_context = context.clone();
        readonly_context.allow_write = false;
        let readonly = MosFacade::new(readonly_context, session.clone());
        assert!(
            readonly
                .cube_ingest(
                    "extract",
                    MemoryType::Text,
                    &[vec![json!({"role":"user","content":"readonly"})]],
                    "conversation",
                    &Default::default(),
                    1
                )
                .is_err()
        );
        drop(facade);
        let facade = MosFacade::new(context, session);
        let items = facade.cube_get_all("extract", MemoryType::Text).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, result.ids[0]);
        assert_eq!(items[0].memory, "orchid likes sunlight");
        assert_eq!(items[0].metadata["user_id"], "alice");
        assert_eq!(items[0].metadata["mem_cube_id"], "extract");
        assert_eq!(items[0].metadata["session_id"], "local-extraction");
        assert_eq!(items[0].metadata["fixture_label"], "fixture");
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        for request in requests {
            assert_eq!(request["messages"].as_array().unwrap().len(), 2);
            assert_eq!(request["messages"][0]["role"], "system");
            let system = request["messages"][0]["content"].as_str().unwrap();
            assert!(
                system.starts_with(
                    poem_agent::builtin_prompts::for_model("fixture")
                        .role
                        .trim()
                )
            );
            assert!(system.contains("Host memory_extract output contract"));
            assert!(system.contains("claude/system-prompts/"));
            assert_eq!(request["messages"][1]["role"], "user");
            assert!(
                request["messages"][1]["content"]
                    .as_str()
                    .unwrap()
                    .contains("Eiffel Tower")
            );
        }
    }
    #[test]
    fn local_cube_installation_survives_restart_mutations_and_shared_revocation() {
        use poem_memory::{
            memos::TextualMemoryItem,
            memos_cube::{GeneralMemCube, MemoryType, TextualMemory},
        };
        use serde_json::json;
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path().to_path_buf());
        context.config.insert("userId".into(), "alice".into());
        context.allow_write = true;
        let session = SessionId::new("local-install").unwrap();
        let access = memory::memory_access_context(&context, &session);
        let path = memory::persistent_memory_database_path(&context);
        let setup_access = access.clone();
        let setup_path = path.clone();
        memory::run_memory_async(
            async move {
                if let Some(parent) = setup_path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let store = SqliteMemoryStore::new(setup_path).await?;
                store.ensure_memos_identity(&setup_access).await?;
                store
                    .create_memos_user(
                        &setup_access,
                        "bob",
                        "Bob",
                        poem_db::memos_users::UserRole::User,
                    )
                    .await
            },
            context.timeout,
        )
        .unwrap();
        let config = poem_config::memos_cube_config::GeneralMemCubeConfig::parse(&json!({"user_id":"alice","cube_id":"local",
            "text_mem":{"backend":"naive_text","config":{"extractor_llm":{"backend":"ollama","config":{"model_name_or_path":"unused"}}}}}), &Default::default()).unwrap();
        let mut original = GeneralMemCube::from_config(config).unwrap();
        let mut item = TextualMemoryItem::new("original orchid memory");
        item.metadata["user_id"] = json!("alice");
        item.metadata["mem_cube_id"] = json!("local");
        original.add("alice", vec![item.clone()]).unwrap();
        let source = directory.path().join("source");
        original.dump(&source, None).unwrap();
        let facade = MosFacade::new(context.clone(), session.clone());
        assert_eq!(facade.cube_install_from_dir(&source).unwrap(), "local");
        assert_eq!(facade.cube_install_from_dir(&source).unwrap(), "local");
        let path_name = source.to_string_lossy().into_owned();
        assert_eq!(
            facade.cube_install_from_dir_as(&source, None).unwrap(),
            path_name
        );
        assert_eq!(
            facade.cube_get_all(&path_name, MemoryType::Text).unwrap(),
            vec![item.clone()]
        );
        assert_eq!(
            facade
                .cube_install_from_dir_as(&source, Some("installed-view"))
                .unwrap(),
            "installed-view"
        );
        let mut other_config = original.config().to_value();
        other_config["cube_id"] = json!("conflicting-install");
        let other = GeneralMemCube::from_config(
            poem_config::memos_cube_config::GeneralMemCubeConfig::parse(
                &other_config,
                &Default::default(),
            )
            .unwrap(),
        )
        .unwrap();
        let other_source = directory.path().join("other-source");
        other.dump(&other_source, None).unwrap();
        assert!(
            facade
                .cube_install_from_dir_as(&other_source, Some("installed-view"))
                .is_err()
        );
        assert!(
            facade
                .cube_get_all("conflicting-install", MemoryType::Text)
                .is_err()
        );
        assert_eq!(
            facade
                .cube_get_all("installed-view", MemoryType::Text)
                .unwrap(),
            vec![item.clone()]
        );
        facade.cube_unregister(&path_name).unwrap();
        facade.cube_unregister("installed-view").unwrap();
        assert_eq!(facade.cube_registrations().unwrap().len(), 1);
        assert_eq!(
            facade.cube_get_all("local", MemoryType::Text).unwrap(),
            vec![item.clone()]
        );
        drop(facade);
        // No memoryCubes operator entry or retained in-memory Cube is needed.
        let facade = MosFacade::new(context.clone(), session.clone());
        let mut changed = item.clone();
        changed.memory = "persistent updated orchid".into();
        facade
            .cube_update("local", MemoryType::Text, &item.id, changed.clone())
            .unwrap();
        assert_eq!(
            facade
                .cube_get("local", MemoryType::Text, &item.id)
                .unwrap(),
            Some(changed)
        );
        assert_eq!(
            facade
                .cube_register_as("local", None, MemoryType::Text)
                .unwrap(),
            "cube_alice"
        );
        let reopened = MosFacade::new(context.clone(), session.clone());
        assert_eq!(
            reopened
                .cube_get_all("cube_alice", MemoryType::Text)
                .unwrap()
                .len(),
            1
        );
        let mut conflicting_context = context.clone();
        conflicting_context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryCubes".into(), json!({"cube_alice":{}}));
        assert!(
            MosFacade::new(conflicting_context, session.clone())
                .cube_get_all("cube_alice", MemoryType::Text)
                .is_err()
        );
        assert_eq!(
            reopened
                .cube_search_registered(MemoryType::Text, "orchid", 10)
                .unwrap()["cube_alice"]
                .len(),
            1
        );
        reopened
            .cube_update(
                "cube_alice",
                MemoryType::Text,
                &item.id,
                reopened
                    .cube_get("cube_alice", MemoryType::Text, &item.id)
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
        assert!(reopened.cube_unregister("cube_alice").unwrap());
        assert!(
            reopened
                .cube_get_all("cube_alice", MemoryType::Text)
                .is_err()
        );
        assert_eq!(
            reopened
                .cube_get_all("local", MemoryType::Text)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            facade
                .cube_search_registered(MemoryType::Text, "orchid", 10)
                .unwrap()["local"]
                .len(),
            1
        );
        let mut workers = Vec::new();
        for index in 0..2 {
            let mut cube = facade
                .configured_cube("local", MemoryType::Text, true)
                .unwrap();
            workers.push(std::thread::spawn(move || {
                cube.add(
                    "alice",
                    vec![TextualMemoryItem::new(format!("parallel {index}"))],
                )
                .unwrap()
            }));
        }
        for worker in workers {
            worker.join().unwrap();
        }
        assert_eq!(
            facade
                .cube_get_all("local", MemoryType::Text)
                .unwrap()
                .len(),
            3
        );
        facade
            .cube_delete("local", MemoryType::Text, &[item.id.clone()])
            .unwrap();
        assert!(
            facade
                .cube_get("local", MemoryType::Text, &item.id)
                .unwrap()
                .is_none()
        );
        assert!(facade.cube_unregister("local").unwrap());
        assert!(
            facade
                .cube_search_registered(MemoryType::Text, "parallel", 10)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            facade
                .cube_get_all("local", MemoryType::Text)
                .unwrap()
                .len(),
            2
        );
        facade
            .cube_register("local", MemoryType::Text, None)
            .unwrap();
        assert!(facade.cube_install_from_dir(&source).is_err()); // Never reset mutated content.
        let grant_access = access.clone();
        let grant_path = path.clone();
        memory::run_memory_async(
            async move {
                SqliteMemoryStore::new(grant_path)
                    .await?
                    .grant_memos_cube(&grant_access, "local", "bob")
                    .await
            },
            context.timeout,
        )
        .unwrap();
        let mut shared_context = context.clone();
        shared_context.config.insert("userId".into(), "bob".into());
        let shared = MosFacade::new(shared_context, session);
        assert_eq!(
            shared
                .cube_get_all("local", MemoryType::Text)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            shared
                .cube_register_as("local", Some("shared-local"), MemoryType::Text)
                .unwrap(),
            "shared-local"
        );
        assert_eq!(
            shared
                .cube_get_all("shared-local", MemoryType::Text)
                .unwrap()
                .len(),
            2
        );
        assert!(
            shared
                .cube_delete("shared-local", MemoryType::Text, &[item.id.clone()])
                .is_err()
        );
        assert!(shared.cube_install_from_dir(&source).is_err());
        assert!(
            shared
                .cube_delete("local", MemoryType::Text, &[item.id.clone()])
                .is_err()
        );
        let cube = shared
            .configured_cube("local", MemoryType::Text, false)
            .unwrap();
        let TextualMemory::Bound(retained) = cube.text_mem().unwrap() else {
            panic!("installation must bind durable storage");
        };
        assert!(retained.add(vec![item.clone()]).is_err());
        memory::run_memory_async(
            async move {
                SqliteMemoryStore::new(path)
                    .await?
                    .revoke_memos_cube(&access, "local", "bob")
                    .await
            },
            context.timeout,
        )
        .unwrap();
        assert!(retained.get_all().is_err());
        assert!(shared.cube_get_all("local", MemoryType::Text).is_err());
        assert!(
            shared
                .cube_get_all("shared-local", MemoryType::Text)
                .is_err()
        );
        assert!(shared.cube_aliases().unwrap().is_empty());
        assert_eq!(original.get_all("alice").unwrap(), vec![item]);
    }
    #[test]
    fn facade_redis_queue_uses_typed_receipts_and_never_falls_back_to_sqlite() {
        use poem_api::memos_redis_resp::{self, Reply};
        use std::{
            io::{BufReader, Write},
            time::Duration,
        };
        fn bulk(s: &str) -> Vec<u8> {
            format!("${}\r\n{}\r\n", s.len(), s).into_bytes()
        }
        fn command(reply: Reply) -> Vec<String> {
            let Reply::Array(Some(values)) = reply else {
                panic!()
            };
            values
                .into_iter()
                .map(|v| {
                    let Reply::Bulk(Some(bytes)) = v else {
                        panic!()
                    };
                    String::from_utf8(bytes).unwrap()
                })
                .collect()
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut commands = vec![];
            let mut stream = String::new();
            let mut fields = vec![];
            for step in 0..8 {
                let (socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(socket);
                let command = command(memos_redis_resp::read_reply(&mut reader).unwrap());
                let reply = match step {
                    0 => {
                        stream = command[3].clone();
                        fields = serde_json::from_str::<Vec<String>>(&command[8]).unwrap();
                        bulk("30-0")
                    }
                    1 => b"+OK\r\n".to_vec(),
                    2 => b"*3\r\n$3\r\n0-0\r\n*0\r\n*0\r\n".to_vec(),
                    3 => b":0\r\n".to_vec(),
                    4 => b"-BUSYGROUP Consumer Group name already exists\r\n".to_vec(),
                    5 => {
                        let mut data = [
                            b"*1\r\n*2\r\n".to_vec(),
                            bulk(&stream),
                            b"*1\r\n*2\r\n".to_vec(),
                            bulk("30-0"),
                            format!("*{}\r\n", fields.len()).into_bytes(),
                        ]
                        .concat();
                        for field in &fields {
                            data.extend(bulk(field));
                        }
                        data
                    }
                    _ => b":1\r\n".to_vec(),
                };
                commands.push(command);
                reader.get_mut().write_all(&reply).unwrap();
            }
            commands
        });
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context.timeout = Duration::from_secs(3);
        context.runtime_config.project.sandbox = None;
        context.runtime_config.project.legacy_extra.insert("memoryScheduler".into(),serde_json::json!({"enabled":true,"transport":{"backend":"general_scheduler","config":{"use_redis_queue":true,"redis_config":{"host":"127.0.0.1","port":port}}}}));
        let facade = MosFacade::new(context.clone(), SessionId::new("redis-facade").unwrap());
        facade
            .remote_task_queue(TaskRequest {
                id: "facade-job".into(),
                // Single-stream fixture follows the default claim order.
                label: "add".into(),
                content: "green tea".into(),
                metadata: Value::Null,
            })
            .unwrap();
        assert!(
            facade
                .claim_tasks(
                    TaskLease {
                        token: "caller-chosen".into(),
                        lease_seconds: 30
                    },
                    1
                )
                .unwrap_err()
                .to_string()
                .contains("claim_task_batch")
        );
        assert!(
            facade
                .acknowledge_tasks(&["facade-job".into()], "caller-chosen")
                .unwrap_err()
                .to_string()
                .contains("acknowledge_task_batch")
        );
        assert!(
            facade
                .fail_tasks(&["facade-job".into()], "caller-chosen", "failed", 1)
                .unwrap_err()
                .to_string()
                .contains("invalid Redis lease receipt")
        );
        let claimed = facade.claim_task_batch(30, 1).unwrap();
        assert_eq!(claimed.tasks[0].content, "green tea");
        assert_eq!(claimed.tasks[0].redis_message_id, "30-0");
        let receipt: TaskClaimBatch =
            serde_json::from_value(serde_json::to_value(&claimed).unwrap()).unwrap();
        assert_eq!(receipt, claimed);
        let ack = facade
            .acknowledge_task_batch(&["facade-job".into()], &receipt.fencing_token)
            .unwrap();
        assert_eq!(
            ack,
            vec![TaskAcknowledgement {
                task_id: "facade-job".into(),
                acknowledged: true,
                error: None
            }]
        );
        assert!(!memory::persistent_memory_database_path(&context).exists());
        let commands = server.join().unwrap();
        assert_eq!(commands[0][0], "EVAL");
        assert_eq!(commands[5][0], "XREADGROUP");
        assert_eq!(commands[6][0], "EVAL");
        assert_eq!(commands[6][8], commands[5][3]);
        assert_eq!(commands[7][10], "completed");
    }
    #[test]
    fn remote_operations_use_the_local_facade() {
        let context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        let session = SessionId::new("memos-service-test").unwrap();
        let facade = MosFacade::new(context, session);
        // No database is provisioned in this unit test, so both calls may
        // fail with an execution error; they must never report the old
        // unsupported-remote sentinel.
        assert!(!matches!(
            facade.remote_reader(ReaderRequest { key: None }),
            Err(ServiceRuntimeError::Unsupported(_))
        ));
        assert!(!matches!(
            facade.remote_chat(ChatRequest {
                prompt: "hello".into(),
                limit: 0
            }),
            Err(ServiceRuntimeError::Unsupported(_))
        ));
    }

    #[test]
    fn typed_payloads_round_trip_as_json() {
        let request = TaskRequest {
            id: "task-1".into(),
            label: "reader".into(),
            content: "payload".into(),
            metadata: serde_json::json!({"source":"test"}),
        };
        let decoded: TaskRequest =
            serde_json::from_value(serde_json::to_value(request).unwrap()).unwrap();
        assert_eq!(decoded.id, "task-1");
        assert_eq!(decoded.metadata["source"], "test");
    }
}
