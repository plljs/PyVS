//! Production naive-text scheduler services over canonical, authorized SQLite records.
use poem_i18n::{t, t_with_params};
use poem_memory::{
    SideQueryProvider,
    memos::TextualMemoryItem,
    memos_memory_update::{MemoryUpdateServices, RetrievalIntent, SessionTurnServices},
};
use std::sync::Arc;
pub struct NaiveUpdateServices {
    context: crate::CliContext,
    session: poem_protocol::SessionId,
    provider: Arc<dyn SideQueryProvider>,
    user: String,
    cube: String,
    capacity: usize,
    retention: usize,
    timed: bool,
    interval: Option<f64>,
    activation: Option<(Arc<dyn crate::memos_vllm_runtime::ActivationPreloader>, f64)>,
    activation_capacity: usize,
}
pub struct UpdateOptions {
    pub top_k: usize,
    pub capacity: usize,
    pub retention: usize,
    pub retrieval_interval: f64,
    pub activation_interval: f64,
    pub activation_capacity: usize,
}
pub fn routed_update_handler(
    context: crate::CliContext,
    settings: poem_config::memory_scheduler::MemorySchedulerSettings,
    provider: impl Fn(&poem_protocol::SessionId) -> Result<Arc<dyn SideQueryProvider>, String>
    + Send
    + Sync
    + 'static,
) -> Arc<dyn poem_memory::memos_dispatcher::MessageHandler> {
    Arc::new(
        move |messages: &[poem_memory::memos_scheduler::ScheduleMessageItem]| {
            if !context.allow_write {
                return Err(t("cli.memosUpdateRuntime.requiresWrite"));
            }
            if !settings.enabled {
                return Err(t("cli.memosUpdateRuntime.schedulerDisabled"));
            }
            let mut sessions = Vec::new();
            for message in messages {
                message.validate()?;
                if message.label != "mem_update" {
                    return Err(t("cli.memosUpdateRuntime.anotherLabel"));
                }
                let session = poem_protocol::SessionId::new(message.session_id.clone())
                    .map_err(|error| error.to_string())?;
                let access = crate::memory::memory_access_context(&context, &session);
                if access.user_id.as_deref() != Some(message.user_id.as_str())
                    || access.workspace_id != message.mem_cube_id
                {
                    return Err(t("cli.memosUpdateRuntime.ownershipMismatch"));
                }
                crate::memos_scheduler_runtime::load_query_monitor(&context, &session, 1000)
                    .map_err(|error| error.to_string())?;
                sessions.push(session);
            }
            let mut results = Vec::new();
            for (message, session) in messages.iter().zip(sessions) {
                let handler =
                    configured_update_handler(&context, &session, &settings, provider(&session)?)?;
                results.push(handler.handle(std::slice::from_ref(message))?);
            }
            Ok(serde_json::json!(results))
        },
    )
}
pub fn configured_update_handler(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    settings: &poem_config::memory_scheduler::MemorySchedulerSettings,
    provider: Arc<dyn SideQueryProvider>,
) -> Result<Arc<dyn poem_memory::memos_dispatcher::MessageHandler>, String> {
    if !settings.enabled {
        return Err(t("cli.memosUpdateRuntime.schedulerDisabled"));
    }
    let activation = settings.activation_config()?;
    let enabled = activation.is_some();
    let mut services = NaiveUpdateServices::new(
        context.clone(),
        session.clone(),
        provider,
        settings.capacity,
        settings.retention,
        false,
    )?
    .with_periodic_interval(settings.retrieval_interval)?
    .with_activation_capacity(settings.activation_capacity)?;
    if let Some(config) = activation {
        services = services.with_activation(&config, settings.activation_interval)?;
    }
    Ok(Arc::new(
        poem_memory::memos_memory_update::MemoryUpdateHandler::new(
            Arc::new(services),
            settings.top_k,
            enabled,
        )?,
    ))
}
pub fn schedule_chat_answer(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    events: &[poem_protocol::QueryEvent],
) -> Result<Option<String>, crate::CliError> {
    use poem_protocol::{ContentBlock, MessageRole, QueryEvent};
    if crate::memory::memory_mode(context)? != "memos" {
        return Ok(None);
    }
    let Some(value) = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryScheduler")
        .filter(|value| !value.is_null())
    else {
        return Ok(None);
    };
    let settings = poem_config::memory_scheduler::MemorySchedulerSettings::parse(value)
        .map_err(|reason| crate::CliError::Config { reason })?;
    if !settings.enabled
        || events
            .iter()
            .any(|event| matches!(event, QueryEvent::Error { .. }))
        || !events
            .iter()
            .any(|event| matches!(event,QueryEvent::Finished{session_id} if session_id==session))
    {
        return Ok(None);
    }
    let Some(message) = events.iter().rev().find_map(|event| match event {
        QueryEvent::Message { message } if message.role == MessageRole::Assistant => Some(message),
        _ => None,
    }) else {
        return Ok(None);
    };
    if message.is_meta
        || message
            .content
            .iter()
            .any(|block| matches!(block, ContentBlock::ToolUse { .. }))
    {
        return Ok(None);
    }
    let text = message
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        return Ok(None);
    }
    crate::memos_scheduler_runtime::dispatch_answer(context, session, &text).map(Some)
}
pub fn schedule_chat_query(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    query: &str,
) -> Result<Option<String>, crate::CliError> {
    if crate::memory::memory_mode(context)? != "memos" {
        return Ok(None);
    }
    let Some(value) = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryScheduler")
        .filter(|value| !value.is_null())
    else {
        return Ok(None);
    };
    let settings = poem_config::memory_scheduler::MemorySchedulerSettings::parse(value)
        .map_err(|reason| crate::CliError::Config { reason })?;
    if !settings.enabled || query.trim().is_empty() {
        return Ok(None);
    }
    if !context.allow_write {
        return Err(crate::CliError::PermissionDenied);
    }
    let path = crate::memory::persistent_memory_database_path(context);
    let access = crate::memory::memory_access_context(context, session);
    crate::memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store.ensure_memos_identity(&access).await?;
            if store
                .memos_cube(&access, &access.workspace_id)
                .await?
                .is_none()
            {
                store
                    .create_memos_cube(&access, &access.workspace_id, "Workspace", None)
                    .await?;
            }
            Ok(())
        },
        context.timeout,
    )?;
    // Validate backend configuration before persisting work; recovery uses the shared routed registry.
    settings
        .activation_config()
        .map_err(|reason| crate::CliError::Config { reason })?;
    let access = crate::memory::memory_access_context(context, session);
    let user = access.user_id.ok_or(crate::CliError::PermissionDenied)?;
    let task_id = uuid::Uuid::now_v7().to_string();
    let message: poem_memory::memos_scheduler::ScheduleMessageItem =
        serde_json::from_value(serde_json::json!({
            "item_id":task_id,"task_id":task_id,"user_id":user,"mem_cube_id":access.workspace_id,
            "session_id":session.as_str(),"label":"query","content":query
        }))
        .map_err(|error| crate::CliError::Config {
            reason: error.to_string(),
        })?;
    crate::memos_scheduler_runtime::DurableSchedulerQueue::new(context.clone(), session.clone())
        .enqueue(&message)?;
    let update_id = format!("{task_id}:mem_update");
    let mut query_done = false;
    let mut update_done = false;
    // Bound synchronous catch-up. Pending or failed work remains recoverable in SQLite.
    for _ in 0..100 {
        let outcomes = crate::memos_scheduler_runtime::dispatch_durable_record_tasks(
            context, session, 30, 100,
        )?;
        if let Some(error) = outcomes.iter().find_map(|outcome| outcome.error.as_ref()) {
            return Err(crate::CliError::Config {
                reason: error.clone(),
            });
        }
        for outcome in &outcomes {
            query_done |= outcome.task_ids.contains(&task_id);
            update_done |= outcome.task_ids.contains(&update_id);
        }
        if query_done && update_done {
            return Ok(Some(task_id));
        }
        if outcomes.is_empty() {
            if crate::memos_scheduler_runtime::wait_for_scheduler_tasks(
                context,
                session,
                &[task_id.clone(), update_id.clone()],
            )? {
                return Ok(Some(task_id));
            }
            // Another consumer can finish query while leaving its newly submitted update
            // waiting. Re-enter dispatch instead of treating that handoff as failure.
            if crate::memos_scheduler_runtime::wait_for_scheduler_tasks(
                context,
                session,
                std::slice::from_ref(&task_id),
            )? {
                query_done = true;
                continue;
            }
            break;
        }
    }
    Err(crate::CliError::Config {
        reason: t("cli.memosUpdateRuntime.queuedLater"),
    })
}
pub fn dispatch_query_with_activation(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    query: &str,
    options: &UpdateOptions,
    activation: &poem_config::memos_cube_config::MemoryConfigFactory,
) -> Result<String, crate::CliError> {
    let provider = crate::memory::monitor_provider(context, session)?;
    let services = NaiveUpdateServices::new(
        context.clone(),
        session.clone(),
        Arc::new(provider),
        options.capacity,
        options.retention,
        false,
    )
    .and_then(|services| services.with_periodic_interval(options.retrieval_interval))
    .and_then(|services| services.with_activation(activation, options.activation_interval))
    .map_err(|reason| crate::CliError::Config { reason })?;
    let services = services
        .with_activation_capacity(options.activation_capacity)
        .map_err(|reason| crate::CliError::Config { reason })?;
    let handler = poem_memory::memos_memory_update::MemoryUpdateHandler::new(
        Arc::new(services),
        options.top_k,
        true,
    )
    .map_err(|reason| crate::CliError::Config { reason })?;
    crate::memos_scheduler_runtime::dispatch_query_with_update_handler(
        context,
        session,
        query,
        Arc::new(handler),
    )
}
/// Model provider and scheduler are shared by CLI and GUI callers.
pub fn dispatch_naive_query(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    query: &str,
    top_k: usize,
    capacity: usize,
    retention: usize,
    timed: bool,
) -> Result<String, crate::CliError> {
    let provider = crate::memory::monitor_provider(context, session)?;
    let services = Arc::new(
        NaiveUpdateServices::new(
            context.clone(),
            session.clone(),
            Arc::new(provider),
            capacity,
            retention,
            timed,
        )
        .map_err(|reason| crate::CliError::Config { reason })?,
    );
    let handler =
        poem_memory::memos_memory_update::MemoryUpdateHandler::new(services, top_k, false)
            .map_err(|reason| crate::CliError::Config { reason })?;
    crate::memos_scheduler_runtime::dispatch_query_with_update_handler(
        context,
        session,
        query,
        Arc::new(handler),
    )
}
pub fn dispatch_periodic_naive_query(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    query: &str,
    top_k: usize,
    capacity: usize,
    retention: usize,
    interval_seconds: f64,
) -> Result<String, crate::CliError> {
    let provider = crate::memory::monitor_provider(context, session)?;
    let services = NaiveUpdateServices::new(
        context.clone(),
        session.clone(),
        Arc::new(provider),
        capacity,
        retention,
        false,
    )
    .and_then(|services| services.with_periodic_interval(interval_seconds))
    .map_err(|reason| crate::CliError::Config { reason })?;
    let handler = poem_memory::memos_memory_update::MemoryUpdateHandler::new(
        Arc::new(services),
        top_k,
        false,
    )
    .map_err(|reason| crate::CliError::Config { reason })?;
    crate::memos_scheduler_runtime::dispatch_query_with_update_handler(
        context,
        session,
        query,
        Arc::new(handler),
    )
}
impl NaiveUpdateServices {
    pub fn new(
        context: crate::CliContext,
        session: poem_protocol::SessionId,
        provider: Arc<dyn SideQueryProvider>,
        capacity: usize,
        retention: usize,
        timed: bool,
    ) -> Result<Self, String> {
        if !context.allow_write || capacity == 0 {
            return Err(t("cli.memosUpdateRuntime.requiresWriteAndCapacity"));
        }
        let access = crate::memory::memory_access_context(&context, &session);
        let user = access
            .user_id
            .ok_or_else(|| t("cli.memosUpdateRuntime.requiresAuthenticatedUser"))?;
        crate::memos_scheduler_runtime::load_query_monitor(&context, &session, 1000)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            context,
            session,
            provider,
            user,
            cube: access.workspace_id,
            capacity,
            retention,
            timed,
            interval: None,
            activation: None,
            activation_capacity: 20,
        })
    }
    pub fn with_activation(
        mut self,
        config: &poem_config::memos_cube_config::MemoryConfigFactory,
        interval: f64,
    ) -> Result<Self, String> {
        if !interval.is_finite() || interval < 0.0 {
            return Err(t("cli.memosUpdateRuntime.invalidActivationInterval"));
        }
        let runtime = crate::memos_vllm_runtime::activation_from_config(&self.context, config)?;
        self.activation = Some((runtime, interval));
        Ok(self)
    }
    pub fn with_activation_capacity(mut self, capacity: usize) -> Result<Self, String> {
        if capacity == 0 {
            return Err(t("cli.memosUpdateRuntime.activationCapacity"));
        }
        self.activation_capacity = capacity;
        Ok(self)
    }
    pub fn with_periodic_interval(mut self, seconds: f64) -> Result<Self, String> {
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(t("cli.memosUpdateRuntime.invalidRetrievalInterval"));
        }
        self.interval = Some(seconds);
        Ok(self)
    }
    fn authorize(&self, user: &str, cube: &str) -> Result<(), String> {
        if user != self.user || cube != self.cube {
            return Err(t("cli.memosUpdateRuntime.scopeMismatch"));
        }
        Ok(())
    }
}
impl SessionTurnServices for NaiveUpdateServices {
    fn working_memory(&self, user: &str, cube: &str) -> Result<Vec<TextualMemoryItem>, String> {
        self.authorize(user, cube)?;
        crate::memos_scheduler_runtime::read_memory_monitor(
            &self.context,
            &self.session,
            crate::memos_scheduler_runtime::MonitorKind::Working,
            usize::MAX,
        )
        .map(|view| view.map(|view| view.memories).unwrap_or_default())
        .map_err(|error| error.to_string())
    }
    fn detect_intent(
        &self,
        queries: &[String],
        working: &[String],
    ) -> Result<RetrievalIntent, String> {
        poem_memory::memos_monitor_model::detect_intent(self.provider.as_ref(), queries, working)
            .map_err(|error| error.to_string())
    }
    fn timed_trigger(&self) -> Result<bool, String> {
        let Some(interval) = self.interval else {
            return Ok(self.timed);
        };
        let access = crate::memory::memory_access_context(&self.context, &self.session);
        let path = crate::memory::persistent_memory_database_path(&self.context);
        let user = self.user.clone();
        let cube = self.cube.clone();
        let last = crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let snapshot = store.working_monitor(&access, &user, &cube).await?;
                snapshot
                    .and_then(|(_, payload)| payload.get("last_retrieval_at").cloned())
                    .map(|value| {
                        let text = value.as_str().ok_or_else(|| {
                            poem_db::DatabaseError::InvalidInput(t(
                                "cli.memosUpdateRuntime.invalidRetrievalTimestamp",
                            ))
                        })?;
                        chrono::DateTime::parse_from_rfc3339(text)
                            .map(|time| time.with_timezone(&chrono::Utc))
                            .map_err(|_| {
                                poem_db::DatabaseError::InvalidInput(t(
                                    "cli.memosUpdateRuntime.invalidRetrievalTimestamp",
                                ))
                            })
                    })
                    .transpose()
            },
            self.context.timeout,
        )
        .map_err(|error| error.to_string())?;
        match last {
            None => Ok(true),
            Some(last) => {
                poem_memory::memos_monitor_model::timed_trigger(last, chrono::Utc::now(), interval)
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
        if limit == 0 {
            return Err(t("cli.memosUpdateRuntime.retrievalLimit"));
        }
        let entries = crate::memory::list_persistent_memories(&self.context, &self.session)
            .map_err(|error| error.to_string())?;
        let mut memory = poem_memory::memos::NaiveTextMemory::default();
        memory.add(
            entries
                .into_iter()
                .filter(|entry| entry.metadata["mem_cube_id"].as_str() == Some(cube))
                .map(|entry| {
                    let mut item = TextualMemoryItem::new(entry.value);
                    item.id = entry.id;
                    item.metadata = entry.metadata;
                    item
                }),
        )?;
        Ok(memory.search(evidence, limit))
    }
}
impl MemoryUpdateServices for NaiveUpdateServices {
    fn record_query(
        &self,
        message: &poem_memory::memos_scheduler::ScheduleMessageItem,
    ) -> Result<(), String> {
        self.authorize(&message.user_id, &message.mem_cube_id)?;
        if message.session_id != self.session.as_str() {
            return Err(t("cli.memosUpdateRuntime.sessionMismatch"));
        }
        crate::memos_scheduler_runtime::monitor_task_query(
            &self.context,
            &self.session,
            message,
            1000,
            self.provider.as_ref(),
        )
        .map_err(|error| error.to_string())
    }
    fn sync_query_monitor(&self, user: &str, cube: &str) -> Result<(), String> {
        self.authorize(user, cube)?;
        crate::memos_scheduler_runtime::load_query_monitor(&self.context, &self.session, 1000)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
    fn replace_working_memory(
        &self,
        user: &str,
        cube: &str,
        _current: &[TextualMemoryItem],
        candidates: &[TextualMemoryItem],
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.authorize(user, cube)?;
        let result = crate::memos_scheduler_runtime::replace_working_memory_with_provider(
            &self.context,
            &self.session,
            &candidates
                .iter()
                .map(|item| item.id.clone())
                .collect::<Vec<_>>(),
            self.capacity,
            self.retention,
            0.75,
            1,
            self.provider.as_ref(),
        )
        .map_err(|error| error.to_string())?;
        if !result.failures.is_empty() {
            return Err(t_with_params(
                "cli.memosUpdateRuntime.workingMemoryFilterErrors",
                &[("failures", &result.failures.join("; "))],
            ));
        }
        Ok(result.memories)
    }
    fn update_activation_memory_periodically(&self, user: &str, cube: &str) -> Result<(), String> {
        self.authorize(user, cube)?;
        let (runtime, interval) = self
            .activation
            .as_ref()
            .ok_or_else(|| t("cli.memosUpdateRuntime.noActivationBackend"))?;
        let texts = crate::memos_scheduler_runtime::update_activation_monitor(
            &self.context,
            &self.session,
            self.activation_capacity,
            self.retention,
        )
        .map_err(|error| error.to_string())?;
        crate::memos_vllm_runtime::update_activation_periodically(
            &self.context,
            &self.session,
            runtime.as_ref(),
            &texts,
            "mem_update",
            *interval,
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn production_query_hook_persists_update_when_model_configuration_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        context.runtime_config.project.legacy_extra.insert(
            "memoryScheduler".into(),
            serde_json::json!({"enabled":true}),
        );
        context.runtime_config.project.api.model = None;
        context.config.remove("userId");
        context.config.remove("accountId");
        let session = poem_protocol::SessionId::new("durable-query-hook").unwrap();
        let error = schedule_chat_query(&context, &session, "tea preference?").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("memory monitor model is not configured")
        );
        let logs = crate::memos_scheduler_runtime::read_web_log_messages(&context, &session, 0, 10)
            .unwrap();
        assert_eq!(logs.len(), 1);
        let access = crate::memory::memory_access_context(&context, &session);
        let cube = access.workspace_id.clone();
        let path = crate::memory::persistent_memory_database_path(&context);
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let tasks = store
                    .claim_scheduler_tasks(
                        &access,
                        "root",
                        &cube,
                        "recovered",
                        chrono::Utc::now().timestamp() + 31,
                        30,
                        10,
                    )
                    .await?;
                assert_eq!(tasks.len(), 1);
                assert_eq!(tasks[0]["label"], "mem_update");
                assert_eq!(tasks[0]["session_id"], "durable-query-hook");
                assert_eq!(tasks[0]["content"], "tea preference?");
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
    #[test]
    fn answer_hook_logs_final_message_once_and_skips_errors_and_deltas() {
        use poem_protocol::{Message, MessageRole, QueryEvent};
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        context.runtime_config.project.legacy_extra.insert(
            "memoryScheduler".into(),
            serde_json::json!({"enabled":true}),
        );
        context.config.remove("userId");
        context.config.remove("accountId");
        let session = poem_protocol::SessionId::new("answer-hook").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "fact",
            "tea",
            "conversation",
            None,
            serde_json::json!({"mem_cube_id":cube}),
        )
        .unwrap();
        let mut events = vec![
            QueryEvent::AssistantDelta {
                text: "partial".into(),
            },
            QueryEvent::Message {
                message: Message::text(MessageRole::Assistant, "progress"),
            },
            QueryEvent::Message {
                message: Message::text(MessageRole::Assistant, "final answer"),
            },
            QueryEvent::Finished {
                session_id: session.clone(),
            },
        ];
        assert!(
            schedule_chat_answer(&context, &session, &events)
                .unwrap()
                .is_some()
        );
        let page = crate::memos_scheduler_runtime::read_web_log_messages(&context, &session, 0, 10)
            .unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(
            page[0].1["memcube_log_content"][0]["content"],
            "[Assistant] final answer"
        );
        events.push(QueryEvent::Error {
            error_type: "provider".into(),
            message: "failed".into(),
        });
        assert!(
            schedule_chat_answer(&context, &session, &events)
                .unwrap()
                .is_none()
        );
        assert!(
            schedule_chat_answer(
                &context,
                &session,
                &[
                    QueryEvent::AssistantDelta {
                        text: "partial".into()
                    },
                    QueryEvent::Finished {
                        session_id: session.clone()
                    }
                ]
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(
            crate::memos_scheduler_runtime::read_web_log_messages(&context, &session, 0, 10)
                .unwrap()
                .len(),
            1
        );
    }
    #[test]
    fn chat_hook_is_explicitly_configured_and_checks_write_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        let session = poem_protocol::SessionId::new("chat-hook").unwrap();
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        context
            .runtime_config
            .project
            .legacy_extra
            .remove("memoryScheduler");
        assert!(
            schedule_chat_query(&context, &session, "tea?")
                .unwrap()
                .is_none()
        );
        context.runtime_config.project.legacy_extra.insert(
            "memoryScheduler".into(),
            serde_json::json!({"enabled":false}),
        );
        assert!(
            schedule_chat_query(&context, &session, "tea?")
                .unwrap()
                .is_none()
        );
        context.runtime_config.project.legacy_extra.insert(
            "memoryScheduler".into(),
            serde_json::json!({"enabled":true}),
        );
        context.allow_write = false;
        assert!(matches!(
            schedule_chat_query(&context, &session, "tea?"),
            Err(crate::CliError::PermissionDenied)
        ));
    }
    struct Provider;
    impl SideQueryProvider for Provider {
        fn query(&self, _: &str, prompt: &str) -> Result<String, poem_memory::SideQueryError> {
            Ok(if prompt.contains("Memory Reranking Task") {
                r#"{"new_order":[0],"reasoning":"tea"}"#
            } else if prompt.contains("trigger_retrieval") {
                r#"{"trigger_retrieval":true,"missing_evidences":["tea"]}"#
            } else if prompt.contains("relevant_memories") {
                r#"{"relevant_memories":[0],"filtered_count":0,"reasoning":"tea"}"#
            } else {
                r#"["tea"]"#
            }
            .into())
        }
    }
    #[test]
    fn routed_update_rejects_readonly_disabled_and_foreign_work_before_provider_creation() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        context.config.remove("userId");
        context.config.remove("accountId");
        let cube = crate::memory::memory_workspace_id(dir.path());
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"stranger","mem_cube_id":cube,"session_id":"original","label":"mem_update","content":"tea?"})).unwrap();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        for (write, enabled) in [(false, true), (true, false), (true, true)] {
            context.allow_write = write;
            let mut settings = poem_config::memory_scheduler::MemorySchedulerSettings::default();
            settings.enabled = enabled;
            let invoked = calls.clone();
            let handler = routed_update_handler(context.clone(), settings, move |_| {
                invoked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(Arc::new(Provider))
            });
            assert!(handler.handle(std::slice::from_ref(&task)).is_err());
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 0);
    }
    #[test]
    fn configured_update_handler_consumes_durable_task_into_canonical_monitor() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        context.config.remove("userId");
        context.config.remove("accountId");
        let session = poem_protocol::SessionId::new("durable-update").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let entry = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "fact",
            "tea preference",
            "conversation",
            None,
            serde_json::json!({"mem_cube_id":cube}),
        )
        .unwrap();
        let settings = poem_config::memory_scheduler::MemorySchedulerSettings::parse(
            &serde_json::json!({"enabled":true,"capacity":10,"retention":0,"retrieval_interval":0}),
        )
        .unwrap();
        let handler = routed_update_handler(context.clone(), settings, |_| Ok(Arc::new(Provider)));
        let queue = crate::memos_scheduler_runtime::DurableSchedulerQueue::new(
            context.clone(),
            session.clone(),
        );
        let task=serde_json::from_value(serde_json::json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_update","content":"tea?"})).unwrap();
        queue.enqueue(&task).unwrap();
        let recovery_session = poem_protocol::SessionId::new("recovery-session").unwrap();
        let recovering = crate::memos_scheduler_runtime::DurableSchedulerQueue::new(
            context.clone(),
            recovery_session,
        );
        let outcomes = recovering
            .dispatch_once(
                30,
                10,
                &std::collections::BTreeMap::from([("mem_update".into(), handler)]),
            )
            .unwrap();
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].error.is_none(), "{:?}", outcomes[0].error);
        let view = crate::memos_scheduler_runtime::read_memory_monitor(
            &context,
            &session,
            crate::memos_scheduler_runtime::MonitorKind::Working,
            10,
        )
        .unwrap()
        .unwrap();
        assert_eq!(view.memories[0].id, entry.id);
        assert!(queue.claim(30, 10).unwrap().messages.is_empty());
        let service = NaiveUpdateServices::new(
            context.clone(),
            session.clone(),
            Arc::new(Provider),
            10,
            0,
            false,
        )
        .unwrap();
        service.record_query(&task).unwrap();
        service.record_query(&task).unwrap();
        assert_eq!(
            crate::memos_scheduler_runtime::load_query_monitor(&context, &session, 1000)
                .unwrap()
                .keyword_counts()
                .unwrap()["tea"],
            1
        );
    }
    #[test]
    fn production_naive_services_run_through_query_dispatch_and_canonical_storage() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        context.config.remove("userId");
        context.config.remove("accountId");
        let session = poem_protocol::SessionId::new("naive-update").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let entry = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "fact",
            "tea preference",
            "conversation",
            None,
            serde_json::json!({"mem_cube_id":cube}),
        )
        .unwrap();
        let service = Arc::new(
            NaiveUpdateServices::new(
                context.clone(),
                session.clone(),
                Arc::new(Provider),
                10,
                0,
                false,
            )
            .unwrap(),
        );
        let periodic = NaiveUpdateServices::new(
            context.clone(),
            session.clone(),
            Arc::new(Provider),
            10,
            0,
            false,
        )
        .unwrap()
        .with_periodic_interval(3600.0)
        .unwrap();
        assert!(periodic.timed_trigger().unwrap());
        let handler = Arc::new(
            poem_memory::memos_memory_update::MemoryUpdateHandler::new(service.clone(), 10, false)
                .unwrap(),
        );
        crate::memos_scheduler_runtime::dispatch_query_with_update_handler(
            &context, &session, "tea?", handler,
        )
        .unwrap();
        let working = service.working_memory("root", &cube).unwrap();
        assert_eq!(working.len(), 1);
        assert_eq!(working[0].id, entry.id);
        assert!(!periodic.timed_trigger().unwrap());
        let restored = NaiveUpdateServices::new(
            context.clone(),
            session.clone(),
            Arc::new(Provider),
            10,
            0,
            false,
        )
        .unwrap()
        .with_periodic_interval(3600.0)
        .unwrap();
        assert!(!restored.timed_trigger().unwrap());
        assert!(
            restored
                .with_periodic_interval(0.0)
                .unwrap()
                .timed_trigger()
                .unwrap()
        );
        assert!(
            NaiveUpdateServices::new(
                context.clone(),
                session.clone(),
                Arc::new(Provider),
                10,
                0,
                false
            )
            .unwrap()
            .with_periodic_interval(f64::NAN)
            .is_err()
        );
        assert_eq!(
            crate::memos_scheduler_runtime::load_query_monitor(&context, &session, 1000)
                .unwrap()
                .keyword_counts()
                .unwrap()["tea"],
            1
        );
        assert!(service.search("stranger", &cube, "tea", 1).is_err());
        let mut wrong:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"root","mem_cube_id":cube,"session_id":"wrong","label":"mem_update","content":"tea"})).unwrap();
        assert!(service.record_query(&wrong).is_err());
        wrong.session_id = session.as_str().into();
        assert!(
            service
                .update_activation_memory_periodically("root", &cube)
                .is_err()
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0u8; 4096];
            loop {
                let count = socket.read(&mut buffer).unwrap();
                assert!(count > 0);
                bytes.extend_from_slice(&buffer[..count]);
                if let Some(end) = bytes.windows(4).position(|value| value == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&bytes[..end]).to_lowercase();
                    let length = headers
                        .lines()
                        .find_map(|line| {
                            line.strip_prefix("content-length:")
                                .and_then(|value| value.trim().parse::<usize>().ok())
                        })
                        .unwrap();
                    if bytes.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            let body = r#"{"choices":[{"message":{"content":"ok"}}]}"#;
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            String::from_utf8(bytes).unwrap()
        });
        let guard = poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
            .with_loopback_for_tests();
        let runtime = crate::memos_vllm_runtime::VllmRuntime::new(
            &format!("http://{address}/v1"),
            String::new(),
            "model".into(),
            guard,
        )
        .unwrap();
        let other = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "other",
            "lower priority content",
            "conversation",
            None,
            serde_json::json!({"mem_cube_id":cube}),
        )
        .unwrap();
        crate::memos_scheduler_runtime::update_working_monitor(
            &context,
            &session,
            &[entry.id.clone(), other.id],
            0,
            10,
        )
        .unwrap();
        struct SkipProvider;
        impl SideQueryProvider for SkipProvider {
            fn query(&self, _: &str, prompt: &str) -> Result<String, poem_memory::SideQueryError> {
                Ok(if prompt.contains("trigger_retrieval") {
                    r#"{"trigger_retrieval":false,"missing_evidences":[]}"#
                } else {
                    r#"["tea"]"#
                }
                .into())
            }
        }
        let mut activated = NaiveUpdateServices::new(
            context.clone(),
            session.clone(),
            Arc::new(SkipProvider),
            10,
            0,
            false,
        )
        .unwrap()
        .with_activation_capacity(1)
        .unwrap();
        activated.activation = Some((Arc::new(runtime), 3600.0));
        let handler = Arc::new(
            poem_memory::memos_memory_update::MemoryUpdateHandler::new(
                Arc::new(activated),
                10,
                true,
            )
            .unwrap(),
        );
        crate::memos_scheduler_runtime::dispatch_query_with_update_handler(
            &context, &session, "tea?", handler,
        )
        .unwrap();
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /v1/chat/completions"));
        assert!(request.contains("tea preference"));
        assert!(!request.contains("lower priority content"));
        assert_eq!(
            crate::memos_scheduler_runtime::update_activation_monitor(&context, &session, 1, 0)
                .unwrap(),
            vec!["tea preference"]
        );
        let access = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let (version, payload) = store
                    .activation_cache(&access, "root", &cube)
                    .await?
                    .unwrap();
                assert_eq!(version, 1);
                assert_eq!(
                    payload["text_memories"],
                    serde_json::json!(["tea preference"])
                );
                // Initial activation inherits working count=2; a repeated selection increments to 3.
                let (version, monitor) = store
                    .activation_monitor(&access, "root", &cube)
                    .await?
                    .unwrap();
                assert_eq!(version, 2);
                assert_eq!(monitor["memories"].as_array().unwrap().len(), 1);
                assert_eq!(monitor["memories"][0]["recording_count"], 3);
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
}
