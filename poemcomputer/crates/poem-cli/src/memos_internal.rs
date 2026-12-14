//! Application-owned MemOS instance. All operations are direct Rust calls.
use crate::{CliContext, CliError, memory, memos_service_runtime::MosFacade};
use poem_config::{memos_cube_config::GeneralMemCubeConfig, memos_os_config::MosConfig};
use poem_i18n::{t, t_with_params};
use poem_memory::{memos::TextualMemoryItem, memos_cube::MemoryType};
use poem_protocol::SessionId;
use serde_json::{Value, json};

/// Owns one MOS session, its history and (when enabled) its scheduler worker.
/// No HTTP listener, loopback client or Python runtime is created.
pub struct InternalMos {
    facade: MosFacade,
    config: MosConfig,
    history: Vec<Value>,
    worker: Option<crate::memos_scheduler_runtime::DurableSchedulerWorker>,
}
impl InternalMos {
    /// Build the upstream default MOS/Cube pair and open it in the application.
    /// Uses the existing config generator; no HTTP server or Python is involved.
    pub fn open_default(
        context: CliContext,
        request: &poem_config::memos_defaults::DefaultConfigRequest,
        environment: &std::collections::BTreeMap<String, String>,
    ) -> Result<Self, CliError> {
        let (mos, cube) = request
            .runtime_configs(&context.workspace_root, environment)
            .map_err(|reason| CliError::Config { reason })?;
        Self::open_with_cubes(context, mos, vec![cube])
    }
    pub fn open(context: CliContext, config: MosConfig) -> Result<Self, CliError> {
        Self::open_with_cubes(context, config, Vec::new())
    }
    /// Bind caller-provided Cube configs and publish their persistent loaded
    /// views before starting consumption. Existing operator configs must agree.
    pub fn open_with_cubes(
        mut context: CliContext,
        config: MosConfig,
        cubes: Vec<GeneralMemCubeConfig>,
    ) -> Result<Self, CliError> {
        let invalid = |reason: String| CliError::Config { reason };
        let session = SessionId::new(&config.settings.session_id)
            .map_err(|error| invalid(error.to_string()))?;
        let access = memory::memory_access_context(&context, &session);
        if access.user_id.as_deref() != Some(config.settings.user_id.as_str()) {
            return Err(CliError::PermissionDenied);
        }
        if !(0..=10000).contains(&config.settings.top_k) {
            return Err(invalid(t("cli.memosInternal.topKRange")));
        }
        // Resolve registration slots before creating any persistent state.
        // Preference-only Cubes must not be opened through an absent text slot.
        let registrations = cubes
            .iter()
            .map(|cube| {
                let slot = if cube.text_mem.backend != "uninitialized" {
                    MemoryType::Text
                } else if cube.pref_mem.backend != "uninitialized" {
                    MemoryType::Preference
                } else if cube.act_mem.backend != "uninitialized" {
                    MemoryType::Activation
                } else {
                    return Err(invalid(t_with_params(
                        "cli.memosInternal.startupCubeNoSlot",
                        &[("cubeId", &cube.settings.cube_id)],
                    )));
                };
                Ok((cube.settings.cube_id.clone(), slot))
            })
            .collect::<Result<Vec<_>, CliError>>()?;
        let extra = &mut context.runtime_config.project.legacy_extra;
        extra.insert("memoryMode".into(), json!("memos"));
        extra.insert("memoryInternal".into(), json!(true));
        extra.insert("memoryReader".into(), config.mem_reader.to_value());
        let mut scheduler = match extra.get("memoryScheduler") {
            Some(value) if value.is_object() => value.clone(),
            Some(_) => return Err(invalid(t("cli.memosInternal.schedulerNotObject"))),
            None => json!({}),
        };
        scheduler["enabled"] = json!(config.settings.enable_mem_scheduler);
        if let Some(transport) = &config.mem_scheduler {
            scheduler["transport"] = transport.to_value();
        } else if config.settings.enable_mem_scheduler {
            return Err(invalid(t("cli.memosInternal.schedulerRequiresConfig")));
        }
        poem_config::memory_scheduler::MemorySchedulerSettings::parse(&scheduler)
            .map_err(invalid)?;
        extra.insert("memoryScheduler".into(), scheduler);
        let bindings = extra
            .entry("memoryCubes".into())
            .or_insert_with(|| json!({}));
        let bindings = bindings
            .as_object_mut()
            .ok_or_else(|| invalid(t("cli.memosInternal.memoryCubesNotObject")))?;
        for cube in &cubes {
            let id = &cube.settings.cube_id;
            let value = cube.to_value();
            if bindings.get(id).is_some_and(|existing| existing != &value) {
                return Err(invalid(t_with_params(
                    "cli.memosInternal.cubeConflict",
                    &[("id", &id.to_string())],
                )));
            }
            bindings.insert(id.clone(), value);
        }
        let path = memory::persistent_memory_database_path(&context);
        if !context.allow_write
            && (!path.is_file() || !cubes.is_empty() || config.settings.enable_mem_scheduler)
        {
            return Err(CliError::PermissionDenied);
        }
        let initialize = context.allow_write;
        let user = config.settings.user_id.clone();
        memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                if initialize {
                    store.ensure_memos_identity(&access).await?;
                }
                if !store.validate_memos_user(&access, &user).await? {
                    return Err(poem_db::DatabaseError::InvalidInput(t(
                        "cli.memosInternal.userUnavailable",
                    )));
                }
                Ok(())
            },
            context.timeout,
        )?;
        let facade = MosFacade::new(context, session);
        for (cube, slot) in registrations {
            facade.cube_register(&cube, slot, None)?;
        }
        let mut instance = Self {
            facade,
            config,
            history: Vec::new(),
            worker: None,
        };
        if instance.config.settings.enable_mem_scheduler {
            instance.start_scheduler()?;
        }
        Ok(instance)
    }
    pub fn facade(&self) -> &MosFacade {
        &self.facade
    }
    pub fn config(&self) -> &MosConfig {
        &self.config
    }
    pub fn history(&self) -> &[Value] {
        &self.history
    }
    pub fn replace_history(&mut self, history: Vec<Value>) -> Result<(), CliError> {
        if history.iter().any(|message| {
            !matches!(message["role"].as_str(), Some("user" | "assistant"))
                || !message["content"].is_string()
        }) {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosInternal.historyRequiresText"),
            });
        }
        self.history = history;
        Ok(())
    }
    pub fn clear_history(&mut self) {
        self.history.clear();
    }
    /// Wake after an operation even if it failed: it may already have queued
    /// work before a later model/backend error. Never turn a committed mutation
    /// into an apparent failure just because its consumer has exited.
    pub fn wake_scheduler(&self) {
        if let Some(worker) = &self.worker {
            if let Err(error) = worker.wake() {
                tracing::warn!(%error, "{}", t("cli.log.mosWakeFailed"));
            }
        }
    }
    pub fn scheduler_running(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
    }
    pub fn chat(&mut self, query: &str, base_prompt: Option<&str>) -> Result<String, CliError> {
        let response =
            self.facade
                .chat_with_model(&self.config, query, &mut self.history, base_prompt);
        self.wake_scheduler();
        response
    }
    pub fn search(
        &self,
        cube: &str,
        query: &str,
        top_k: usize,
        mode: &str,
    ) -> Result<Vec<TextualMemoryItem>, CliError> {
        self.facade
            .cube_search_mode(cube, MemoryType::Text, query, top_k, mode)
    }
    /// Search the instance's loaded Text and Preference slots using MOS
    /// settings and this session's current conversation history.
    pub fn search_all(
        &self,
        request: &crate::memos_service_runtime::MosSearchRequest,
    ) -> Result<crate::memos_service_runtime::MosSearchResponse, CliError> {
        self.facade
            .search_with_config(&self.config, request, &self.history)
    }
    pub fn search_context(
        &self,
        cube: &str,
        query: &str,
        top_k: usize,
        mode: &str,
        search: &poem_memory::memos_cube::SearchContext,
    ) -> Result<Vec<TextualMemoryItem>, CliError> {
        self.facade
            .cube_search_context(cube, MemoryType::Text, query, top_k, mode, search)
    }
    pub fn add(&self, cube: &str, items: Vec<TextualMemoryItem>) -> Result<Vec<String>, CliError> {
        let result = self.facade.cube_add(cube, MemoryType::Text, items);
        self.wake_scheduler();
        result
    }
    /// Extract memories using the Cube's model and persist successful results.
    /// Inspect `complete` and `extraction.failures` for partial extraction errors.
    pub fn ingest(
        &self,
        cube: &str,
        conversations: &[Vec<Value>],
        msg_type: &str,
        info: &serde_json::Map<String, Value>,
        max_workers: usize,
    ) -> Result<crate::memos_service_runtime::CubeIngestionResponse, CliError> {
        let result = self.facade.cube_ingest(
            cube,
            MemoryType::Text,
            conversations,
            msg_type,
            info,
            max_workers,
        );
        self.wake_scheduler();
        result
    }
    pub fn get(&self, cube: &str, id: &str) -> Result<Option<TextualMemoryItem>, CliError> {
        self.facade.cube_get(cube, MemoryType::Text, id)
    }
    pub fn activation_extract(
        &self,
        cube: &str,
        text: &str,
    ) -> Result<poem_memory::memos_cube::ActivationItem, CliError> {
        self.facade.cube_activation_extract(cube, text)
    }
    pub fn activation_get_all(
        &self,
        cube: &str,
    ) -> Result<Vec<poem_memory::memos_cube::ActivationItem>, CliError> {
        self.facade.cube_activation_get_all(cube)
    }
    pub fn activation_cache(
        &self,
        cube: &str,
        cache_ids: &[String],
    ) -> Result<Option<Value>, CliError> {
        self.facade.cube_activation_cache(cube, cache_ids)
    }
    pub fn activation_ingest(&self, cube: &str, text: &str) -> Result<String, CliError> {
        let result = self.facade.cube_activation_ingest(cube, text);
        self.wake_scheduler();
        result
    }
    pub fn activation_add(
        &self,
        cube: &str,
        items: Vec<poem_memory::memos_cube::ActivationItem>,
    ) -> Result<(), CliError> {
        let result = self.facade.cube_activation_add(cube, items);
        self.wake_scheduler();
        result
    }
    pub fn activation_delete(&self, cube: &str, ids: &[String]) -> Result<(), CliError> {
        let result = self.facade.cube_activation_delete(cube, ids);
        self.wake_scheduler();
        result
    }
    pub fn activation_delete_all(&self, cube: &str) -> Result<(), CliError> {
        let result = self.facade.cube_activation_delete_all(cube);
        self.wake_scheduler();
        result
    }
    pub fn activation_import(&self, cube: &str, snapshot: &Value) -> Result<(), CliError> {
        let result = self.facade.cube_activation_import(cube, snapshot);
        self.wake_scheduler();
        result
    }
    pub fn get_all(&self, cube: &str) -> Result<Vec<TextualMemoryItem>, CliError> {
        self.facade.cube_get_all(cube, MemoryType::Text)
    }
    pub fn update(&self, cube: &str, id: &str, item: TextualMemoryItem) -> Result<(), CliError> {
        let result = self.facade.cube_update(cube, MemoryType::Text, id, item);
        self.wake_scheduler();
        result
    }
    pub fn delete(&self, cube: &str, ids: &[String]) -> Result<(), CliError> {
        let result = self.facade.cube_delete(cube, MemoryType::Text, ids);
        self.wake_scheduler();
        result
    }
    /// Read normalized chat scenes without persisting the extracted memories.
    /// Use `ingest` when extraction and persistence should target a Cube.
    pub fn read_chat(
        &self,
        scenes: &Value,
        info: &serde_json::Map<String, Value>,
        mode: crate::memos_reader_factory::ChatReadMode,
        user_context: Option<&poem_memory::memos_scheduler::UserContext>,
    ) -> Result<Vec<Vec<TextualMemoryItem>>, CliError> {
        self.read_chat_with_window(scenes, info, mode, user_context, None, None)
    }
    /// Preserve the upstream caller's chat-window size and overlap overrides.
    pub fn read_chat_with_window(
        &self,
        scenes: &Value,
        info: &serde_json::Map<String, Value>,
        mode: crate::memos_reader_factory::ChatReadMode,
        user_context: Option<&poem_memory::memos_scheduler::UserContext>,
        max_tokens: Option<i64>,
        overlap: Option<i64>,
    ) -> Result<Vec<Vec<TextualMemoryItem>>, CliError> {
        let invalid = |reason| CliError::InvalidInput { reason };
        let binding = crate::memos_reader_factory::bind(self.facade.context()).map_err(invalid)?;
        let client = crate::memos_reader_factory::embedding_client(&binding).map_err(invalid)?;
        let mut info = info.clone();
        for (key, value) in [
            ("user_id", self.config.settings.user_id.as_str()),
            ("session_id", self.facade.session_id().as_str()),
        ] {
            if info
                .get(key)
                .is_some_and(|existing| !existing.is_null() && existing.as_str() != Some(value))
            {
                return Err(invalid(t_with_params(
                    "cli.memosInternal.readerDiffers",
                    &[("key", key)],
                )));
            }
            info.insert(key.into(), json!(value));
        }
        let embed = |text: &str| {
            let fail = |reason| poem_memory::SideQueryError::RequestFailed { reason };
            let mut batch = client.embed(&[text.to_owned()]).map_err(fail)?;
            if batch.vectors.len() != 1 {
                return Err(fail(t("cli.memosInternal.readerEmbeddingCountMismatch")));
            }
            let identity = json!({"model":batch.model,"endpoint":batch.endpoint,"used_backup":batch.used_backup});
            Ok((batch.vectors.remove(0), Some(identity)))
        };
        crate::memos_reader_factory::read_chat_scene_with_embedding(
            &binding,
            self.facade.session_id(),
            scenes,
            &Value::Object(info),
            user_context,
            mode,
            max_tokens,
            overlap,
            &embed,
        )
        .map_err(invalid)
    }
    /// Extract an authorized file or image into staged memories without writing them.
    pub fn read_file(
        &self,
        message: &Value,
        user_context: Option<&poem_memory::memos_scheduler::UserContext>,
    ) -> Result<Vec<TextualMemoryItem>, CliError> {
        crate::memos_reader_runtime::extract_file_fast(
            self.facade.context(),
            self.facade.session_id(),
            message,
            user_context,
        )
        .map_err(|reason| CliError::InvalidInput { reason })
    }
    /// Stage a multimodal batch using the existing Rust source and model readers.
    pub fn read_multimodal(
        &self,
        messages: &Value,
        user_context: Option<&poem_memory::memos_scheduler::UserContext>,
    ) -> Result<Vec<TextualMemoryItem>, CliError> {
        crate::memos_reader_runtime::extract_multimodal_fast(
            self.facade.context(),
            self.facade.session_id(),
            messages,
            user_context,
        )
        .map_err(|reason| CliError::InvalidInput { reason })
    }
    pub fn start_scheduler(&mut self) -> Result<(), CliError> {
        if !self.config.settings.enable_mem_scheduler {
            return Ok(());
        }
        if self.scheduler_running() {
            return Ok(());
        }
        self.stop_scheduler()?;
        // Keep the application-owned worker in lockstep with the persisted
        // scheduler settings.  The old internal entry point used fixed
        // values (30s lease/100 item batches/500ms polling), which silently
        // ignored `memoryScheduler.capacity` and `retrieval_interval` from
        // the Python-compatible configuration.
        let settings = self
            .facade
            .context()
            .runtime_config
            .project
            .legacy_extra
            .get("memoryScheduler")
            .ok_or_else(|| CliError::Config {
                reason: t("cli.memosInternal.schedulerSettingsMissing"),
            })
            .and_then(|value| {
                poem_config::memory_scheduler::MemorySchedulerSettings::parse(value)
                    .map_err(|reason| CliError::Config { reason })
            })?;
        if !settings.enabled {
            return Err(CliError::Config {
                reason: t("cli.memosInternal.schedulerDisabledRuntime"),
            });
        }
        if settings.capacity > 1000 {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosInternal.schedulerCapacityLimit"),
            });
        }
        let capacity = settings.capacity;
        let idle_ms = (settings.retrieval_interval * 1000.0).round() as u64;
        let idle_interval = std::time::Duration::from_millis(idle_ms.max(1));
        let context = self.facade.context().clone();
        self.worker = Some(
            crate::memos_scheduler_runtime::DurableSchedulerWorker::start(
                self.facade.session_id().clone(),
                30,
                capacity,
                idle_interval,
                move || Ok(context.clone()),
                |result| match result {
                    Err(error) => tracing::warn!(%error, "{}", t("cli.log.mosPassDeferred")),
                    Ok(outcomes) => {
                        for outcome in outcomes {
                            if let Some(error) = outcome.error {
                                tracing::warn!(%error, label=%outcome.label, "{}", t("cli.log.mosTaskDeferred"));
                            }
                        }
                    }
                },
            )?,
        );
        Ok(())
    }
    pub fn stop_scheduler(&mut self) -> Result<(), CliError> {
        if let Some(mut worker) = self.worker.take() {
            worker.shutdown()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_naive_startup_persists_and_reopens_without_resetting_data() {
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path());
        context.config.insert("userId".into(), "alice".into());
        context.allow_write = true;
        let mut defaults = poem_config::memos_defaults::DefaultConfigRequest::new("unused");
        defaults.user_id = "alice".into();
        let mut mos = defaults
            .mos_config(directory.path(), &Default::default())
            .unwrap();
        mos.settings.session_id = "naive-startup".into();
        mos.settings.enable_mem_scheduler = false;
        let cube = GeneralMemCubeConfig::parse(
            &json!({
                "user_id":"alice", "cube_id":"configured-local",
                "text_mem":{"backend":"naive_text","config":{
                    "extractor_llm":{"backend":"ollama","config":{"model_name_or_path":"unused"}}
                }}
            }),
            &Default::default(),
        )
        .unwrap();
        let instance =
            InternalMos::open_with_cubes(context.clone(), mos.clone(), vec![cube.clone()]).unwrap();
        let item = TextualMemoryItem::new("persistent startup fact");
        let ids = instance
            .add("configured-local", vec![item.clone()])
            .unwrap();
        assert_eq!(ids, vec![item.id.clone()]);
        drop(instance);
        let reopened =
            InternalMos::open_with_cubes(context.clone(), mos.clone(), vec![cube.clone()]).unwrap();
        assert_eq!(
            reopened.get("configured-local", &item.id).unwrap(),
            Some(item.clone())
        );
        let result = reopened
            .search_all(&crate::memos_service_runtime::MosSearchRequest {
                query: "startup".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(result.text_mem.len(), 1);
        assert_eq!(result.text_mem[0].memories, vec![item]);
        let mut changed = cube;
        changed.text_mem.memory_filename = Some("different.json".into());
        assert!(InternalMos::open_with_cubes(context, mos, vec![changed]).is_err());
        assert_eq!(reopened.get_all("configured-local").unwrap().len(), 1);
    }
}
