//! UPDATE execution against the actual registered Cube, not canonical SQLite memories.
use crate::{memos_scheduler_runtime as scheduler, memos_service_runtime::MosFacade};
use poem_i18n::t;
use poem_memory::{
    SideQueryProvider,
    memos::TextualMemoryItem,
    memos_cube::MemoryType,
    memos_memory_monitor::MemoryMonitorManager,
    memos_memory_update::{MemoryUpdateServices, RetrievalIntent, SessionTurnServices},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};

/// Dispatcher groups sessions separately. Reconstruct the facade from the
/// original task session; the worker's session is not the task's identity.
pub fn routed_handler(
    facade: MosFacade,
    cube: String,
    settings: poem_config::memory_scheduler::MemorySchedulerSettings,
    provider: Arc<dyn SideQueryProvider>,
) -> Arc<dyn poem_memory::memos_dispatcher::MessageHandler> {
    routed_handler_with_factory(
        facade,
        cube,
        settings,
        Arc::new(move |_| Ok(provider.clone())),
    )
}
pub type CubeProviderFactory = Arc<
    dyn Fn(&poem_protocol::SessionId) -> Result<Arc<dyn SideQueryProvider>, String> + Send + Sync,
>;
pub fn routed_handler_with_factory(
    facade: MosFacade,
    cube: String,
    settings: poem_config::memory_scheduler::MemorySchedulerSettings,
    provider: CubeProviderFactory,
) -> Arc<dyn poem_memory::memos_dispatcher::MessageHandler> {
    Arc::new(
        move |messages: &[poem_memory::memos_scheduler::ScheduleMessageItem]| {
            use poem_memory::memos_dispatcher::MessageHandler;
            let Some(first) = messages.first() else {
                return Ok(serde_json::json!({"queries":0}));
            };
            let user =
                crate::memory::memory_access_context(facade.context(), facade.session_id()).user_id;
            for message in messages {
                message.validate()?;
                if message.label != "mem_update"
                    || message.mem_cube_id != cube
                    || Some(&message.user_id) != user.as_ref()
                    || message.session_id != first.session_id
                {
                    return Err(t("cli.memosCubeUpdate.batchMixed"));
                }
            }
            if !settings.enabled {
                return Err(t("cli.memosCubeUpdate.schedulerDisabled"));
            }
            let session = poem_protocol::SessionId::new(first.session_id.clone())
                .map_err(|error| error.to_string())?;
            let provider = provider(&session)?;
            let execution = MosFacade::new(facade.context().clone(), session);
            let activation = settings.activation_config()?;
            let services = CubeUpdateServices::new(
                execution,
                cube.clone(),
                provider,
                settings.capacity,
                settings.retention,
                settings.retrieval_interval,
                activation
                    .as_ref()
                    .map(|config| {
                        crate::memos_vllm_runtime::activation_from_config(facade.context(), config)
                    })
                    .transpose()?,
                settings.activation_interval,
                settings.activation_capacity,
            )?;
            poem_memory::memos_memory_update::MemoryUpdateHandler::new(
                Arc::new(services),
                settings.top_k,
                false,
            )?
            .handle(messages)
        },
    )
}

pub struct CubeUpdateServices {
    facade: MosFacade,
    cube: String,
    user: String,
    fingerprint: String,
    provider: Arc<dyn SideQueryProvider>,
    capacity: usize,
    retention: usize,
    interval: f64,
    activation: Option<(Arc<dyn crate::memos_vllm_runtime::ActivationPreloader>, f64)>,
    activation_capacity: usize,
    state: Mutex<Option<(u64, MemoryMonitorManager, Option<String>)>>,
}
impl CubeUpdateServices {
    pub fn new(
        facade: MosFacade,
        cube: String,
        provider: Arc<dyn SideQueryProvider>,
        capacity: usize,
        retention: usize,
        interval: f64,
        activation: Option<Arc<dyn crate::memos_vllm_runtime::ActivationPreloader>>,
        activation_interval: f64,
        activation_capacity: usize,
    ) -> Result<Self, String> {
        if !facade.context().allow_write
            || capacity == 0
            || activation_capacity == 0
            || !interval.is_finite()
            || interval < 0.0
            || !activation_interval.is_finite()
            || activation_interval < 0.0
        {
            return Err(t("cli.memosCubeUpdate.invalidConfig"));
        }
        let config = facade
            .configured_cube_config(&cube, false)
            .map_err(|e| e.to_string())?;
        let user = crate::memory::memory_access_context(facade.context(), facade.session_id())
            .user_id
            .ok_or_else(|| t("cli.memosCubeUpdate.principalMissing"))?;
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(config.to_value().to_string().as_bytes())
        );
        Ok(Self {
            facade,
            cube,
            user,
            fingerprint,
            provider,
            capacity,
            retention,
            interval,
            activation: activation.map(|runtime| (runtime, activation_interval)),
            activation_capacity,
            state: Mutex::new(None),
        })
    }
    fn authorize(&self, user: &str, cube: &str) -> Result<(), String> {
        if user != self.user || cube != self.cube {
            return Err(t("cli.memosCubeUpdate.scopeMismatch"));
        }
        let config = self
            .facade
            .configured_cube_config(cube, false)
            .map_err(|e| e.to_string())?;
        let actual = format!(
            "{:x}",
            Sha256::digest(config.to_value().to_string().as_bytes())
        );
        if actual != self.fingerprint {
            return Err(t("cli.memosCubeUpdate.configChanged"));
        }
        Ok(())
    }
    fn fresh(&self, item: &TextualMemoryItem) -> Result<TextualMemoryItem, String> {
        let current = self
            .facade
            .cube_get(&self.cube, MemoryType::Text, &item.id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| t("cli.memosCubeUpdate.sourceDeleted"))?;
        if current.to_dict_checked()? != item.to_dict_checked()? {
            return Err(t("cli.memosCubeUpdate.sourceChanged"));
        }
        Ok(current)
    }
}
impl SessionTurnServices for CubeUpdateServices {
    fn working_memory(&self, user: &str, cube: &str) -> Result<Vec<TextualMemoryItem>, String> {
        self.authorize(user, cube)?;
        let access =
            crate::memory::memory_access_context(self.facade.context(), self.facade.session_id());
        let path = crate::memory::persistent_memory_database_path(self.facade.context());
        let user = user.to_owned();
        let cube = cube.to_owned();
        let snapshot = crate::memory::run_memory_async(
            async move {
                poem_db::sqlite_async::SqliteMemoryStore::new(path)
                    .await?
                    .working_monitor(&access, &user, &cube)
                    .await
            },
            self.facade.context().timeout,
        )
        .map_err(|e| e.to_string())?;
        let (version, mut manager, last) = match snapshot {
            Some((version, payload)) => {
                if payload["cube_runtime_fingerprint"].as_str() != Some(self.fingerprint.as_str()) {
                    return Err(t("cli.memosCubeUpdate.monitorOtherSource"));
                }
                let last = payload["last_retrieval_at"].as_str().map(str::to_owned);
                let manager: MemoryMonitorManager =
                    serde_json::from_value(payload).map_err(|e| e.to_string())?;
                (version, manager, last)
            }
            None => (
                0,
                MemoryMonitorManager {
                    user_id: self.user.clone(),
                    mem_cube_id: self.cube.clone(),
                    memories: Vec::new(),
                    max_capacity: Some(self.capacity),
                },
                None,
            ),
        };
        if manager.user_id != self.user || manager.mem_cube_id != self.cube {
            return Err(t("cli.memosCubeUpdate.monitorScopeMismatch"));
        }
        // Resolve live records; remove deleted entries and refresh edited sources.
        let mut refreshed = Vec::new();
        for mut monitor in manager.memories {
            let item = monitor
                .tree_memory_item
                .as_ref()
                .ok_or_else(|| t("cli.memosCubeUpdate.monitorSourceMissing"))?;
            if let Some(current) = self
                .facade
                .cube_get(&self.cube, MemoryType::Text, &item.id)
                .map_err(|e| e.to_string())?
            {
                monitor.memory_text = current.memory.clone();
                monitor.tree_memory_item_mapping_key =
                    poem_memory::memos_memory_monitor::mapping_key(&current.memory);
                monitor.tree_memory_item = Some(current);
                refreshed.push(monitor);
            }
        }
        manager.memories = refreshed;
        let items = manager
            .sorted(true)?
            .into_iter()
            .filter_map(|item| item.tree_memory_item)
            .collect();
        *self
            .state
            .lock()
            .map_err(|_| t("cli.memosCubeUpdate.stateLockPoisoned"))? =
            Some((version, manager, last));
        Ok(items)
    }
    fn detect_intent(
        &self,
        queries: &[String],
        working: &[String],
    ) -> Result<RetrievalIntent, String> {
        poem_memory::memos_monitor_model::detect_intent(self.provider.as_ref(), queries, working)
            .map_err(|e| e.to_string())
    }
    fn timed_trigger(&self) -> Result<bool, String> {
        let state = self
            .state
            .lock()
            .map_err(|_| t("cli.memosCubeUpdate.stateLockPoisoned"))?;
        let (_, _, last) = state
            .as_ref()
            .ok_or_else(|| t("cli.memosCubeUpdate.monitorNotLoaded"))?;
        match last {
            None => Ok(true),
            Some(last) => {
                let last = chrono::DateTime::parse_from_rfc3339(last)
                    .map_err(|e| e.to_string())?
                    .with_timezone(&chrono::Utc);
                poem_memory::memos_monitor_model::timed_trigger(
                    last,
                    chrono::Utc::now(),
                    self.interval,
                )
            }
        }
    }
    fn search(
        &self,
        user: &str,
        cube: &str,
        evidence: &str,
        limit: usize,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.authorize(user, cube)?;
        self.facade
            .cube_search(cube, MemoryType::Text, evidence, limit)
            .map_err(|e| e.to_string())
    }
}
impl MemoryUpdateServices for CubeUpdateServices {
    fn record_query(
        &self,
        message: &poem_memory::memos_scheduler::ScheduleMessageItem,
    ) -> Result<(), String> {
        self.authorize(&message.user_id, &message.mem_cube_id)?;
        scheduler::monitor_cube_task_query(
            self.facade.context(),
            self.facade.session_id(),
            message,
            1000,
            self.provider.as_ref(),
        )
        .map_err(|e| e.to_string())
    }
    fn sync_query_monitor(&self, user: &str, cube: &str) -> Result<(), String> {
        self.authorize(user, cube)?;
        scheduler::load_cube_query_monitor(
            self.facade.context(),
            self.facade.session_id(),
            cube,
            1000,
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    }
    fn replace_working_memory(
        &self,
        user: &str,
        cube: &str,
        _current: &[TextualMemoryItem],
        candidates: &[TextualMemoryItem],
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.authorize(user, cube)?;
        let (version, mut manager, _) = self
            .state
            .lock()
            .map_err(|_| t("cli.memosCubeUpdate.stateLockPoisoned"))?
            .clone()
            .ok_or_else(|| t("cli.memosCubeUpdate.monitorNotLoaded"))?;
        let original = manager
            .sorted(true)?
            .into_iter()
            .filter_map(|item| item.tree_memory_item)
            .collect::<Vec<_>>();
        for item in original.iter().chain(candidates) {
            self.fresh(item)?;
        }
        let query = scheduler::load_cube_query_monitor(
            self.facade.context(),
            self.facade.session_id(),
            cube,
            1000,
        )
        .map_err(|e| e.to_string())?;
        let ranked = poem_memory::memos_memory_selection::process_and_rerank(
            self.provider.as_ref(),
            &query.queries_with_timesort(true)?,
            &original,
            candidates,
            self.capacity,
            0.75,
            1,
        );
        let filtered = poem_memory::memos_memory_selection::filter_unrelated(
            self.provider.as_ref(),
            &query.queries_with_timesort(true)?,
            &ranked.memories,
        );
        if !ranked.failures.is_empty() || filtered.failure.is_some() {
            return Err(t("cli.memosCubeUpdate.filterFailed"));
        }
        let incoming = poem_memory::memos_memory_monitor::transform(
            &filtered.memories,
            &query.keyword_counts()?,
        )?;
        manager.max_capacity = Some(self.capacity);
        manager.update(&incoming, self.retention)?;
        let items = manager
            .sorted(true)?
            .into_iter()
            .filter_map(|item| item.tree_memory_item)
            .collect::<Vec<_>>();
        for item in &items {
            self.fresh(item)?;
        }
        self.authorize(user, cube)?;
        let events =
            poem_memory::memos_working_log::replacement_event(&original, &items, user, cube)
                .into_iter()
                .collect::<Vec<_>>();
        let mut payload = serde_json::to_value(&manager).map_err(|e| e.to_string())?;
        payload["cube_runtime_fingerprint"] = Value::String(self.fingerprint.clone());
        payload["last_retrieval_at"] = serde_json::json!(chrono::Utc::now().to_rfc3339());
        let access =
            crate::memory::memory_access_context(self.facade.context(), self.facade.session_id());
        let path = crate::memory::persistent_memory_database_path(self.facade.context());
        let user = user.to_owned();
        let cube = cube.to_owned();
        crate::memory::run_memory_async(
            async move {
                // These records belong to the actual Cube backend. Do not pass fake
                // canonical SQLite MemoryEntry snapshots to its source validator.
                poem_db::sqlite_async::SqliteMemoryStore::new(path)
                    .await?
                    .replace_working_monitor_with_events(
                        &access, &user, &cube, version, &payload, None, &events,
                    )
                    .await
            },
            self.facade.context().timeout,
        )
        .map_err(|e| e.to_string())?;
        Ok(items)
    }
    fn update_activation_memory_periodically(&self, user: &str, cube: &str) -> Result<(), String> {
        self.authorize(user, cube)?;
        let Some((runtime, interval)) = &self.activation else {
            return Err(t("cli.memosCubeUpdate.activationNotConfigured"));
        };
        let texts = crate::memos_scheduler_runtime::update_activation_monitor(
            self.facade.context(),
            self.facade.session_id(),
            self.activation_capacity,
            self.retention,
        )
        .map_err(|error| error.to_string())?;
        crate::memos_vllm_runtime::update_activation_periodically(
            self.facade.context(),
            self.facade.session_id(),
            runtime.as_ref(),
            &texts,
            "mem_update",
            *interval,
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
    }
}
