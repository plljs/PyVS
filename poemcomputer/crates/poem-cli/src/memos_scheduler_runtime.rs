//! Shared native scheduler persistence adapter, used by either frontend kernel.
use poem_db::{MemoryAccessContext, sqlite_async::SqliteMemoryStore};
use poem_i18n::{t, t_with_params};
use poem_memory::{memos_dispatcher::TaskTracker, memos_scheduler::ScheduleMessageItem};
use std::{path::PathBuf, time::Duration};

pub struct WorkingReplacement {
    pub memories: Vec<poem_memory::memos::TextualMemoryItem>,
    pub failures: Vec<String>,
}
/// Frontend-independent durable queue adapter. Each claim gets a fresh fencing token.
pub struct DurableSchedulerQueue {
    context: crate::CliContext,
    session: poem_protocol::SessionId,
    cube: Option<String>,
}
pub struct ClaimedSchedulerTasks {
    pub token: String,
    pub messages: Vec<ScheduleMessageItem>,
}
pub(crate) fn cancelled_task_ids(
    handler: &dyn poem_memory::memos_dispatcher::MessageHandler,
    claimed: &ClaimedSchedulerTasks,
) -> Result<std::collections::BTreeSet<String>, String> {
    let ids = handler.cancelled_tasks(&claimed.messages)?;
    let unique = ids
        .iter()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    if unique.len() != ids.len()
        || unique.iter().any(|id| {
            !claimed
                .messages
                .iter()
                .any(|message| message.item_id == *id)
        })
    {
        return Err(t("cli.memosSchedulerRuntime.cancelOutsideBatch"));
    }
    Ok(unique)
}
#[derive(Debug, serde::Serialize)]
pub struct DurableDispatchOutcome {
    pub label: String,
    pub task_ids: Vec<String>,
    pub result: Option<serde_json::Value>,
    pub error: Option<String>,
}
pub fn scheduler_scope_key(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
) -> String {
    let access = crate::memory::memory_access_context(context, session);
    format!(
        "{:?}",
        (
            crate::memory::persistent_memory_database_path(context),
            access.workspace_id,
            access.user_id
        )
    )
}
/// Reload all persisted runtime settings together, retaining session-local ownership.
pub fn reload_scheduler_context(
    mut context: crate::CliContext,
) -> Result<crate::CliContext, crate::CliError> {
    context.runtime_config = poem_config::load_runtime_config(
        &context.workspace_root,
        None,
        poem_config::EnvConfig::from_map(&std::env::vars().collect()),
        context.runtime_config_overrides.clone(),
    )
    .map_err(|error| crate::CliError::Config {
        reason: t_with_params(
            "cli.memosSchedulerRuntime.reloadFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    crate::memos_local_services::apply_local_services_config(&mut context);
    // A persisted permission change must not be shadowed by a stale session mode.
    context.config.remove("permissionMode");
    context.config.remove("permission_mode");
    Ok(context)
}
/// Observe tasks claimed by another consumer without stealing their live leases.
pub fn wait_for_scheduler_tasks(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    ids: &[String],
) -> Result<bool, crate::CliError> {
    if ids.is_empty() || ids.len() > 1000 {
        return Err(crate::CliError::InvalidInput {
            reason: t("cli.memosSchedulerRuntime.invalidWaitBatch"),
        });
    }
    let started = std::time::Instant::now();
    loop {
        let access = crate::memory::memory_access_context(context, session);
        let user = access
            .user_id
            .clone()
            .ok_or(crate::CliError::PermissionDenied)?;
        let cube = access.workspace_id.clone();
        let path = crate::memory::persistent_memory_database_path(context);
        let ids = ids.to_vec();
        let statuses = crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                store
                    .scheduler_task_statuses(
                        &access,
                        &user,
                        &cube,
                        &ids,
                        chrono::Utc::now().timestamp(),
                    )
                    .await
            },
            context.timeout,
        )?;
        if statuses.iter().all(|status| {
            status
                .as_ref()
                .is_some_and(|value| value["status"] == "completed")
        }) {
            return Ok(true);
        }
        if let Some(error) = statuses
            .iter()
            .filter_map(|status| status.as_ref())
            .find(|value| value["status"] == "failed")
        {
            return Err(crate::CliError::Config {
                reason: error["error"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| t("cli.memosSchedulerRuntime.taskFailed")),
            });
        }
        if !statuses.iter().any(|status| {
            status
                .as_ref()
                .is_some_and(|value| value["status"] == "in_progress")
        }) || started.elapsed() >= context.timeout
        {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
/// Blocking durable consumer. The owner supplies fresh configuration on every pass.
/// A disconnected control channel stops the consumer; running handlers finish first.
pub fn run_durable_record_tasks(
    session: &poem_protocol::SessionId,
    lease_seconds: i64,
    limit: usize,
    idle_interval: Duration,
    control: &std::sync::mpsc::Receiver<DurableWorkerControl>,
    context: impl FnMut() -> Result<crate::CliContext, crate::CliError>,
    observe: impl FnMut(Result<Vec<DurableDispatchOutcome>, crate::CliError>),
) -> Result<(), crate::CliError> {
    run_durable_record_tasks_scoped(
        session,
        lease_seconds,
        limit,
        idle_interval,
        control,
        context,
        observe,
        None,
    )
}
/// Host principal Cube allowlist is applied on every discovery pass. None uses
/// the operator's full registration set; an empty list consumes nothing.
pub fn run_durable_record_tasks_scoped(
    session: &poem_protocol::SessionId,
    lease_seconds: i64,
    limit: usize,
    idle_interval: Duration,
    control: &std::sync::mpsc::Receiver<DurableWorkerControl>,
    mut context: impl FnMut() -> Result<crate::CliContext, crate::CliError>,
    mut observe: impl FnMut(Result<Vec<DurableDispatchOutcome>, crate::CliError>),
    allowed_cubes: Option<&[String]>,
) -> Result<(), crate::CliError> {
    if lease_seconds < 3 || limit == 0 || limit > 1000 || idle_interval.is_zero() {
        return Err(crate::CliError::InvalidInput {
            reason: t("cli.memosSchedulerRuntime.invalidWorkerLease"),
        });
    }
    let mut bound_scope = None;
    let mut last_publication_recovery: Option<std::time::Instant> = None;
    let mut cube_cursor = crate::memos_cube_worker::CubeDispatchCursor::default();
    let mut legacy_turn = false;
    loop {
        loop {
            match control.try_recv() {
                Ok(DurableWorkerControl::Stop)
                | Err(std::sync::mpsc::TryRecvError::Disconnected) => return Ok(()),
                Ok(DurableWorkerControl::Wake) => continue,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
            }
        }
        let result = context().and_then(|context| {
            let access = crate::memory::memory_access_context(&context, session);
            let workspace_cube = access.workspace_id.clone();
            let scope = (
                crate::memory::persistent_memory_database_path(&context),
                access.workspace_id,
                access.user_id,
            );
            if let Some(bound) = &bound_scope {
                if bound != &scope {
                    return Err(crate::CliError::Config {
                        reason: t("cli.memosSchedulerRuntime.scopeChanged"),
                    });
                }
            } else {
                bound_scope = Some(scope);
            }
            if crate::memory::memory_mode(&context)? != "memos" {
                return Ok(Vec::new());
            }
            if allowed_cubes.is_none()
                && last_publication_recovery
                    .is_none_or(|last| last.elapsed() >= Duration::from_secs(30))
            {
                last_publication_recovery = Some(std::time::Instant::now());
                if let Err(error) = recover_skill_publications(&context, session) {
                    tracing::warn!(%error,"{}", t("cli.log.skillPublicationRecoveryDeferred"));
                }
            }
            let Some(value) = context
                .runtime_config
                .project
                .legacy_extra
                .get("memoryScheduler")
                .filter(|value| !value.is_null())
            else {
                return Ok(Vec::new());
            };
            let settings = poem_config::memory_scheduler::MemorySchedulerSettings::parse(value)
                .map_err(|reason| crate::CliError::Config { reason })?;
            if !settings.enabled {
                return Ok(Vec::new());
            }
            let facade =
                crate::memos_service_runtime::MosFacade::new(context.clone(), session.clone());
            let provider_context = context.clone();
            let include_legacy = allowed_cubes.is_none_or(|cubes| cubes.contains(&workspace_cube));
            let legacy_budget = if include_legacy {
                limit / 2 + usize::from(legacy_turn && limit % 2 != 0)
            } else {
                0
            };
            legacy_turn = !legacy_turn;
            let cube_budget = limit - legacy_budget;
            let mut outcomes = if cube_budget == 0 {
                Vec::new()
            } else {
                crate::memos_cube_worker::dispatch_registered_cubes_with_cursor(
                    &facade,
                    &settings,
                    std::sync::Arc::new(move |source_session| {
                        crate::memory::monitor_provider(&provider_context, source_session)
                            .map(|provider| {
                                std::sync::Arc::new(provider)
                                    as std::sync::Arc<dyn poem_memory::SideQueryProvider>
                            })
                            .map_err(|error| error.to_string())
                    }),
                    lease_seconds,
                    cube_budget,
                    allowed_cubes,
                    &mut cube_cursor,
                )?
            };
            if legacy_budget != 0 {
                if let Err(error) = crate::memos_structure_runtime::enqueue_periodic_optimization(
                    &context,
                    session,
                    &settings,
                    chrono::Utc::now().timestamp(),
                ) {
                    outcomes.push(DurableDispatchOutcome {
                        label: "periodic_optimization".into(),
                        task_ids: Vec::new(),
                        result: None,
                        error: Some(error.to_string()),
                    });
                }
                match dispatch_durable_record_tasks(&context, session, lease_seconds, legacy_budget)
                {
                    Ok(legacy) => outcomes.extend(legacy),
                    Err(error) => outcomes.push(DurableDispatchOutcome {
                        label: "workspace_dispatch".into(),
                        task_ids: Vec::new(),
                        result: None,
                        error: Some(error.to_string()),
                    }),
                }
            }
            Ok(outcomes)
        });
        let caught_up = result.as_ref().is_ok_and(|outcomes| {
            !outcomes.is_empty() && outcomes.iter().all(|outcome| outcome.error.is_none())
        });
        observe(result);
        if caught_up {
            continue;
        }
        match control.recv_timeout(idle_interval) {
            Ok(DurableWorkerControl::Stop)
            | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            Ok(DurableWorkerControl::Wake) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub enum DurableWorkerControl {
    Wake,
    Stop,
}

fn recover_skill_publications(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
) -> Result<usize, crate::CliError> {
    if !context.allow_write {
        return Ok(0);
    }
    let access = crate::memory::memory_access_context(context, session);
    let cube = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubeScope")
        .and_then(|v| v["mem_cube_id"].as_str())
        .unwrap_or(&access.workspace_id)
        .to_owned();
    let path = crate::memory::persistent_memory_database_path(context);
    // Recovery is read/repair of existing state, never first-use initialization
    // while a scheduler is disabled or before its scope has been established.
    if !path.is_file() {
        return Ok(0);
    }
    let owned = context.clone();
    crate::memory::run_memory_async(
        async move {
            let store = SqliteMemoryStore::new(path).await?;
            crate::memos_skill_files::recover_publications_for_context(
                &store,
                owned,
                access,
                cube,
                chrono::Utc::now()
                    .timestamp()
                    .saturating_sub(crate::memos_skill_files::PUBLICATION_RECOVERY_GRACE_SECONDS),
            )
            .await
            .map_err(poem_db::DatabaseError::InvalidInput)
        },
        context.timeout,
    )
}
/// Owns the native consumer thread. Explicit shutdown joins and returns worker failures.
pub struct DurableSchedulerWorker {
    control: Option<std::sync::mpsc::SyncSender<DurableWorkerControl>>,
    thread: Option<std::thread::JoinHandle<Result<(), crate::CliError>>>,
}
impl DurableSchedulerWorker {
    pub fn start(
        session: poem_protocol::SessionId,
        lease_seconds: i64,
        limit: usize,
        idle_interval: Duration,
        context: impl FnMut() -> Result<crate::CliContext, crate::CliError> + Send + 'static,
        observe: impl FnMut(Result<Vec<DurableDispatchOutcome>, crate::CliError>) + Send + 'static,
    ) -> Result<Self, crate::CliError> {
        Self::start_scoped(
            session,
            lease_seconds,
            limit,
            idle_interval,
            context,
            observe,
            None,
        )
    }
    pub fn start_scoped(
        session: poem_protocol::SessionId,
        lease_seconds: i64,
        limit: usize,
        idle_interval: Duration,
        context: impl FnMut() -> Result<crate::CliContext, crate::CliError> + Send + 'static,
        observe: impl FnMut(Result<Vec<DurableDispatchOutcome>, crate::CliError>) + Send + 'static,
        allowed_cubes: Option<Vec<String>>,
    ) -> Result<Self, crate::CliError> {
        if lease_seconds < 3 || limit == 0 || limit > 1000 || idle_interval.is_zero() {
            return Err(crate::CliError::InvalidInput {
                reason: t("cli.memosSchedulerRuntime.invalidWorkerLease"),
            });
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("memos-durable-scheduler".into())
            .spawn(move || {
                run_durable_record_tasks_scoped(
                    &session,
                    lease_seconds,
                    limit,
                    idle_interval,
                    &rx,
                    context,
                    observe,
                    allowed_cubes.as_deref(),
                )
            })
            .map_err(|error| crate::CliError::Config {
                reason: t_with_params(
                    "cli.memosSchedulerRuntime.startFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
        Ok(Self {
            control: Some(tx),
            thread: Some(thread),
        })
    }
    pub fn wake(&self) -> Result<(), crate::CliError> {
        match self
            .control
            .as_ref()
            .ok_or_else(|| crate::CliError::Config {
                reason: t("cli.memosSchedulerRuntime.stopped"),
            })?
            .try_send(DurableWorkerControl::Wake)
        {
            Ok(()) | Err(std::sync::mpsc::TrySendError::Full(_)) => Ok(()),
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => Err(crate::CliError::Config {
                reason: t("cli.memosSchedulerRuntime.workerExited"),
            }),
        }
    }
    pub fn is_finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(|thread| thread.is_finished())
    }
    pub fn shutdown(&mut self) -> Result<(), crate::CliError> {
        if let Some(control) = self.control.take() {
            let _ = control.try_send(DurableWorkerControl::Stop);
        }
        if let Some(thread) = self.thread.take() {
            thread.join().map_err(|_| crate::CliError::Config {
                reason: t("cli.memosSchedulerRuntime.workerPanicked"),
            })??;
        }
        Ok(())
    }
}
impl Drop for DurableSchedulerWorker {
    fn drop(&mut self) {
        if let Err(error) = self.shutdown() {
            eprintln!("{error}");
        }
    }
}
struct ConfiguredPreferenceAddServices {
    context: crate::CliContext,
}
impl poem_memory::memos_pref_add_handler::PreferenceAddServices
    for ConfiguredPreferenceAddServices
{
    fn extract_and_add(
        &self,
        task: &ScheduleMessageItem,
        messages: &[serde_json::Value],
        info: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Vec<String>, String> {
        let session = poem_protocol::SessionId::new(task.session_id.clone())
            .map_err(|error| error.to_string())?;
        let access = crate::memory::memory_access_context(&self.context, &session);
        if access.user_id.as_deref() != Some(task.user_id.as_str())
            || access.workspace_id != task.mem_cube_id
        {
            return Err(t("cli.memosSchedulerRuntime.preferenceOwnership"));
        }
        let user_context = serde_json::to_value(&task.user_context)
            .map_err(|error| error.to_string())?
            .as_object()
            .cloned()
            .unwrap_or_default();
        let result = crate::memory::extract_configured_preferences(
            &self.context,
            &session,
            &[messages.to_vec()],
            &task.timestamp,
            info,
            &user_context,
        )
        .map_err(|error| error.to_string())?;
        if !result.extraction_failures.is_empty()
            || !result.storage_failures.is_empty()
            || result.vector_sync_failure.is_some()
            || result.change_log_failure.is_some()
        {
            return Err(t_with_params(
                "cli.memosSchedulerRuntime.preferencePartialFailure",
                &[
                    ("extraction", &result.extraction_failures.len().to_string()),
                    ("storage", &result.storage_failures.len().to_string()),
                    ("vector", &result.vector_sync_failure.is_some().to_string()),
                    ("log", &result.change_log_failure.is_some().to_string()),
                ],
            ));
        }
        Ok(result.persisted_ids)
    }
}
/// Production canonical-record/log handlers, including durable query follow-up submission.
pub fn dispatch_durable_record_tasks(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    lease_seconds: i64,
    limit: usize,
) -> Result<Vec<DurableDispatchOutcome>, crate::CliError> {
    if !context.allow_write {
        return Err(crate::CliError::PermissionDenied);
    }
    crate::memos_postgres_runtime::flush_configured_organization_outboxes(context)
        .map_err(|reason| crate::CliError::Config { reason })?;
    crate::memos_polardb_cube::flush_configured_organization_outboxes(context)
        .map_err(|reason| crate::CliError::Config { reason })?;
    let access = crate::memory::memory_access_context(context, session);
    let cube = access.workspace_id.clone();
    let services = std::sync::Arc::new(
        SqliteAddServices::new(
            crate::memory::persistent_memory_database_path(context),
            access,
            cube,
            context.timeout,
        )
        .and_then(|services| services.with_context(context))
        .map_err(|reason| crate::CliError::Config { reason })?,
    );
    let mut handlers = std::collections::BTreeMap::<
        String,
        std::sync::Arc<dyn poem_memory::memos_dispatcher::MessageHandler>,
    >::new();
    handlers.insert(
        "add".into(),
        std::sync::Arc::new(poem_memory::memos_add_handler::AddMessageHandler::new(
            services.clone(),
        )),
    );
    let query = poem_memory::memos_conversation_handler::QueryMessageHandler::new(services.clone());
    handlers.insert(
        "query".into(),
        std::sync::Arc::new(move |messages: &[ScheduleMessageItem]| query.handle_durable(messages)),
    );
    handlers.insert(
        "answer".into(),
        std::sync::Arc::new(
            poem_memory::memos_conversation_handler::AnswerMessageHandler::new(services),
        ),
    );
    handlers.insert(
        "pref_add".into(),
        std::sync::Arc::new(
            poem_memory::memos_pref_add_handler::PreferenceAddHandler::new(std::sync::Arc::new(
                ConfiguredPreferenceAddServices {
                    context: context.clone(),
                },
            )),
        ),
    );
    handlers.insert(
        "mem_read".into(),
        std::sync::Arc::new(poem_memory::memos_mem_read::MemReadHandler::new(
            std::sync::Arc::new(crate::memos_reader_runtime::CanonicalReaderServices::new(
                context.clone(),
            )),
        )),
    );
    // Local feedback consumer: preserve and persist the complete feedback
    // record even when no remote LLM/embedder graph runtime is configured.
    // This mirrors the durable part of Python's FeedbackMessageHandler and
    // prevents accepted mem_feedback jobs from remaining unconsumed.
    let feedback_context = context.clone();
    handlers.insert(
        poem_memory::memos_scheduler::MEM_FEEDBACK_TASK_LABEL.into(),
        std::sync::Arc::new(move |messages: &[ScheduleMessageItem]| {
            let mut results = Vec::with_capacity(messages.len());
            for message in messages {
                let payload = poem_memory::memos_scheduler::FeedbackTaskPayload::from_content(
                    &message.content,
                )?;
                let session_name = payload
                    .session_id
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or(&message.session_id);
                let session = poem_protocol::SessionId::new(session_name)
                    .map_err(|error| error.to_string())?;
                let access = crate::memory::memory_access_context(&feedback_context, &session);
                if access.user_id.as_deref() != Some(message.user_id.as_str())
                    || access.workspace_id != message.mem_cube_id
                {
                    return Err(t("cli.memosSchedulerRuntime.feedbackScope"));
                }
                results.push(crate::memos_feedback_runtime::process_feedback_task(
                    &feedback_context,
                    message,
                )?);
            }
            Ok(serde_json::Value::Array(results))
        }),
    );
    handlers.insert(
        "graph_add".into(),
        std::sync::Arc::new(crate::memos_graph_add_runtime::GraphAddHandler::new(
            context.clone(),
        )),
    );
    handlers.insert(
        "graph_optimize".into(),
        std::sync::Arc::new(
            crate::memos_structure_runtime::StructureOptimizeHandler::new(context.clone()),
        ),
    );
    let tree_context = context.clone();
    let postgres_context = context.clone();
    handlers.insert(
        "polardb_organize".into(),
        std::sync::Arc::new(crate::memos_polardb_cube::OrganizationHandler(
            context.clone(),
        )),
    );
    handlers.insert(
        "polardb_optimize".into(),
        std::sync::Arc::new(crate::memos_polardb_cube::OrganizationHandler(
            context.clone(),
        )),
    );
    handlers.insert(
        "postgres_optimize".into(),
        std::sync::Arc::new(crate::memos_postgres_runtime::OptimizationHandler(
            context.clone(),
        )),
    );
    handlers.insert(
        "postgres_organize".into(),
        std::sync::Arc::new(move |messages: &[ScheduleMessageItem]| {
            crate::memos_postgres_runtime::handle_organization_tasks(&postgres_context, messages)
        }),
    );
    let optimize_context = context.clone();
    handlers.insert(
        "tree_optimize".into(),
        std::sync::Arc::new(move |messages: &[ScheduleMessageItem]| {
            crate::memos_tree_runtime::handle_organization_tasks(&optimize_context, messages)
        }),
    );
    handlers.insert(
        "tree_organize".into(),
        std::sync::Arc::new(move |messages: &[ScheduleMessageItem]| {
            crate::memos_tree_runtime::handle_organization_tasks(&tree_context, messages)
        }),
    );
    handlers.insert(
        "mem_organize".into(),
        std::sync::Arc::new(poem_memory::memos_mem_organize::MemOrganizeHandler::new(
            std::sync::Arc::new(crate::memos_reader_runtime::CanonicalReaderServices::new(
                context.clone(),
            )),
        )),
    );
    if let Some(value) = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryScheduler")
        .filter(|value| !value.is_null())
    {
        let settings = poem_config::memory_scheduler::MemorySchedulerSettings::parse(value)
            .map_err(|reason| crate::CliError::Config { reason })?;
        if settings.enabled {
            let provider_context = context.clone();
            let update = crate::memos_update_runtime::routed_update_handler(
                context.clone(),
                settings,
                move |source_session| {
                    crate::memory::monitor_provider(&provider_context, source_session)
                        .map(|provider| {
                            std::sync::Arc::new(provider)
                                as std::sync::Arc<dyn poem_memory::SideQueryProvider>
                        })
                        .map_err(|error| error.to_string())
                },
            );
            handlers.insert("mem_update".into(), update);
        }
    }
    DurableSchedulerQueue::new(context.clone(), session.clone()).dispatch_registered(
        lease_seconds,
        limit,
        &handlers,
    )
}
impl DurableSchedulerQueue {
    pub fn new(context: crate::CliContext, session: poem_protocol::SessionId) -> Self {
        Self {
            context,
            session,
            cube: None,
        }
    }
    /// Bind the configured queue to a registered Cube while retaining its workspace.
    /// Database operations recheck actual user/Cube authorization on each call.
    pub fn for_cube(
        context: crate::CliContext,
        session: poem_protocol::SessionId,
        cube: String,
    ) -> Result<Self, crate::CliError> {
        if cube.trim().is_empty() {
            return Err(crate::CliError::InvalidInput {
                reason: t("cli.memosSchedulerRuntime.emptyCube"),
            });
        }
        Ok(Self {
            context,
            session,
            cube: Some(cube),
        })
    }
    fn cube_id(&self, access: &MemoryAccessContext) -> String {
        self.cube
            .clone()
            .unwrap_or_else(|| access.workspace_id.clone())
    }
    fn validate_redis_receipt(&self, token: &str) -> Result<(), crate::CliError> {
        if crate::memos_redis_scheduler::runtime_config(&self.context)?.is_some() {
            crate::memos_redis_scheduler::validate_receipt_scope(token, self.cube.as_deref())?;
        }
        Ok(())
    }
    /// Consume durable work through registered native handlers, preserving group isolation.
    /// Errors are reported per group so one failing label does not hide other outcomes.
    pub fn dispatch_once(
        &self,
        lease_seconds: i64,
        limit: usize,
        handlers: &std::collections::BTreeMap<
            String,
            std::sync::Arc<dyn poem_memory::memos_dispatcher::MessageHandler>,
        >,
    ) -> Result<Vec<DurableDispatchOutcome>, crate::CliError> {
        self.dispatch_filtered(lease_seconds, limit, handlers, None)
    }
    pub fn dispatch_registered(
        &self,
        lease_seconds: i64,
        limit: usize,
        handlers: &std::collections::BTreeMap<
            String,
            std::sync::Arc<dyn poem_memory::memos_dispatcher::MessageHandler>,
        >,
    ) -> Result<Vec<DurableDispatchOutcome>, crate::CliError> {
        self.dispatch_filtered(
            lease_seconds,
            limit,
            handlers,
            Some(handlers.keys().cloned().collect()),
        )
    }
    fn dispatch_filtered(
        &self,
        lease_seconds: i64,
        limit: usize,
        handlers: &std::collections::BTreeMap<
            String,
            std::sync::Arc<dyn poem_memory::memos_dispatcher::MessageHandler>,
        >,
        labels: Option<Vec<String>>,
    ) -> Result<Vec<DurableDispatchOutcome>, crate::CliError> {
        if lease_seconds < 3 {
            return Err(crate::CliError::InvalidInput {
                reason: t("cli.memosSchedulerRuntime.leaseTooShort"),
            });
        }
        let claimed = self.claim_filtered(lease_seconds, limit, labels)?;
        let mut groups =
            std::collections::BTreeMap::<(String, String), Vec<ScheduleMessageItem>>::new();
        let waiting = std::sync::Mutex::new(
            claimed
                .messages
                .iter()
                .map(|message| message.item_id.clone())
                .collect::<std::collections::HashSet<_>>(),
        );
        for message in claimed.messages {
            groups
                .entry((message.label.clone(), message.session_id.clone()))
                .or_default()
                .push(message);
        }
        let policy =
            poem_memory::memos_scheduler_orchestrator::SchedulerOrchestrator::registered_defaults();
        let mut groups = groups.into_iter().collect::<Vec<_>>();
        groups.sort_by(|(left, _), (right, _)| {
            policy
                .get_task_priority(&left.0)
                .cmp(&policy.get_task_priority(&right.0))
                .then_with(|| left.cmp(right))
        });
        let (stop_tx, stop_rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let waiting_ref = &waiting;
            let token = &claimed.token;
            let heartbeat = scope.spawn(move || -> Result<(), String> {
                loop {
                    match stop_rx.recv_timeout(Duration::from_secs((lease_seconds / 3) as u64)) {
                        Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                            return Ok(());
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            let ids = waiting_ref
                                .lock()
                                .map_err(|_| t("cli.memosSchedulerRuntime.waitLockPoisoned"))?;
                            for id in ids.iter() {
                                if !self
                                    .renew(id, token, lease_seconds)
                                    .map_err(|error| error.to_string())?
                                {
                                    return Err(t("cli.memosSchedulerRuntime.waitLeaseLost"));
                                }
                            }
                        }
                    }
                }
            });
            let mut outcomes = Vec::new();
            for ((label, _session), messages) in groups {
                {
                    let mut ids = waiting.lock().map_err(|_| crate::CliError::Config {
                        reason: t("cli.memosSchedulerRuntime.waitLockPoisoned"),
                    })?;
                    for message in &messages {
                        ids.remove(&message.item_id);
                    }
                }
                let task_ids = messages
                    .iter()
                    .map(|message| message.item_id.clone())
                    .collect();
                let group = ClaimedSchedulerTasks {
                    token: claimed.token.clone(),
                    messages,
                };
                let missing = |_: &[ScheduleMessageItem]| {
                    Err(t_with_params(
                        "cli.memosSchedulerRuntime.noHandler",
                        &[("label", label.as_str())],
                    ))
                };
                let handler: &dyn poem_memory::memos_dispatcher::MessageHandler = handlers
                    .get(&label)
                    .map(|handler| handler.as_ref())
                    .unwrap_or(&missing);
                match self.execute_claimed(&group, lease_seconds, handler) {
                    Ok(result) => outcomes.push(DurableDispatchOutcome {
                        label,
                        task_ids,
                        result: Some(result),
                        error: None,
                    }),
                    Err(error) => outcomes.push(DurableDispatchOutcome {
                        label,
                        task_ids,
                        result: None,
                        error: Some(error.to_string()),
                    }),
                }
            }
            let _ = stop_tx.send(());
            heartbeat
                .join()
                .unwrap_or_else(|_| Err(t("cli.memosSchedulerRuntime.waitHeartbeatPanicked")))
                .map_err(|reason| crate::CliError::Config { reason })?;
            Ok(outcomes)
        })
    }
    pub fn enqueue(&self, message: &ScheduleMessageItem) -> Result<(), crate::CliError> {
        if let Some(queue) = crate::memos_redis_scheduler::runtime_queue_scoped(
            &self.context,
            &self.session,
            &message.label,
            self.cube.as_deref(),
        )? {
            return queue.enqueue(message).map(|_| ());
        }
        if !self.context.allow_write {
            return Err(crate::CliError::PermissionDenied);
        }
        message
            .validate()
            .map_err(|reason| crate::CliError::InvalidInput { reason })?;
        let access = crate::memory::memory_access_context(&self.context, &self.session);
        if message.session_id != self.session.as_str()
            || message.mem_cube_id != self.cube_id(&access)
        {
            return Err(crate::CliError::PermissionDenied);
        }
        let payload =
            serde_json::to_value(message).map_err(|error| crate::CliError::InvalidInput {
                reason: error.to_string(),
            })?;
        let path = crate::memory::persistent_memory_database_path(&self.context);
        crate::memory::run_memory_async(
            async move {
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let store = SqliteMemoryStore::new(path).await?;
                store.enqueue_scheduler_task(&access, &payload).await
            },
            self.context.timeout,
        )
    }
    pub fn claim(
        &self,
        lease_seconds: i64,
        limit: usize,
    ) -> Result<ClaimedSchedulerTasks, crate::CliError> {
        self.claim_filtered(lease_seconds, limit, None)
    }
    fn claim_filtered(
        &self,
        lease_seconds: i64,
        limit: usize,
        labels: Option<Vec<String>>,
    ) -> Result<ClaimedSchedulerTasks, crate::CliError> {
        if !self.context.allow_write {
            return Err(crate::CliError::PermissionDenied);
        }
        if let Some(claimed) = crate::memos_redis_scheduler::runtime_claim_for_cube(
            &self.context,
            &self.session,
            self.cube.as_deref(),
            labels.clone(),
            lease_seconds,
            limit,
        )? {
            return Ok(claimed);
        }
        let access = crate::memory::memory_access_context(&self.context, &self.session);
        let user = access
            .user_id
            .clone()
            .ok_or(crate::CliError::PermissionDenied)?;
        let cube = self.cube_id(&access);
        let path = crate::memory::persistent_memory_database_path(&self.context);
        let token = uuid::Uuid::new_v4().to_string();
        let lease_token = token.clone();
        let policy =
            poem_memory::memos_scheduler_orchestrator::SchedulerOrchestrator::registered_defaults();
        let priorities = ["query", "answer", "add"]
            .into_iter()
            .map(|label| (label.to_string(), policy.get_task_priority(label) as u8))
            .collect::<std::collections::BTreeMap<_, _>>();
        let payloads = crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                store
                    .claim_scheduler_tasks_with_priorities(
                        &access,
                        &user,
                        &cube,
                        &lease_token,
                        chrono::Utc::now().timestamp(),
                        lease_seconds,
                        limit,
                        labels.as_deref(),
                        Some(&priorities),
                    )
                    .await
            },
            self.context.timeout,
        )?;
        let messages = payloads
            .into_iter()
            .map(|payload| {
                let message: ScheduleMessageItem =
                    serde_json::from_value(payload).map_err(|error| {
                        crate::CliError::InvalidInput {
                            reason: error.to_string(),
                        }
                    })?;
                message
                    .validate()
                    .map_err(|reason| crate::CliError::InvalidInput { reason })?;
                Ok(message)
            })
            .collect::<Result<Vec<_>, crate::CliError>>()?;
        Ok(ClaimedSchedulerTasks { token, messages })
    }
    pub fn request_cancellation(&self, id: &str) -> Result<bool, crate::CliError> {
        if !self.context.allow_write {
            return Err(crate::CliError::PermissionDenied);
        }
        if let Some(cancelled) =
            crate::memos_redis_scheduler::runtime_request_cancellation_for_cube(
                &self.context,
                &self.session,
                self.cube.as_deref(),
                id,
            )?
        {
            return Ok(cancelled);
        }
        let access = crate::memory::memory_access_context(&self.context, &self.session);
        let user = access
            .user_id
            .clone()
            .ok_or(crate::CliError::PermissionDenied)?;
        let cube = self.cube_id(&access);
        let path = crate::memory::persistent_memory_database_path(&self.context);
        let id = id.to_owned();
        let payload_access = access.clone();
        let payload_user = user.clone();
        let payload_cube = cube.clone();
        let payload_path = path.clone();
        let payload_id = id.clone();
        let payload = crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(payload_path).await?;
                store
                    .scheduler_cancellation_payload(
                        &payload_access,
                        &payload_user,
                        &payload_cube,
                        &payload_id,
                    )
                    .await
            },
            self.context.timeout,
        )?;
        if let Some(payload) = payload {
            let message: ScheduleMessageItem =
                serde_json::from_value(payload).map_err(|e| crate::CliError::InvalidInput {
                    reason: e.to_string(),
                })?;
            if message.item_id != id || message.mem_cube_id != cube || message.user_id != user {
                return Err(crate::CliError::PermissionDenied);
            }
            crate::memos_postgres_runtime::fence_scheduler_cancellation(&self.context, &message)
                .map_err(|reason| crate::CliError::InvalidInput { reason })?;
        }
        crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                store
                    .request_scheduler_cancellation(
                        &access,
                        &user,
                        &cube,
                        &id,
                        chrono::Utc::now().timestamp(),
                    )
                    .await
            },
            self.context.timeout,
        )
    }
    pub fn cancel_claimed(&self, id: &str, token: &str) -> Result<bool, crate::CliError> {
        if !self.context.allow_write {
            return Err(crate::CliError::PermissionDenied);
        }
        self.validate_redis_receipt(token)?;
        if let Some(cancelled) = crate::memos_redis_scheduler::runtime_cancel_claimed(
            &self.context,
            &self.session,
            id,
            token,
        )? {
            return Ok(cancelled);
        }
        let access = crate::memory::memory_access_context(&self.context, &self.session);
        let user = access
            .user_id
            .clone()
            .ok_or(crate::CliError::PermissionDenied)?;
        let cube = self.cube_id(&access);
        let path = crate::memory::persistent_memory_database_path(&self.context);
        let id = id.to_owned();
        let token = token.to_owned();
        crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                store
                    .cancel_claimed_scheduler_tasks(
                        &access,
                        &user,
                        &cube,
                        &[id],
                        &token,
                        chrono::Utc::now().timestamp(),
                    )
                    .await
            },
            self.context.timeout,
        )
    }
    pub fn acknowledge(&self, id: &str, token: &str) -> Result<bool, crate::CliError> {
        self.validate_redis_receipt(token)?;
        if let Some(acknowledged) = crate::memos_redis_scheduler::runtime_acknowledge(
            &self.context,
            &self.session,
            id,
            token,
        )? {
            return Ok(acknowledged);
        }
        if !self.context.allow_write {
            return Err(crate::CliError::PermissionDenied);
        }
        let access = crate::memory::memory_access_context(&self.context, &self.session);
        let user = access
            .user_id
            .clone()
            .ok_or(crate::CliError::PermissionDenied)?;
        let cube = self.cube_id(&access);
        let path = crate::memory::persistent_memory_database_path(&self.context);
        let id = id.to_string();
        let token = token.to_string();
        crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                store
                    .acknowledge_scheduler_task(
                        &access,
                        &user,
                        &cube,
                        &id,
                        &token,
                        chrono::Utc::now().timestamp(),
                    )
                    .await
            },
            self.context.timeout,
        )
    }
    pub fn renew(
        &self,
        id: &str,
        token: &str,
        lease_seconds: i64,
    ) -> Result<bool, crate::CliError> {
        self.validate_redis_receipt(token)?;
        if let Some(renewed) =
            crate::memos_redis_scheduler::runtime_renew(&self.context, &self.session, id, token)?
        {
            return Ok(renewed);
        }
        if !self.context.allow_write {
            return Err(crate::CliError::PermissionDenied);
        }
        let access = crate::memory::memory_access_context(&self.context, &self.session);
        let user = access
            .user_id
            .clone()
            .ok_or(crate::CliError::PermissionDenied)?;
        let cube = self.cube_id(&access);
        let path = crate::memory::persistent_memory_database_path(&self.context);
        let id = id.to_string();
        let token = token.to_string();
        crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                store
                    .renew_scheduler_task(
                        &access,
                        &user,
                        &cube,
                        &id,
                        &token,
                        chrono::Utc::now().timestamp(),
                        lease_seconds,
                    )
                    .await
            },
            self.context.timeout,
        )
    }
    /// Execute a homogeneous claimed group with automatic renewal and fenced completion.
    /// Handler side effects must be retry-safe: lease loss cannot undo external effects.
    pub fn execute_claimed(
        &self,
        claimed: &ClaimedSchedulerTasks,
        lease_seconds: i64,
        handler: &dyn poem_memory::memos_dispatcher::MessageHandler,
    ) -> Result<serde_json::Value, crate::CliError> {
        self.validate_redis_receipt(&claimed.token)?;
        if crate::memos_redis_scheduler::runtime_config(&self.context)?.is_some() {
            return crate::memos_redis_scheduler::runtime_execute(
                &self.context,
                &self.session,
                claimed,
                lease_seconds,
                handler,
            );
        }
        if !self.context.allow_write {
            return Err(crate::CliError::PermissionDenied);
        }
        let failure = |reason: String| crate::CliError::Config { reason };
        if lease_seconds < 3 || claimed.messages.is_empty() {
            return Err(failure(t("cli.memosSchedulerRuntime.claimedRequiresLease")));
        }
        let access = crate::memory::memory_access_context(&self.context, &self.session);
        let first = &claimed.messages[0];
        for message in &claimed.messages {
            message.validate().map_err(failure)?;
            if message.user_id != first.user_id
                || message.mem_cube_id != self.cube_id(&access)
                || message.label != first.label
                || access.user_id.as_deref() != Some(message.user_id.as_str())
            {
                return Err(crate::CliError::PermissionDenied);
            }
        }
        let payloads = claimed
            .messages
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| failure(error.to_string()))?;
        let path = crate::memory::persistent_memory_database_path(&self.context);
        let user = first.user_id.clone();
        let cube = self.cube_id(&access);
        let token = claimed.token.clone();
        let valid = crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                store
                    .renew_scheduler_tasks_with_payloads(
                        &access,
                        &user,
                        &cube,
                        &payloads,
                        &token,
                        chrono::Utc::now().timestamp(),
                        lease_seconds,
                    )
                    .await
            },
            self.context.timeout,
        )?;
        if !valid {
            return Err(failure(t(
                "cli.memosSchedulerRuntime.leaseLostOrPayloadChanged",
            )));
        }
        let (stop_tx, stop_rx) = std::sync::mpsc::channel();
        let (result, heartbeat) = std::thread::scope(|scope| {
            let worker = scope.spawn(move || -> Result<(), String> {
                loop {
                    match stop_rx.recv_timeout(Duration::from_secs((lease_seconds / 3) as u64)) {
                        Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                            return Ok(());
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            for message in &claimed.messages {
                                if !self
                                    .renew(&message.item_id, &claimed.token, lease_seconds)
                                    .map_err(|error| error.to_string())?
                                {
                                    return Err(t(
                                        "cli.memosSchedulerRuntime.leaseLostDuringExecution",
                                    ));
                                }
                            }
                        }
                    }
                }
            });
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                handler.handle(&claimed.messages)
            }))
            .unwrap_or_else(|_| Err(t("cli.memosSchedulerRuntime.handlerPanicked")));
            let _ = stop_tx.send(());
            (
                result,
                worker
                    .join()
                    .unwrap_or_else(|_| Err(t("cli.memosSchedulerRuntime.heartbeatPanicked"))),
            )
        });
        heartbeat.map_err(failure)?;
        let cancelled = cancelled_task_ids(handler, claimed).map_err(failure)?;
        if !cancelled.is_empty() {
            let access = crate::memory::memory_access_context(&self.context, &self.session);
            let user = first.user_id.clone();
            let cube = self.cube_id(&access);
            let path = crate::memory::persistent_memory_database_path(&self.context);
            let ids = cancelled.iter().cloned().collect::<Vec<_>>();
            let token = claimed.token.clone();
            let recorded = crate::memory::run_memory_async(
                async move {
                    let store = SqliteMemoryStore::new(path).await?;
                    store
                        .cancel_claimed_scheduler_tasks(
                            &access,
                            &user,
                            &cube,
                            &ids,
                            &token,
                            chrono::Utc::now().timestamp(),
                        )
                        .await
                },
                self.context.timeout,
            )?;
            if !recorded {
                return Err(failure(t(
                    "cli.memosSchedulerRuntime.leaseLostBeforeCancel",
                )));
            }
            if cancelled.len() == claimed.messages.len() {
                return Ok(serde_json::json!({"cancelled_tasks":cancelled}));
            }
        }
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                let access = crate::memory::memory_access_context(&self.context, &self.session);
                let user = first.user_id.clone();
                let cube = self.cube_id(&access);
                let path = crate::memory::persistent_memory_database_path(&self.context);
                let ids = claimed
                    .messages
                    .iter()
                    .filter(|message| !cancelled.contains(&message.item_id))
                    .map(|message| message.item_id.clone())
                    .collect::<Vec<_>>();
                let token = claimed.token.clone();
                let recorded_error = error.clone();
                let recorded = crate::memory::run_memory_async(
                    async move {
                        let store = SqliteMemoryStore::new(path).await?;
                        store
                            .fail_scheduler_tasks(
                                &access,
                                &user,
                                &cube,
                                &ids,
                                &token,
                                &recorded_error,
                                chrono::Utc::now().timestamp(),
                                lease_seconds,
                            )
                            .await
                    },
                    self.context.timeout,
                )?;
                return Err(failure(if recorded {
                    error
                } else {
                    t_with_params(
                        "cli.memosSchedulerRuntime.leaseLostBeforeRecord",
                        &[("error", &error.to_string())],
                    )
                }));
            }
        };
        let access = crate::memory::memory_access_context(&self.context, &self.session);
        let user = first.user_id.clone();
        let cube = self.cube_id(&access);
        let path = crate::memory::persistent_memory_database_path(&self.context);
        let ids = claimed
            .messages
            .iter()
            .filter(|message| !cancelled.contains(&message.item_id))
            .map(|message| message.item_id.clone())
            .collect::<Vec<_>>();
        let token = claimed.token.clone();
        let acknowledged = crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                store
                    .acknowledge_scheduler_tasks(
                        &access,
                        &user,
                        &cube,
                        &ids,
                        &token,
                        chrono::Utc::now().timestamp(),
                    )
                    .await
            },
            self.context.timeout,
        )?;
        if !acknowledged {
            return Err(failure(t("cli.memosSchedulerRuntime.leaseLostBeforeAck")));
        }
        Ok(result)
    }
}
#[derive(Debug, Clone, Copy)]
pub enum MonitorKind {
    Working,
    Activation,
}
#[derive(Debug, serde::Serialize)]
pub struct MonitorInfo {
    pub user_id: String,
    pub mem_cube_id: String,
    pub version: u64,
    pub memory_count: usize,
    pub max_capacity: Option<usize>,
    pub top_memories: Vec<String>,
}
pub struct MonitorView {
    pub info: MonitorInfo,
    pub memories: Vec<poem_memory::memos::TextualMemoryItem>,
}
/// Read current durable monitor state, resolving bodies through canonical access checks.
pub fn read_memory_monitor(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    kind: MonitorKind,
    top_k: usize,
) -> Result<Option<MonitorView>, crate::CliError> {
    let access = crate::memory::memory_access_context(context, session);
    let user = access
        .user_id
        .clone()
        .ok_or(crate::CliError::PermissionDenied)?;
    let cube = access.workspace_id.clone();
    let path = crate::memory::persistent_memory_database_path(context);
    crate::memory::run_memory_async(
        async move {
            use poem_db::MemoryStore;
            use poem_memory::memos_memory_monitor::MemoryMonitorManager;
            let store = SqliteMemoryStore::new(path).await?;
            let snapshot = match kind {
                MonitorKind::Working => store.working_monitor(&access, &user, &cube).await?,
                MonitorKind::Activation => store.activation_monitor(&access, &user, &cube).await?,
            };
            let Some((version, payload)) = snapshot else {
                return Ok(None);
            };
            let mut manager: MemoryMonitorManager =
                serde_json::from_value(payload).map_err(|_| {
                    poem_db::DatabaseError::InvalidInput(t(
                        "cli.memosSchedulerRuntime.invalidMemoryMonitor",
                    ))
                })?;
            if manager.user_id != user || manager.mem_cube_id != cube {
                return Err(poem_db::DatabaseError::InvalidInput(t(
                    "cli.memosSchedulerRuntime.memoryMonitorScope",
                )));
            }
            let entries = store
                .list_memories_authorized(&access)
                .await?
                .into_iter()
                .filter(|entry| entry.metadata["mem_cube_id"].as_str() == Some(&cube))
                .map(|entry| (entry.id.clone(), entry))
                .collect::<std::collections::HashMap<_, _>>();
            let mut memories = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for monitor in manager
                .sorted(true)
                .map_err(poem_db::DatabaseError::InvalidInput)?
            {
                if let Some(entry) = monitor
                    .tree_memory_item
                    .as_ref()
                    .and_then(|item| entries.get(&item.id))
                {
                    if !seen.insert(entry.id.clone()) {
                        continue;
                    }
                    let mut item = poem_memory::memos::TextualMemoryItem::new(entry.value.clone());
                    item.id = entry.id.clone();
                    item.metadata = entry.metadata.clone();
                    memories.push(item);
                }
            }
            let memory_count = memories.len();
            memories.truncate(top_k);
            let info = MonitorInfo {
                user_id: user,
                mem_cube_id: cube,
                version,
                memory_count,
                max_capacity: manager.max_capacity,
                top_memories: memories.iter().map(|item| item.memory.clone()).collect(),
            };
            Ok(Some(MonitorView { info, memories }))
        },
        context.timeout,
    )
}
/// Maintain an independent activation monitor with canonical snapshots and version CAS.
pub fn update_activation_monitor(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    capacity: usize,
    retention: usize,
) -> Result<Vec<String>, crate::CliError> {
    if !context.allow_write {
        return Err(crate::CliError::PermissionDenied);
    }
    if capacity == 0 {
        return Err(crate::CliError::InvalidInput {
            reason: t("cli.memosSchedulerRuntime.activationCapacity"),
        });
    }
    let access = crate::memory::memory_access_context(context, session);
    let user = access
        .user_id
        .clone()
        .ok_or(crate::CliError::PermissionDenied)?;
    let cube = access.workspace_id.clone();
    let path = crate::memory::persistent_memory_database_path(context);
    crate::memory::run_memory_async(
        async move {
            use poem_db::MemoryStore;
            use poem_memory::memos_memory_monitor::{MemoryMonitorManager, mapping_key};
            let invalid = |reason: &str| poem_db::DatabaseError::InvalidInput(reason.into());
            let store = SqliteMemoryStore::new(path).await?;
            let working = store.working_monitor(&access, &user, &cube).await?;
            let working_version = working.as_ref().map(|(version, _)| *version).unwrap_or(0);
            let mut working = match working {
                Some((_, payload)) => serde_json::from_value::<MemoryMonitorManager>(payload)
                    .map_err(|_| invalid(&t("cli.memosSchedulerRuntime.invalidWorkingMonitor")))?,
                None => MemoryMonitorManager {
                    user_id: user.clone(),
                    mem_cube_id: cube.clone(),
                    memories: Vec::new(),
                    max_capacity: Some(capacity),
                },
            };
            let previous = store.activation_monitor(&access, &user, &cube).await?;
            let version = previous.as_ref().map(|(version, _)| *version).unwrap_or(0);
            let mut activation = match previous {
                Some((_, payload)) => serde_json::from_value::<MemoryMonitorManager>(payload)
                    .map_err(|_| {
                        invalid(&t("cli.memosSchedulerRuntime.invalidActivationMonitor"))
                    })?,
                None => MemoryMonitorManager {
                    user_id: user.clone(),
                    mem_cube_id: cube.clone(),
                    memories: Vec::new(),
                    max_capacity: Some(capacity),
                },
            };
            if [&working, &activation]
                .iter()
                .any(|manager| manager.user_id != user || manager.mem_cube_id != cube)
            {
                return Err(invalid(&t("cli.memosSchedulerRuntime.activationOwnership")));
            }
            let snapshots = store
                .list_memories_authorized(&access)
                .await?
                .into_iter()
                .filter(|entry| entry.metadata["mem_cube_id"].as_str() == Some(&cube))
                .collect::<Vec<_>>();
            for manager in [&mut working, &mut activation] {
                manager.memories.retain_mut(|monitor| {
                    let Some(entry) = monitor
                        .tree_memory_item
                        .as_ref()
                        .and_then(|item| snapshots.iter().find(|entry| entry.id == item.id))
                    else {
                        return false;
                    };
                    let mut item = poem_memory::memos::TextualMemoryItem::new(entry.value.clone());
                    item.id = entry.id.clone();
                    item.metadata = entry.metadata.clone();
                    monitor.memory_text = entry.value.clone();
                    monitor.tree_memory_item_mapping_key = mapping_key(&entry.value);
                    monitor.tree_memory_item = Some(item);
                    true
                });
            }
            let selected = working
                .sorted(true)
                .map_err(poem_db::DatabaseError::InvalidInput)?
                .into_iter()
                .take(capacity)
                .collect::<Vec<_>>();
            activation.max_capacity = Some(capacity);
            activation
                .update(&selected, retention)
                .map_err(poem_db::DatabaseError::InvalidInput)?;
            let texts = activation
                .sorted(true)
                .map_err(poem_db::DatabaseError::InvalidInput)?
                .into_iter()
                .map(|item| item.memory_text)
                .collect();
            let payload = serde_json::to_value(activation)
                .map_err(|_| invalid(&t("cli.memosSchedulerRuntime.activationSerialization")))?;
            store
                .replace_activation_monitor_from_working(
                    &access,
                    &user,
                    &cube,
                    version,
                    working_version,
                    &payload,
                    &snapshots,
                )
                .await?;
            Ok(texts)
        },
        context.timeout,
    )
}
/// Run query and its generated memory-update task through the same tracked dispatcher.
pub fn dispatch_query_with_update_handler(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    content: &str,
    update: std::sync::Arc<dyn poem_memory::memos_dispatcher::MessageHandler>,
) -> Result<String, crate::CliError> {
    use poem_memory::{
        memos_add_handler::AddHandlerServices, memos_conversation_handler::QueryHandlerServices,
    };
    if !context.allow_write {
        return Err(crate::CliError::PermissionDenied);
    }
    let access = crate::memory::memory_access_context(context, session);
    let user = access
        .user_id
        .clone()
        .ok_or(crate::CliError::PermissionDenied)?;
    let cube = access.workspace_id.clone();
    let path = crate::memory::persistent_memory_database_path(context);
    let failure = |reason| crate::CliError::Config { reason };
    let tracker = std::sync::Arc::new(
        SqliteTaskTracker::new(path.clone(), access.clone(), context.timeout).map_err(failure)?,
    );
    let queue = std::sync::Arc::new(poem_memory::memos_local_queue::SchedulerLocalQueue::new(
        0, None,
    ));
    struct Services {
        logs: SqliteAddServices,
        queue: std::sync::Arc<poem_memory::memos_local_queue::SchedulerLocalQueue>,
        tracker: std::sync::Arc<SqliteTaskTracker>,
    }
    impl AddHandlerServices for Services {
        fn get(
            &self,
            user: &str,
            cube: &str,
            id: &str,
        ) -> Result<Option<poem_memory::memos::TextualMemoryItem>, String> {
            self.logs.get(user, cube, id)
        }
        fn submit_logs(
            &self,
            message: &ScheduleMessageItem,
            events: &[serde_json::Value],
        ) -> Result<(), String> {
            self.logs.submit_logs(message, events)
        }
    }
    impl QueryHandlerServices for Services {
        fn submit_messages(&self, messages: &[ScheduleMessageItem]) -> Result<(), String> {
            for message in messages {
                message.validate()?;
                self.logs
                    .authorize(&message.user_id, &message.mem_cube_id)?;
                if message.label != "mem_update" {
                    return Err(t("cli.memosSchedulerRuntime.queryFollowUp"));
                }
            }
            for message in messages {
                self.tracker.submitted(message)?;
                self.queue
                    .put(message.clone())
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        }
    }
    let services = std::sync::Arc::new(Services {
        logs: SqliteAddServices::new(path, access, cube.clone(), context.timeout)
            .and_then(|services| services.with_context(context))
            .map_err(failure)?,
        queue: queue.clone(),
        tracker: tracker.clone(),
    });
    let mut dispatcher = poem_memory::memos_dispatcher::SchedulerDispatcher::new(queue, tracker, 1)
        .map_err(failure)?;
    dispatcher
        .register(
            "query".into(),
            std::sync::Arc::new(
                poem_memory::memos_conversation_handler::QueryMessageHandler::new(services),
            ),
        )
        .map_err(failure)?;
    dispatcher
        .register("mem_update".into(), update)
        .map_err(failure)?;
    let task_id = uuid::Uuid::now_v7().to_string();
    let message=serde_json::from_value(serde_json::json!({"user_id":user,"mem_cube_id":cube,"session_id":session.as_str(),"label":"query","content":content,"task_id":task_id})).map_err(|error|failure(error.to_string()))?;
    dispatcher.enqueue(message).map_err(failure)?;
    let mut log_failed = false;
    for label in ["query", "mem_update"] {
        let tasks = dispatcher.dispatch_once(1).map_err(failure)?;
        if tasks.len() != 1 || tasks[0].status != "completed" {
            return Err(failure(format!(
                "{label} scheduler task failed: {}",
                tasks
                    .first()
                    .and_then(|task| task.error_message.as_deref())
                    .unwrap_or("missing task")
            )));
        }
        log_failed |= tasks[0].result.as_ref().is_some_and(|result| {
            result["log_failures"]
                .as_array()
                .is_some_and(|rows| !rows.is_empty())
        });
    }
    if log_failed {
        return Err(failure(t(
            "cli.memosSchedulerRuntime.queryLogPersistFailed",
        )));
    }
    Ok(task_id)
}
pub fn replace_working_memory(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    candidates: &[String],
    capacity: usize,
    retention: usize,
    similarity: f64,
    minimum: usize,
) -> Result<WorkingReplacement, crate::CliError> {
    let provider = crate::memory::monitor_provider(context, session)?;
    replace_working_memory_with_provider(
        context, session, candidates, capacity, retention, similarity, minimum, &provider,
    )
}
pub fn replace_working_memory_with_provider(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    candidates: &[String],
    capacity: usize,
    retention: usize,
    similarity: f64,
    minimum: usize,
    provider: &dyn poem_memory::SideQueryProvider,
) -> Result<WorkingReplacement, crate::CliError> {
    if !context.allow_write {
        return Err(crate::CliError::PermissionDenied);
    }
    if capacity == 0 {
        return Err(crate::CliError::InvalidInput {
            reason: t("cli.memosSchedulerRuntime.workingCapacity"),
        });
    }
    let monitor = load_query_monitor(context, session, 1000)?;
    let queries = monitor
        .queries_with_timesort(true)
        .map_err(|reason| crate::CliError::Config { reason })?;
    let keywords = monitor
        .keyword_counts()
        .map_err(|reason| crate::CliError::Config { reason })?;
    let access = crate::memory::memory_access_context(context, session);
    let user = access
        .user_id
        .clone()
        .ok_or(crate::CliError::PermissionDenied)?;
    let cube = access.workspace_id.clone();
    let path = crate::memory::persistent_memory_database_path(context);
    let (version, mut manager, snapshots) = {
        let path = path.clone();
        let access = access.clone();
        let user = user.clone();
        let cube = cube.clone();
        crate::memory::run_memory_async(
            async move {
                use poem_db::MemoryStore;
                let store = SqliteMemoryStore::new(path).await?;
                let snapshot = store.working_monitor(&access, &user, &cube).await?;
                let (version, manager) = match snapshot {
                    Some((version, payload)) => (
                        version,
                        serde_json::from_value::<
                            poem_memory::memos_memory_monitor::MemoryMonitorManager,
                        >(payload)
                        .map_err(|_| {
                            poem_db::DatabaseError::InvalidInput(t(
                                "cli.memosSchedulerRuntime.invalidWorkingState",
                            ))
                        })?,
                    ),
                    None => (
                        0,
                        poem_memory::memos_memory_monitor::MemoryMonitorManager {
                            user_id: user,
                            mem_cube_id: cube.clone(),
                            memories: Vec::new(),
                            max_capacity: Some(capacity),
                        },
                    ),
                };
                let snapshots = store
                    .list_memories_authorized(&access)
                    .await?
                    .into_iter()
                    .filter(|entry| entry.metadata["mem_cube_id"].as_str() == Some(&cube))
                    .collect::<Vec<_>>();
                Ok((version, manager, snapshots))
            },
            context.timeout,
        )?
    };
    if manager.user_id != user || manager.mem_cube_id != cube {
        return Err(crate::CliError::PermissionDenied);
    }
    let canonical = snapshots
        .iter()
        .map(|entry| {
            let mut item = poem_memory::memos::TextualMemoryItem::new(entry.value.clone());
            item.id = entry.id.clone();
            item.metadata = entry.metadata.clone();
            (entry.id.clone(), item)
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    manager.memories.retain_mut(|old| {
        let Some(item) = old
            .tree_memory_item
            .as_ref()
            .and_then(|item| canonical.get(&item.id))
        else {
            return false;
        };
        old.memory_text = item.memory.clone();
        old.tree_memory_item = Some(item.clone());
        old.tree_memory_item_mapping_key =
            poem_memory::memos_memory_monitor::mapping_key(&item.memory);
        true
    });
    let original = manager
        .memories
        .iter()
        .filter_map(|monitor| monitor.tree_memory_item.clone())
        .filter(|item| {
            !item.metadata["tags"]
                .as_array()
                .is_some_and(|tags| tags.iter().any(|tag| tag == "mode:fast"))
        })
        .collect::<Vec<_>>();
    let new = candidates
        .iter()
        .map(|id| {
            canonical
                .get(id)
                .cloned()
                .ok_or(crate::CliError::PermissionDenied)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let ranked = poem_memory::memos_memory_selection::process_and_rerank(
        provider, &queries, &original, &new, capacity, similarity, minimum,
    );
    let filtered =
        poem_memory::memos_memory_selection::filter_unrelated(provider, &queries, &ranked.memories);
    let mut failures = ranked
        .failures
        .into_iter()
        .map(|error| error.to_string())
        .collect::<Vec<_>>();
    if let Some(error) = filtered.failure {
        failures.push(error.to_string());
    }
    let mut incoming = poem_memory::memos_memory_monitor::transform(&filtered.memories, &keywords)
        .map_err(|reason| crate::CliError::Config { reason })?;
    if !ranked.rerank_succeeded {
        for item in &mut incoming {
            item.sorting_score = 0.0;
        }
    }
    manager.max_capacity = Some(capacity);
    manager
        .update(&incoming, retention)
        .map_err(|reason| crate::CliError::Config { reason })?;
    let memories = manager
        .sorted(true)
        .map_err(|reason| crate::CliError::Config { reason })?
        .into_iter()
        .filter_map(|monitor| monitor.tree_memory_item)
        .collect::<Vec<_>>();
    let events =
        poem_memory::memos_working_log::replacement_event(&original, &memories, &user, &cube)
            .into_iter()
            .collect::<Vec<_>>();
    let mut payload = serde_json::to_value(manager).map_err(|error| crate::CliError::Config {
        reason: error.to_string(),
    })?;
    payload["last_retrieval_at"] = serde_json::json!(chrono::Utc::now().to_rfc3339());
    crate::memory::run_memory_async(
        async move {
            let store = SqliteMemoryStore::new(path).await?;
            store
                .replace_working_monitor_with_events(
                    &access,
                    &user,
                    &cube,
                    version,
                    &payload,
                    Some(&snapshots),
                    &events,
                )
                .await?;
            Ok(())
        },
        context.timeout,
    )?;
    Ok(WorkingReplacement { memories, failures })
}

/// Update durable working-memory monitors from canonical authorized record IDs.
pub fn update_working_monitor(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    candidate_ids: &[String],
    retention: usize,
    capacity: usize,
) -> Result<Vec<poem_memory::memos::TextualMemoryItem>, crate::CliError> {
    if !context.allow_write {
        return Err(crate::CliError::PermissionDenied);
    }
    if capacity == 0 {
        return Err(crate::CliError::InvalidInput {
            reason: t("cli.memosSchedulerRuntime.workingCapacity"),
        });
    }
    let keywords = load_query_monitor(context, session, 1000)?
        .keyword_counts()
        .map_err(|reason| crate::CliError::Config { reason })?;
    let access = crate::memory::memory_access_context(context, session);
    let user = access
        .user_id
        .clone()
        .ok_or(crate::CliError::PermissionDenied)?;
    let cube = access.workspace_id.clone();
    let path = crate::memory::persistent_memory_database_path(context);
    let ids = candidate_ids.to_vec();
    crate::memory::run_memory_async(
        async move {
            use poem_db::MemoryStore;
            let invalid = |reason: String| poem_db::DatabaseError::InvalidInput(reason);
            let store = SqliteMemoryStore::new(path).await?;
            let snapshot = store.working_monitor(&access, &user, &cube).await?;
            let version = snapshot.as_ref().map(|(version, _)| *version).unwrap_or(0);
            let mut manager = match snapshot {
                Some((_, payload)) => serde_json::from_value::<
                    poem_memory::memos_memory_monitor::MemoryMonitorManager,
                >(payload)
                .map_err(|_| invalid(t("cli.memosSchedulerRuntime.invalidWorkingMonitorState")))?,
                None => poem_memory::memos_memory_monitor::MemoryMonitorManager {
                    user_id: user.clone(),
                    mem_cube_id: cube.clone(),
                    memories: Vec::new(),
                    max_capacity: Some(capacity),
                },
            };
            if manager.user_id != user || manager.mem_cube_id != cube {
                return Err(invalid(t("cli.memosSchedulerRuntime.storedWorkingScope")));
            }
            let snapshots = store
                .list_memories_authorized(&access)
                .await?
                .into_iter()
                .filter(|entry| entry.metadata["mem_cube_id"].as_str() == Some(&cube))
                .collect::<Vec<_>>();
            let canonical = snapshots
                .iter()
                .cloned()
                .map(|entry| {
                    let mut item = poem_memory::memos::TextualMemoryItem::new(entry.value);
                    item.id = entry.id.clone();
                    item.metadata = entry.metadata;
                    (entry.id, item)
                })
                .collect::<std::collections::BTreeMap<_, _>>();
            // Stored snapshots are never an authority for current content or access.
            manager.memories.retain_mut(|monitor| {
                let Some(item) = monitor
                    .tree_memory_item
                    .as_ref()
                    .and_then(|old| canonical.get(&old.id))
                else {
                    return false;
                };
                monitor.memory_text = item.memory.clone();
                monitor.tree_memory_item = Some(item.clone());
                monitor.tree_memory_item_mapping_key =
                    poem_memory::memos_memory_monitor::mapping_key(&item.memory);
                true
            });
            let candidates = ids
                .iter()
                .map(|id| {
                    canonical.get(id).cloned().ok_or_else(|| {
                        invalid(t("cli.memosSchedulerRuntime.workingCandidateDenied"))
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let incoming = poem_memory::memos_memory_monitor::transform(&candidates, &keywords)
                .map_err(invalid)?;
            manager.max_capacity = Some(capacity);
            manager.update(&incoming, retention).map_err(invalid)?;
            let result = manager
                .sorted(true)
                .map_err(invalid)?
                .into_iter()
                .filter_map(|monitor| monitor.tree_memory_item)
                .collect();
            let payload = serde_json::to_value(manager)
                .map_err(|_| invalid(t("cli.memosSchedulerRuntime.workingSerialization")))?;
            store
                .replace_working_monitor_with_snapshots(
                    &access,
                    &user,
                    &cube,
                    version,
                    &payload,
                    Some(&snapshots),
                )
                .await?;
            Ok(result)
        },
        context.timeout,
    )
}

/// Model-backed recording for both frontends; no Python process or separate API settings.
pub fn monitor_query(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    query: &str,
    maxsize: u32,
) -> Result<Vec<String>, crate::CliError> {
    if !context.allow_write {
        return Err(crate::CliError::PermissionDenied);
    }
    let provider = crate::memory::monitor_provider(context, session)?;
    monitor_query_with_provider(context, session, query, maxsize, &provider)
}
pub fn monitor_query_with_provider(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    query: &str,
    maxsize: u32,
    provider: &dyn poem_memory::SideQueryProvider,
) -> Result<Vec<String>, crate::CliError> {
    if !context.allow_write {
        return Err(crate::CliError::PermissionDenied);
    }
    if query.trim().is_empty() {
        return Err(crate::CliError::InvalidInput {
            reason: t("cli.memosSchedulerRuntime.queryNonEmpty"),
        });
    }
    // Authorize the monitor scope before making a potentially billable model call.
    load_query_monitor(
        context,
        session,
        poem_memory::memos_query_monitor::DEFAULT_MAX_QUERY_KEYWORDS,
    )?;
    let mut keywords = poem_memory::memos_monitor_model::extract_query_keywords(
        provider,
        query,
        poem_memory::memos_query_monitor::DEFAULT_MAX_QUERY_KEYWORDS,
    )
    .map_err(|error| crate::CliError::Config {
        reason: error.to_string(),
    })?;
    if keywords.is_empty() {
        keywords.push(query.trim().into());
    }
    record_query_monitor(context, session, query, Some(keywords.clone()), maxsize)?;
    Ok(keywords)
}
/// Stable monitor identity for a scheduler task; replay reuses its original keywords.
pub fn monitor_task_query(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    message: &ScheduleMessageItem,
    maxsize: u32,
    provider: &dyn poem_memory::SideQueryProvider,
) -> Result<(), crate::CliError> {
    let access = crate::memory::memory_access_context(context, session);
    if message.mem_cube_id != access.workspace_id {
        return Err(crate::CliError::PermissionDenied);
    }
    monitor_cube_task_query(context, session, message, maxsize, provider)
}
pub fn monitor_cube_task_query(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    message: &ScheduleMessageItem,
    maxsize: u32,
    provider: &dyn poem_memory::SideQueryProvider,
) -> Result<(), crate::CliError> {
    if !context.allow_write {
        return Err(crate::CliError::PermissionDenied);
    }
    message
        .validate()
        .map_err(|reason| crate::CliError::InvalidInput { reason })?;
    let access = crate::memory::memory_access_context(context, session);
    let user = access
        .user_id
        .clone()
        .ok_or(crate::CliError::PermissionDenied)?;
    let cube = message.mem_cube_id.clone();
    if message.user_id != user
        || message.mem_cube_id != cube
        || message.session_id != session.as_str()
    {
        return Err(crate::CliError::PermissionDenied);
    }
    let id = format!("{}:query_monitor", message.item_id);
    let queue = load_cube_query_monitor(
        context,
        session,
        &cube,
        poem_memory::memos_query_monitor::DEFAULT_MAX_QUERY_KEYWORDS,
    )?;
    if let Some(previous) = queue
        .snapshot()
        .map_err(|reason| crate::CliError::Config { reason })?
        .into_iter()
        .find(|item| item.item_id == id)
    {
        if previous.query_text != message.content {
            return Err(crate::CliError::InvalidInput {
                reason: t("cli.memosSchedulerRuntime.queryIdentityReused"),
            });
        }
        return Ok(());
    }
    let mut keywords = poem_memory::memos_monitor_model::extract_query_keywords(
        provider,
        &message.content,
        poem_memory::memos_query_monitor::DEFAULT_MAX_QUERY_KEYWORDS,
    )
    .map_err(|error| crate::CliError::Config {
        reason: error.to_string(),
    })?;
    if keywords.is_empty() {
        keywords.push(message.content.clone());
    }
    let mut item:poem_memory::memos_query_monitor::QueryMonitorItem=serde_json::from_value(serde_json::json!({"item_id":id,"user_id":user,"mem_cube_id":cube,"query_text":message.content,"keywords":keywords,"timestamp":message.timestamp})).map_err(|error|crate::CliError::InvalidInput{reason:error.to_string()})?;
    item.validate(poem_memory::memos_query_monitor::DEFAULT_MAX_QUERY_KEYWORDS)
        .map_err(|reason| crate::CliError::InvalidInput { reason })?;
    let payload = serde_json::to_value(item).map_err(|error| crate::CliError::Config {
        reason: error.to_string(),
    })?;
    let path = crate::memory::persistent_memory_database_path(context);
    crate::memory::run_memory_async(
        async move {
            let store = SqliteMemoryStore::new(path).await?;
            store
                .append_query_monitor(&access, &user, &cube, &[payload], maxsize)
                .await
        },
        context.timeout,
    )
}
pub fn monitor_intent(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    queries: &[String],
    working: &[String],
) -> Result<poem_memory::memos_memory_update::RetrievalIntent, crate::CliError> {
    load_query_monitor(
        context,
        session,
        poem_memory::memos_query_monitor::DEFAULT_MAX_QUERY_KEYWORDS,
    )?;
    let provider = crate::memory::monitor_provider(context, session)?;
    poem_memory::memos_monitor_model::detect_intent(&provider, queries, working).map_err(|error| {
        crate::CliError::Config {
            reason: error.to_string(),
        }
    })
}

/// Persist a validated query monitor item under the shared authenticated scope.
pub fn record_query_monitor(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    query: &str,
    keywords: Option<Vec<String>>,
    maxsize: u32,
) -> Result<(), crate::CliError> {
    if !context.allow_write {
        return Err(crate::CliError::PermissionDenied);
    }
    let access = crate::memory::memory_access_context(context, session);
    let user = access
        .user_id
        .clone()
        .ok_or(crate::CliError::PermissionDenied)?;
    let cube = access.workspace_id.clone();
    let item = poem_memory::memos_query_monitor::QueryMonitorItem::new(
        user.clone(),
        cube.clone(),
        query.into(),
        keywords,
        poem_memory::memos_query_monitor::DEFAULT_MAX_QUERY_KEYWORDS,
    )
    .map_err(|reason| crate::CliError::InvalidInput { reason })?;
    let item = serde_json::to_value(item).map_err(|error| crate::CliError::Config {
        reason: error.to_string(),
    })?;
    let path = crate::memory::persistent_memory_database_path(context);
    crate::memory::run_memory_async(
        async move {
            let store = SqliteMemoryStore::new(path).await?;
            store
                .append_query_monitor(&access, &user, &cube, &[item], maxsize)
                .await
        },
        context.timeout,
    )
}
pub fn load_query_monitor(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    max_keywords: usize,
) -> Result<poem_memory::memos_query_monitor::QueryMonitorQueue, crate::CliError> {
    let cube = crate::memory::memory_access_context(context, session).workspace_id;
    load_cube_query_monitor(context, session, &cube, max_keywords)
}
pub fn load_cube_query_monitor(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    cube: &str,
    max_keywords: usize,
) -> Result<poem_memory::memos_query_monitor::QueryMonitorQueue, crate::CliError> {
    let queue = poem_memory::memos_query_monitor::QueryMonitorQueue::new(0, max_keywords)
        .map_err(|reason| crate::CliError::InvalidInput { reason })?;
    let access = crate::memory::memory_access_context(context, session);
    let user = access
        .user_id
        .clone()
        .ok_or(crate::CliError::PermissionDenied)?;
    let path = crate::memory::persistent_memory_database_path(context);
    let cube = cube.to_owned();
    let items = crate::memory::run_memory_async(
        async move {
            let store = SqliteMemoryStore::new(path).await?;
            store.query_monitor_items(&access, &user, &cube).await
        },
        context.timeout,
    )?;
    for item in items {
        queue
            .put(
                serde_json::from_value(item).map_err(|error| crate::CliError::Config {
                    reason: error.to_string(),
                })?,
            )
            .map_err(|reason| crate::CliError::Config { reason })?;
    }
    Ok(queue)
}

/// Execute the native answer handler with durable task tracking and authorized logs.
pub fn dispatch_cube_queries(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    cube: &str,
    lease_seconds: i64,
    limit: usize,
) -> Result<Vec<DurableDispatchOutcome>, crate::CliError> {
    use poem_memory::{
        memos_add_handler::AddHandlerServices, memos_conversation_handler::QueryHandlerServices,
    };
    struct Services {
        logs: SqliteAddServices,
        context: crate::CliContext,
    }
    impl AddHandlerServices for Services {
        fn get(
            &self,
            user: &str,
            cube: &str,
            id: &str,
        ) -> Result<Option<poem_memory::memos::TextualMemoryItem>, String> {
            self.logs.get(user, cube, id)
        }
        fn submit_logs(
            &self,
            message: &ScheduleMessageItem,
            events: &[serde_json::Value],
        ) -> Result<(), String> {
            self.logs.submit_logs(message, events)
        }
    }
    impl QueryHandlerServices for Services {
        fn submit_messages(&self, messages: &[ScheduleMessageItem]) -> Result<(), String> {
            let mut payloads = Vec::with_capacity(messages.len());
            for message in messages {
                message.validate()?;
                self.logs
                    .authorize(&message.user_id, &message.mem_cube_id)?;
                if message.label != "mem_update" {
                    return Err(t("cli.memosSchedulerRuntime.queryFollowUp"));
                }
                payloads.push(serde_json::to_value(message).map_err(|error| error.to_string())?);
            }
            if crate::memos_redis_scheduler::runtime_config(&self.context)
                .map_err(|error| error.to_string())?
                .is_some()
            {
                // Redis does not provide a transaction across streams. Derived
                // item IDs remain stable so retry can finish a partial batch.
                for message in messages {
                    let session = poem_protocol::SessionId::new(&message.session_id)
                        .map_err(|error| error.to_string())?;
                    DurableSchedulerQueue::for_cube(
                        self.context.clone(),
                        session,
                        message.mem_cube_id.clone(),
                    )
                    .and_then(|queue| queue.enqueue(message))
                    .map_err(|error| error.to_string())?;
                }
                return Ok(());
            }
            let access = self.logs.access.clone();
            let path = self.logs.database.clone();
            crate::memory::run_memory_async(
                async move {
                    SqliteMemoryStore::new(path)
                        .await?
                        .enqueue_scheduler_tasks(&access, &payloads)
                        .await
                },
                self.logs.timeout,
            )
            .map_err(|error| error.to_string())
        }
    }
    let access = crate::memory::memory_access_context(context, session);
    let logs = SqliteAddServices::new(
        crate::memory::persistent_memory_database_path(context),
        access,
        cube.into(),
        context.timeout,
    )
    .and_then(|services| services.with_context(context))
    .map_err(|reason| crate::CliError::Config { reason })?;
    let handler = poem_memory::memos_conversation_handler::QueryMessageHandler::new(
        std::sync::Arc::new(Services {
            logs,
            context: context.clone(),
        }),
    );
    let mut handlers = std::collections::BTreeMap::<
        String,
        std::sync::Arc<dyn poem_memory::memos_dispatcher::MessageHandler>,
    >::new();
    handlers.insert(
        "query".into(),
        std::sync::Arc::new(move |messages: &[ScheduleMessageItem]| {
            handler.handle_durable(messages)
        }),
    );
    DurableSchedulerQueue::for_cube(context.clone(), session.clone(), cube.into())?
        .dispatch_registered(lease_seconds, limit, &handlers)
}
pub fn dispatch_cube_answers(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    cube: &str,
    lease_seconds: i64,
    limit: usize,
) -> Result<Vec<DurableDispatchOutcome>, crate::CliError> {
    let access = crate::memory::memory_access_context(context, session);
    let services = SqliteAddServices::new(
        crate::memory::persistent_memory_database_path(context),
        access,
        cube.into(),
        context.timeout,
    )
    .and_then(|services| services.with_context(context))
    .map_err(|reason| crate::CliError::Config { reason })?;
    let mut handlers = std::collections::BTreeMap::<
        String,
        std::sync::Arc<dyn poem_memory::memos_dispatcher::MessageHandler>,
    >::new();
    handlers.insert(
        "answer".into(),
        std::sync::Arc::new(
            poem_memory::memos_conversation_handler::AnswerMessageHandler::new(
                std::sync::Arc::new(services),
            ),
        ),
    );
    DurableSchedulerQueue::for_cube(context.clone(), session.clone(), cube.into())?
        .dispatch_registered(lease_seconds, limit, &handlers)
}
pub fn dispatch_answer(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    content: &str,
) -> Result<String, crate::CliError> {
    if !context.allow_write {
        return Err(crate::CliError::PermissionDenied);
    }
    let access = crate::memory::memory_access_context(context, session);
    let user = access
        .user_id
        .clone()
        .filter(|id| !id.is_empty())
        .ok_or(crate::CliError::PermissionDenied)?;
    let cube = access.workspace_id.clone();
    let failure = |reason| crate::CliError::Config { reason };
    let services = std::sync::Arc::new(
        SqliteAddServices::new(
            crate::memory::persistent_memory_database_path(context),
            access,
            cube.clone(),
            context.timeout,
        )
        .and_then(|services| services.with_context(context))
        .map_err(failure)?,
    );
    let task_id = uuid::Uuid::now_v7().to_string();
    let message:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"item_id":task_id,"user_id":user,"mem_cube_id":cube,"session_id":session.as_str(),"label":"answer","content":content,"task_id":task_id})).map_err(|error|failure(error.to_string()))?;
    let queue = DurableSchedulerQueue::new(context.clone(), session.clone());
    queue.enqueue(&message)?;
    let mut handlers = std::collections::BTreeMap::<
        String,
        std::sync::Arc<dyn poem_memory::memos_dispatcher::MessageHandler>,
    >::new();
    handlers.insert(
        "answer".into(),
        std::sync::Arc::new(
            poem_memory::memos_conversation_handler::AnswerMessageHandler::new(services),
        ),
    );
    // Drain older answer records first; unrelated query/update tasks retain their leases and state.
    for _ in 0..100 {
        let outcomes = queue.dispatch_registered(30, 100, &handlers)?;
        if let Some(error) = outcomes.iter().find_map(|outcome| outcome.error.as_ref()) {
            return Err(failure(error.clone()));
        }
        if outcomes
            .iter()
            .any(|outcome| outcome.task_ids.contains(&task_id))
        {
            return Ok(task_id);
        }
        if outcomes.is_empty() {
            if wait_for_scheduler_tasks(context, session, std::slice::from_ref(&task_id))? {
                return Ok(task_id);
            }
            break;
        }
    }
    Err(failure(t("cli.memosSchedulerRuntime.answerQueued")))
}
/// Read durable web events in shared kernel scope, without destructive queue reads.
pub fn read_web_log_messages(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    after: i64,
    limit: u32,
) -> Result<Vec<(i64, serde_json::Value)>, crate::CliError> {
    if after < 0 || !(1..=1000).contains(&limit) {
        return Err(crate::CliError::InvalidInput {
            reason: t("cli.memosSchedulerRuntime.invalidWebLogPage"),
        });
    }
    if crate::memory::memory_mode(context)? == "memos" && context.allow_write {
        crate::memory::initialize_memos_workspace(context, session)?;
    }
    let access = crate::memory::memory_access_context(context, session);
    let user = access
        .user_id
        .clone()
        .filter(|id| !id.is_empty())
        .ok_or(crate::CliError::PermissionDenied)?;
    let path = crate::memory::persistent_memory_database_path(context);
    if !path.try_exists().map_err(|error| crate::CliError::Config {
        reason: t_with_params(
            "cli.memosSchedulerRuntime.inspectDbFailed",
            &[("error", &error.to_string())],
        ),
    })? {
        return Ok(Vec::new());
    }
    crate::memory::run_memory_async(
        async move {
            let store = SqliteMemoryStore::new(path).await?;
            let Some(cube) = store
                .memos_event_log_cube(&access, &access.workspace_id)
                .await?
            else {
                return Ok(Vec::new());
            };
            store
                .memory_events(&access, &user, &access.workspace_id, after, limit)
                .await?
                .into_iter()
                .map(|(sequence, event)| {
                    poem_memory::memos_web_log::normalize(&event, Some(cube.cube_name.as_str()))
                        .map(|event| (sequence, event))
                        .map_err(poem_db::DatabaseError::InvalidInput)
                })
                .collect()
        },
        context.timeout,
    )
}

/// Route successful extraction through the real add handler with durable status and logs.
pub(crate) fn dispatch_added_memories(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    ids: &[String],
) -> Result<Option<String>, crate::CliError> {
    if !context.allow_write {
        return Err(crate::CliError::PermissionDenied);
    }
    let access = crate::memory::memory_access_context(context, session);
    let Some(user) = access.user_id.clone().filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    if ids.is_empty() {
        return Ok(None);
    }
    let path = crate::memory::persistent_memory_database_path(context);
    let cube = access.workspace_id.clone();
    let failure = |reason| crate::CliError::Config { reason };
    let services = std::sync::Arc::new(
        SqliteAddServices::new(path, access, cube.clone(), context.timeout)
            .and_then(|services| services.with_context(context))
            .map_err(failure)?,
    );
    let task_id = uuid::Uuid::now_v7().to_string();
    let message:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"item_id":task_id,"user_id":user,"mem_cube_id":cube,"session_id":session.as_str(),"label":"add","content":serde_json::to_string(ids).map_err(|e|failure(e.to_string()))?,"task_id":task_id})).map_err(|e|failure(e.to_string()))?;
    let queue = DurableSchedulerQueue::new(context.clone(), session.clone());
    queue.enqueue(&message)?;
    let mut handlers = std::collections::BTreeMap::<
        String,
        std::sync::Arc<dyn poem_memory::memos_dispatcher::MessageHandler>,
    >::new();
    handlers.insert(
        "add".into(),
        std::sync::Arc::new(poem_memory::memos_add_handler::AddMessageHandler::new(
            services,
        )),
    );
    for _ in 0..100 {
        let outcomes = queue.dispatch_registered(30, 100, &handlers)?;
        if let Some(error) = outcomes.iter().find_map(|outcome| outcome.error.as_ref()) {
            return Err(failure(t_with_params(
                "cli.memosScheduler.changeLogTaskFailed",
                &[("error", &error.to_string())],
            )));
        }
        for outcome in &outcomes {
            if outcome
                .result
                .as_ref()
                .and_then(|result| result.as_array())
                .is_some_and(|rows| {
                    rows.iter().any(|row| {
                        row["missing_ids"]
                            .as_array()
                            .is_some_and(|ids| !ids.is_empty())
                    })
                })
            {
                return Err(failure(t("cli.memosSchedulerRuntime.savedSomeUnavailable")));
            }
        }
        if outcomes
            .iter()
            .any(|outcome| outcome.task_ids.contains(&task_id))
        {
            return Ok(Some(task_id));
        }
        if outcomes.is_empty() {
            if wait_for_scheduler_tasks(context, session, std::slice::from_ref(&task_id))? {
                return Ok(Some(task_id));
            }
            break;
        }
    }
    Err(failure(t("cli.memosSchedulerRuntime.savedAddQueued")))
}
pub struct SqliteTaskTracker {
    database: PathBuf,
    access: MemoryAccessContext,
    timeout: Duration,
}
impl SqliteTaskTracker {
    pub fn new(
        database: PathBuf,
        access: MemoryAccessContext,
        timeout: Duration,
    ) -> Result<Self, String> {
        if !access.system && access.user_id.as_deref().is_none_or(str::is_empty) {
            return Err(t("cli.memosSchedulerRuntime.requiresUser"));
        }
        Ok(Self {
            database,
            access,
            timeout,
        })
    }
    fn update(
        &self,
        message: &ScheduleMessageItem,
        status: &str,
        error: Option<&str>,
    ) -> Result<(), String> {
        let path = self.database.clone();
        let access = self.access.clone();
        let message = message.clone();
        let status = status.to_string();
        let error = error.map(str::to_string);
        crate::memory::run_memory_async(
            async move {
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let store = SqliteMemoryStore::new(path).await?;
                let now = chrono::Utc::now().timestamp();
                match status.as_str() {
                    "submitted" => {
                        store
                            .task_submitted(
                                &access,
                                &message.user_id,
                                &message.item_id,
                                &message.label,
                                &message.mem_cube_id,
                                message.task_id.as_deref(),
                                now,
                            )
                            .await
                    }
                    "started" => {
                        store
                            .task_started(&access, &message.user_id, &message.item_id, now)
                            .await
                    }
                    "completed" => {
                        store
                            .task_completed(&access, &message.user_id, &message.item_id, now)
                            .await
                    }
                    "failed" => {
                        store
                            .task_failed(
                                &access,
                                &message.user_id,
                                &message.item_id,
                                error.as_deref().unwrap_or("task failed"),
                                now,
                            )
                            .await
                    }
                    _ => Err(poem_db::DatabaseError::InvalidInput(t(
                        "cli.memosSchedulerRuntime.invalidTransition",
                    ))),
                }
            },
            self.timeout,
        )
        .map_err(|error| error.to_string())
    }
}
impl TaskTracker for SqliteTaskTracker {
    fn submitted(&self, message: &ScheduleMessageItem) -> Result<(), String> {
        self.update(message, "submitted", None)
    }
    fn started(&self, message: &ScheduleMessageItem) -> Result<(), String> {
        self.update(message, "started", None)
    }
    fn completed(&self, message: &ScheduleMessageItem) -> Result<(), String> {
        self.update(message, "completed", None)
    }
    fn failed(&self, message: &ScheduleMessageItem, error: &str) -> Result<(), String> {
        self.update(message, "failed", Some(error))
    }
}

/// Ownership-aware production services for the native add change-log handler.
pub struct SqliteAddServices {
    database: PathBuf,
    access: MemoryAccessContext,
    cube: String,
    timeout: Duration,
    web_publisher: Option<poem_api::memos_rabbitmq::Publisher>,
}
impl SqliteAddServices {
    pub fn new(
        database: PathBuf,
        access: MemoryAccessContext,
        cube: String,
        timeout: Duration,
    ) -> Result<Self, String> {
        if cube.is_empty()
            || (!access.system && access.user_id.as_deref().is_none_or(str::is_empty))
        {
            return Err(t("cli.memosSchedulerRuntime.addRequiresCubeUser"));
        }
        Ok(Self {
            database,
            access,
            cube,
            timeout,
            web_publisher: None,
        })
    }
    fn with_context(mut self, context: &crate::CliContext) -> Result<Self, String> {
        self.web_publisher = crate::memos_rabbitmq_runtime::configured(context)?;
        Ok(self)
    }
    fn authorize(&self, user: &str, cube: &str) -> Result<(), String> {
        if cube != self.cube
            || (!self.access.system && self.access.user_id.as_deref() != Some(user))
        {
            return Err(t("cli.memosSchedulerRuntime.addOwnershipDenied"));
        }
        Ok(())
    }
}
impl poem_memory::memos_add_handler::AddHandlerServices for SqliteAddServices {
    fn get(
        &self,
        user: &str,
        cube: &str,
        id: &str,
    ) -> Result<Option<poem_memory::memos::TextualMemoryItem>, String> {
        self.authorize(user, cube)?;
        let path = self.database.clone();
        let access = self.access.clone();
        let cube = cube.to_string();
        let id = id.to_string();
        crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                if !store.memos_cube_access(&access, &cube).await? {
                    return Err(poem_db::DatabaseError::InvalidInput(t(
                        "cli.memosSchedulerRuntime.cubeAccessDenied",
                    )));
                }
                let Some(entry) = store.vector_job_memory(&access, &id).await? else {
                    return Ok(None);
                };
                if !entry.is_recallable() || entry.metadata["mem_cube_id"].as_str() != Some(&cube) {
                    return Ok(None);
                }
                let mut item = poem_memory::memos::TextualMemoryItem::new(entry.value);
                item.id = entry.id;
                item.metadata = entry.metadata;
                Ok(Some(item))
            },
            self.timeout,
        )
        .map_err(|error| error.to_string())
    }
    fn submit_logs(
        &self,
        message: &ScheduleMessageItem,
        events: &[serde_json::Value],
    ) -> Result<(), String> {
        self.authorize(&message.user_id, &message.mem_cube_id)?;
        let path = self.database.clone();
        let access = self.access.clone();
        let message = message.clone();
        let outgoing = events.to_vec();
        let api_path = message.api_path.clone();
        let events = events.to_vec();
        crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                if !store
                    .memos_cube_access(&access, &message.mem_cube_id)
                    .await?
                {
                    return Err(poem_db::DatabaseError::InvalidInput(t(
                        "cli.memosSchedulerRuntime.cubeAccessDenied",
                    )));
                }
                store
                    .submit_scheduler_task_events(
                        &access,
                        &serde_json::to_value(message).map_err(|_| {
                            poem_db::DatabaseError::InvalidInput(t(
                                "cli.memosSchedulerRuntime.logSerialization",
                            ))
                        })?,
                        &events,
                    )
                    .await
            },
            self.timeout,
        )
        .map_err(|error| error.to_string())?;
        if let Some(publisher) = &self.web_publisher {
            crate::memos_rabbitmq_runtime::publish_logs(publisher, &outgoing, api_path.as_deref());
        }
        Ok(())
    }
}
impl poem_memory::memos_conversation_handler::QueryHandlerServices for SqliteAddServices {
    fn submit_messages(&self, messages: &[ScheduleMessageItem]) -> Result<(), String> {
        for message in messages {
            message.validate()?;
            self.authorize(&message.user_id, &message.mem_cube_id)?;
            if message.label != "mem_update" {
                return Err(t("cli.memosSchedulerRuntime.queryFollowUp"));
            }
        }
        let path = self.database.clone();
        let access = self.access.clone();
        let payloads = messages
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                store.enqueue_scheduler_tasks(&access, &payloads).await
            },
            self.timeout,
        )
        .map_err(|error| error.to_string())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_cancelled_batch_only_retries_remaining_deliveries() {
        struct Handler;
        impl poem_memory::memos_dispatcher::MessageHandler for Handler {
            fn handle(&self, _: &[ScheduleMessageItem]) -> Result<serde_json::Value, String> {
                Err("remaining task failed".into())
            }
            fn cancelled_tasks(
                &self,
                messages: &[ScheduleMessageItem],
            ) -> Result<Vec<String>, String> {
                Ok(messages
                    .iter()
                    .filter(|message| message.content == "cancel")
                    .map(|message| message.item_id.clone())
                    .collect())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
                .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = poem_protocol::SessionId::new("mixed-cancel").unwrap();
        crate::memory::save_persistent_memory(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "seed",
            "seed",
            "test",
            None,
        )
        .unwrap();
        let access = crate::memory::memory_access_context(&context, &session);
        let queue = DurableSchedulerQueue::new(context.clone(), session.clone());
        let mut ids = Vec::new();
        for content in ["cancel", "fail"] {
            let task: ScheduleMessageItem = serde_json::from_value(serde_json::json!({"user_id":access.user_id,"mem_cube_id":access.workspace_id,"session_id":session.as_str(),"label":"query","content":content})).unwrap();
            ids.push(task.item_id.clone());
            queue.enqueue(&task).unwrap();
        }
        let handlers = std::collections::BTreeMap::from([(
            "query".into(),
            std::sync::Arc::new(Handler)
                as std::sync::Arc<dyn poem_memory::memos_dispatcher::MessageHandler>,
        )]);
        let outcomes = queue.dispatch_registered(30, 10, &handlers).unwrap();
        assert_eq!(outcomes.len(), 1);
        assert!(
            outcomes[0]
                .error
                .as_ref()
                .unwrap()
                .contains("remaining task failed")
        );
        let statuses = crate::memos_scheduler_api::SchedulerApi::new(context, session)
            .status(&ids)
            .unwrap();
        assert_eq!(statuses[0].as_ref().unwrap().status, "cancelled");
        assert_eq!(statuses[0].as_ref().unwrap().retry.count, 0);
        assert_eq!(statuses[1].as_ref().unwrap().status, "failed");
        assert_eq!(statuses[1].as_ref().unwrap().retry.count, 1);
    }
    #[test]
    fn durable_groups_apply_registry_priority_before_label_order() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
                .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = poem_protocol::SessionId::new("priority-order").unwrap();
        crate::memory::save_persistent_memory(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "seed",
            "seed",
            "test",
            None,
        )
        .unwrap();
        let access = crate::memory::memory_access_context(&context, &session);
        let queue = DurableSchedulerQueue::new(context.clone(), session.clone());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut handlers = std::collections::BTreeMap::<
            String,
            std::sync::Arc<dyn poem_memory::memos_dispatcher::MessageHandler>,
        >::new();
        for label in ["aaa_background", "query"] {
            let task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":access.user_id,"mem_cube_id":access.workspace_id,"session_id":session.as_str(),"label":label,"content":"task"})).unwrap();
            queue.enqueue(&task).unwrap();
            let observed = seen.clone();
            handlers.insert(
                label.into(),
                std::sync::Arc::new(move |tasks: &[ScheduleMessageItem]| {
                    observed.lock().unwrap().push(tasks[0].label.clone());
                    Ok(serde_json::json!("done"))
                }),
            );
        }
        let outcomes = queue.dispatch_registered(30, 1, &handlers).unwrap();
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].label, "query");
        let remaining = queue.dispatch_registered(30, 1, &handlers).unwrap();
        assert_eq!(remaining[0].label, "aaa_background");
        assert!(outcomes.iter().all(|outcome| outcome.error.is_none()));
        assert_eq!(*seen.lock().unwrap(), ["query", "aaa_background"]);
        assert_eq!(outcomes[0].label, "query");
    }
    #[test]
    fn scheduler_reload_reads_changed_disk_settings_and_retains_read_only() {
        // memoryScheduler 是仅用户级字段：设置写在隔离的用户级文件里，工作区只是一个空目录。
        let home = crate::test_env::IsolatedUserHome::new();
        let dir = tempfile::tempdir().unwrap();
        let path = home.user_settings();
        std::fs::write(
            &path,
            r#"{"memoryMode":"memos","memoryScheduler":{"enabled":true}}"#,
        )
        .unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        context.allow_write = false;
        context.runtime_config_overrides.setting_sources =
            Some(vec![poem_config::SettingSource::User]);
        context
            .config
            .insert("currentSessionId".into(), "reload-session".into());
        context
            .config
            .insert("permissionMode".into(), "bypassPermissions".into());
        let enabled = reload_scheduler_context(context).unwrap();
        assert_eq!(crate::memory::memory_mode(&enabled).unwrap(), "memos");
        assert_eq!(
            enabled.runtime_config.project.legacy_extra["memoryScheduler"]["enabled"],
            true
        );
        assert!(!enabled.allow_write);
        assert!(!enabled.config.contains_key("permissionMode"));
        assert_eq!(enabled.config["currentSessionId"], "reload-session");
        std::fs::write(
            &path,
            r#"{"memoryMode":"native","memoryScheduler":{"enabled":false}}"#,
        )
        .unwrap();
        let disabled = reload_scheduler_context(enabled).unwrap();
        assert_eq!(crate::memory::memory_mode(&disabled).unwrap(), "native");
        assert_eq!(
            disabled.runtime_config.project.legacy_extra["memoryScheduler"]["enabled"],
            false
        );
        std::fs::write(&path, "invalid json").unwrap();
        assert!(reload_scheduler_context(disabled).is_err());
    }
    #[test]
    fn owned_worker_coalesces_wakes_and_stops_with_full_control_slot() {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = calls.clone();
        let mut worker = DurableSchedulerWorker::start(
            poem_protocol::SessionId::new("wake-pressure").unwrap(),
            30,
            10,
            Duration::from_secs(3600),
            move || {
                assert_eq!(
                    observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
                    0
                );
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Err(crate::CliError::PermissionDenied)
            },
            |_| {},
        )
        .unwrap();
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        for _ in 0..10000 {
            worker.wake().unwrap();
        }
        // Dropping the sender on shutdown must stop even when its sole slot holds Wake.
        let sender = worker.control.take().unwrap();
        assert!(matches!(
            sender.try_send(DurableWorkerControl::Stop),
            Err(std::sync::mpsc::TrySendError::Full(_))
        ));
        drop(sender);
        release_tx.send(()).unwrap();
        worker.shutdown().unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
    #[test]
    fn task_wait_observes_completion_from_another_consumer() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        context.config.remove("userId");
        context.config.remove("accountId");
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = poem_protocol::SessionId::new("task-wait").unwrap();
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
        let task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"answer","content":"tea"})).unwrap();
        let queue = DurableSchedulerQueue::new(context.clone(), session.clone());
        queue.enqueue(&task).unwrap();
        let claimed = queue.claim(30, 10).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(120));
                queue
                    .execute_claimed(&claimed, 30, &|_: &[ScheduleMessageItem]| {
                        Ok(serde_json::json!({}))
                    })
                    .unwrap();
            });
            assert!(wait_for_scheduler_tasks(&context, &session, &[task.item_id.clone()]).unwrap());
        });
        assert!(!wait_for_scheduler_tasks(&context, &session, &["missing".into()]).unwrap());
    }
    #[test]
    fn query_handoff_leaves_followup_available_for_next_consumer() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        context.config.remove("userId");
        context.config.remove("accountId");
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = poem_protocol::SessionId::new("query-handoff").unwrap();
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
        let task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"query","content":"tea?"})).unwrap();
        let queue = DurableSchedulerQueue::new(context.clone(), session.clone());
        queue.enqueue(&task).unwrap();
        dispatch_durable_record_tasks(&context, &session, 30, 10).unwrap();
        let update = format!("{}:mem_update", task.item_id);
        assert!(
            !wait_for_scheduler_tasks(&context, &session, &[task.item_id.clone(), update.clone()])
                .unwrap()
        );
        assert!(
            wait_for_scheduler_tasks(&context, &session, std::slice::from_ref(&task.item_id))
                .unwrap()
        );
        let claimed = queue.claim(30, 10).unwrap();
        assert_eq!(claimed.messages.len(), 1);
        assert_eq!(claimed.messages[0].item_id, update);
        queue
            .execute_claimed(&claimed, 30, &|_: &[ScheduleMessageItem]| {
                Ok(serde_json::json!({}))
            })
            .unwrap();
        assert!(wait_for_scheduler_tasks(&context, &session, &[task.item_id, update]).unwrap());
    }
    #[test]
    fn durable_worker_refuses_identity_switch_before_claiming_new_scope() {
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
        // Disabled first pass still binds the owner identity; later config changes cannot move it.
        context.runtime_config.project.legacy_extra.insert(
            "memoryScheduler".into(),
            serde_json::json!({"enabled":false}),
        );
        let session = poem_protocol::SessionId::new("worker-identity-switch").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut pass = 0;
        let mut observations = 0;
        run_durable_record_tasks(
            &session,
            30,
            10,
            Duration::from_secs(3600),
            &rx,
            || {
                pass += 1;
                let mut next = context.clone();
                if pass > 1 {
                    next.config.insert("userId".into(), "another-user".into());
                    next.runtime_config.project.legacy_extra.insert(
                        "memoryScheduler".into(),
                        serde_json::json!({"enabled":true}),
                    );
                }
                Ok(next)
            },
            |result| {
                observations += 1;
                if observations == 1 {
                    assert!(result.unwrap().is_empty());
                    tx.send(DurableWorkerControl::Wake).unwrap();
                } else {
                    assert!(
                        result
                            .unwrap_err()
                            .to_string()
                            .contains("restart the worker")
                    );
                    tx.send(DurableWorkerControl::Stop).unwrap();
                }
            },
        )
        .unwrap();
        assert_eq!(observations, 2);
        assert!(!crate::memory::persistent_memory_database_path(&context).exists());
    }
    #[test]
    fn owned_worker_shutdown_wakes_idle_thread_and_reports_panics() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut worker = DurableSchedulerWorker::start(
            poem_protocol::SessionId::new("owned-worker").unwrap(),
            30,
            10,
            Duration::from_secs(3600),
            || Err(crate::CliError::PermissionDenied),
            move |result| {
                assert!(result.is_err());
                tx.send(()).unwrap();
            },
        )
        .unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let before = std::time::Instant::now();
        worker.shutdown().unwrap();
        assert!(before.elapsed() < Duration::from_secs(2));
        assert!(worker.is_finished());
        assert!(worker.wake().is_err());
        worker.shutdown().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut failed = DurableSchedulerWorker::start(
            poem_protocol::SessionId::new("failed-worker").unwrap(),
            30,
            10,
            Duration::from_secs(1),
            move || {
                tx.send(()).unwrap();
                panic!("provider owner panicked")
            },
            |_| {},
        )
        .unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            failed
                .shutdown()
                .unwrap_err()
                .to_string()
                .contains("worker panicked")
        );
    }
    #[test]
    fn durable_worker_reloads_permissions_and_recovers_persisted_work() {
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
        context.runtime_config.project.legacy_extra.insert(
            "memoryScheduler".into(),
            serde_json::json!({"enabled":true}),
        );
        let session = poem_protocol::SessionId::new("worker-recovery").unwrap();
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
        let task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"answer","content":"tea"})).unwrap();
        DurableSchedulerQueue::new(context.clone(), session.clone())
            .enqueue(&task)
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut calls = 0;
        let mut observations = 0;
        run_durable_record_tasks(
            &session,
            30,
            10,
            Duration::from_secs(10),
            &rx,
            || {
                calls += 1;
                let mut next = context.clone();
                next.allow_write = calls > 1;
                Ok(next)
            },
            |result| {
                observations += 1;
                if observations == 1 {
                    assert!(matches!(result, Err(crate::CliError::PermissionDenied)));
                    tx.send(DurableWorkerControl::Wake).unwrap();
                } else {
                    let result = result.unwrap();
                    assert_eq!(result.len(), 1);
                    assert!(result[0].error.is_none());
                    tx.send(DurableWorkerControl::Stop).unwrap();
                }
            },
        )
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(observations, 2);
        assert_eq!(
            read_web_log_messages(&context, &session, 0, 10)
                .unwrap()
                .len(),
            1
        );
        assert!(
            DurableSchedulerQueue::new(context, session)
                .claim(30, 10)
                .unwrap()
                .messages
                .is_empty()
        );
    }
    #[test]
    fn durable_worker_preserves_tasks_while_mode_or_scheduler_is_disabled() {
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
        let session = poem_protocol::SessionId::new("worker-mode-switch").unwrap();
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
        let task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"answer","content":"tea"})).unwrap();
        DurableSchedulerQueue::new(context.clone(), session.clone())
            .enqueue(&task)
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut pass = 0;
        let mut observations = 0;
        run_durable_record_tasks(
            &session,
            30,
            10,
            Duration::from_secs(3600),
            &rx,
            || {
                pass += 1;
                let mut next = context.clone();
                next.runtime_config.project.legacy_extra.insert(
                    "memoryScheduler".into(),
                    serde_json::json!({"enabled":pass!=2}),
                );
                if pass == 1 {
                    next.runtime_config
                        .project
                        .legacy_extra
                        .insert("memoryMode".into(), serde_json::json!("native"));
                }
                Ok(next)
            },
            |result| {
                observations += 1;
                let result = result.unwrap();
                if observations <= 2 {
                    assert!(result.is_empty());
                    assert!(
                        read_web_log_messages(&context, &session, 0, 10)
                            .unwrap()
                            .is_empty()
                    );
                    tx.send(DurableWorkerControl::Wake).unwrap();
                } else {
                    assert_eq!(result.len(), 1);
                    assert!(result[0].error.is_none());
                    tx.send(DurableWorkerControl::Stop).unwrap();
                }
            },
        )
        .unwrap();
        assert_eq!(pass, 3);
        assert_eq!(
            read_web_log_messages(&context, &session, 0, 10)
                .unwrap()
                .len(),
            1
        );
    }
    #[test]
    fn durable_worker_stops_before_claim_on_stop_or_owner_disconnect() {
        let session = poem_protocol::SessionId::new("worker-stop").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(DurableWorkerControl::Stop).unwrap();
        run_durable_record_tasks(
            &session,
            30,
            10,
            Duration::from_secs(1),
            &rx,
            || panic!("must not claim after stop"),
            |_| panic!("must not dispatch"),
        )
        .unwrap();
        drop(tx);
        run_durable_record_tasks(
            &session,
            30,
            10,
            Duration::from_secs(1),
            &rx,
            || panic!("owner disconnected"),
            |_| panic!("must not dispatch"),
        )
        .unwrap();
        assert!(
            run_durable_record_tasks(
                &session,
                30,
                10,
                Duration::ZERO,
                &rx,
                || panic!("invalid configuration"),
                |_| {}
            )
            .is_err()
        );
    }
    #[test]
    fn durable_query_retry_submits_one_stable_update() {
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
        let session = poem_protocol::SessionId::new("durable-query").unwrap();
        let access = crate::memory::memory_access_context(&context, &session);
        let cube = access.workspace_id.clone();
        let path = crate::memory::persistent_memory_database_path(&context);
        let setup_cube = cube.clone();
        let setup_access = access.clone();
        crate::memory::run_memory_async(
            async move {
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let store = SqliteMemoryStore::new(path).await?;
                store.ensure_memos_identity(&setup_access).await?;
                store
                    .create_memos_cube(&setup_access, &setup_cube, "Cube", None)
                    .await?;
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
        let query:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"query","content":"tea?"})).unwrap();
        let queue = DurableSchedulerQueue::new(context.clone(), session.clone());
        queue.enqueue(&query).unwrap();
        let first = queue.claim(30, 1).unwrap();
        let services = std::sync::Arc::new(
            SqliteAddServices::new(
                crate::memory::persistent_memory_database_path(&context),
                access,
                cube,
                context.timeout,
            )
            .unwrap(),
        );
        let handler = poem_memory::memos_conversation_handler::QueryMessageHandler::new(services);
        queue.execute_claimed(&first, 30, &handler).unwrap();
        queue.enqueue(&query).unwrap();
        // Execute the retried query directly: the earlier update stays waiting.
        let replay = queue.claim(30, 10).unwrap();
        let query_group = ClaimedSchedulerTasks {
            token: replay.token.clone(),
            messages: replay
                .messages
                .iter()
                .filter(|message| message.label == "query")
                .cloned()
                .collect(),
        };
        queue.execute_claimed(&query_group, 30, &handler).unwrap();
        assert_eq!(
            replay
                .messages
                .iter()
                .filter(|message| message.label == "mem_update")
                .count(),
            1
        );
        assert!(queue.claim(30, 10).unwrap().messages.is_empty());
        assert_eq!(
            read_web_log_messages(&context, &session, 0, 10)
                .unwrap()
                .len(),
            1
        );
    }
    #[test]
    fn query_followup_executes_and_tracks_both_tasks() {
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
        let session = poem_protocol::SessionId::new("query-route").unwrap();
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
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = seen.clone();
        let handler = std::sync::Arc::new(move |messages: &[ScheduleMessageItem]| {
            captured.lock().unwrap().extend_from_slice(messages);
            Ok(serde_json::json!({"updated":messages.len()}))
        });
        let business =
            dispatch_query_with_update_handler(&context, &session, "tea?", handler).unwrap();
        let updates = seen.lock().unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].label, "mem_update");
        assert_eq!(updates[0].content, "tea?");
        assert_eq!(updates[0].task_id.as_deref(), Some(business.as_str()));
        drop(updates);
        let page = read_web_log_messages(&context, &session, 0, 10).unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].1["memcube_log_content"][0]["role"], "user");
        let access = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                let status = store
                    .business_task_status(
                        &access,
                        "root",
                        &business,
                        chrono::Utc::now().timestamp(),
                    )
                    .await?
                    .unwrap();
                assert_eq!(status["item_count"], 2);
                assert_eq!(status["status"], "completed");
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
        let failed =
            std::sync::Arc::new(|_: &[ScheduleMessageItem]| Err("retrieval failed".to_string()));
        assert!(
            dispatch_query_with_update_handler(&context, &session, "other", failed)
                .unwrap_err()
                .to_string()
                .contains("retrieval failed")
        );
    }
    use poem_memory::{
        memos_dispatcher::SchedulerDispatcher, memos_local_queue::SchedulerLocalQueue,
    };
    use std::sync::Arc;
    #[test]
    fn monitor_reads_resolve_canonical_changes_and_hide_deleted_records() {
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
        let session = poem_protocol::SessionId::new("monitor-read").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let entry = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "fact",
            "before",
            "conversation",
            None,
            serde_json::json!({"status":"activated","mem_cube_id":cube}),
        )
        .unwrap();
        let durable = DurableSchedulerQueue::new(context.clone(), session.clone());
        let task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"root","mem_cube_id":cube,"label":"add","content":"queued","session_id":session.as_str()})).unwrap();
        durable.enqueue(&task).unwrap();
        let reopened = DurableSchedulerQueue::new(context.clone(), session.clone());
        let claimed = reopened.claim(60, 10).unwrap();
        assert_eq!(claimed.messages.len(), 1);
        assert_eq!(claimed.messages[0].item_id, task.item_id);
        assert!(durable.claim(60, 10).unwrap().messages.is_empty());
        assert!(!durable.renew(&task.item_id, "wrong", 60).unwrap());
        assert!(reopened.renew(&task.item_id, &claimed.token, 120).unwrap());
        assert!(!durable.acknowledge(&task.item_id, "wrong").unwrap());
        assert!(reopened.acknowledge(&task.item_id, &claimed.token).unwrap());
        durable.enqueue(&task).unwrap();
        let live = durable.claim(3, 10).unwrap();
        let wrong = ClaimedSchedulerTasks {
            token: "wrong".into(),
            messages: live.messages.clone(),
        };
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let handler = |_: &[ScheduleMessageItem]| {
            calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(4200));
            Ok(serde_json::json!("done"))
        };
        assert!(durable.execute_claimed(&wrong, 3, &handler).is_err());
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 0);
        let mut changed = ClaimedSchedulerTasks {
            token: live.token.clone(),
            messages: live.messages.clone(),
        };
        changed.messages[0].content = "tampered".into();
        assert!(durable.execute_claimed(&changed, 3, &handler).is_err());
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert_eq!(
            durable.execute_claimed(&live, 3, &handler).unwrap(),
            serde_json::json!("done")
        );
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!(durable.claim(3, 10).unwrap().messages.is_empty());
        durable.enqueue(&task).unwrap();
        let live = durable.claim(3, 10).unwrap();
        let failed = |_: &[ScheduleMessageItem]| Err("intentional failure".to_string());
        assert!(durable.execute_claimed(&live, 3, &failed).is_err());
        assert!(
            !durable.renew(&task.item_id, &live.token, 3).unwrap(),
            "handler failure releases ownership while retaining delayed work"
        );
        let mut handled = task.clone();
        handled.item_id = uuid::Uuid::new_v4().to_string();
        handled.label = "handled".into();
        durable.enqueue(&handled).unwrap();
        let mut unsupported = task.clone();
        unsupported.item_id = uuid::Uuid::new_v4().to_string();
        unsupported.label = "unsupported".into();
        durable.enqueue(&unsupported).unwrap();
        let mut handlers = std::collections::BTreeMap::<
            String,
            std::sync::Arc<dyn poem_memory::memos_dispatcher::MessageHandler>,
        >::new();
        handlers.insert(
            "handled".into(),
            std::sync::Arc::new(|messages: &[ScheduleMessageItem]| {
                assert_eq!(messages.len(), 1);
                std::thread::sleep(Duration::from_millis(4200));
                Ok(serde_json::json!("dispatched"))
            }),
        );
        let outcomes = durable.dispatch_once(3, 10, &handlers).unwrap();
        assert_eq!(outcomes.len(), 2);
        assert_eq!(
            outcomes[0].result,
            Some(serde_json::json!("dispatched")),
            "dispatch failure: {:?}",
            outcomes[0].error
        );
        assert!(
            outcomes[1]
                .error
                .as_ref()
                .unwrap()
                .contains("no durable scheduler handler")
        );
        assert!(
            read_memory_monitor(&context, &session, MonitorKind::Activation, 10)
                .unwrap()
                .is_none()
        );
        update_working_monitor(&context, &session, &[entry.id.clone()], 0, 10).unwrap();
        update_activation_monitor(&context, &session, 2, 0).unwrap();
        let view = read_memory_monitor(&context, &session, MonitorKind::Working, 0)
            .unwrap()
            .unwrap();
        assert_eq!(view.info.memory_count, 1);
        assert!(view.memories.is_empty());
        assert_eq!(view.info.max_capacity, Some(10));
        let path = crate::memory::persistent_memory_database_path(&context);
        let access = crate::memory::memory_access_context(&context, &session);
        let mut changed = entry.clone();
        changed.value = "after".into();
        crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                store
                    .revise_memory_batch(
                        &access,
                        &[(
                            changed.id,
                            changed
                                .metadata
                                .get("version")
                                .and_then(serde_json::Value::as_u64)
                                .unwrap_or(1),
                            Some(changed.value),
                            changed.metadata,
                        )],
                    )
                    .await?;
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
        for kind in [MonitorKind::Working, MonitorKind::Activation] {
            let view = read_memory_monitor(&context, &session, kind, 1)
                .unwrap()
                .unwrap();
            assert_eq!(view.memories[0].memory, "after");
            assert_eq!(view.info.top_memories, vec!["after"]);
        }
        assert!(
            crate::memory::delete_persistent_memory(&context, &session, "fact", "test deletion")
                .unwrap()
        );
        for kind in [MonitorKind::Working, MonitorKind::Activation] {
            assert_eq!(
                read_memory_monitor(&context, &session, kind, 10)
                    .unwrap()
                    .unwrap()
                    .info
                    .memory_count,
                0
            );
        }
        let mut stranger = context.clone();
        stranger.config.insert("userId".into(), "stranger".into());
        assert!(read_memory_monitor(&stranger, &session, MonitorKind::Working, 10).is_err());
    }
    #[test]
    fn durable_record_registry_executes_real_canonical_add_handler() {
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
        let session = poem_protocol::SessionId::new("durable-record").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let entry = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "fact",
            "Rust fact",
            "conversation",
            None,
            serde_json::json!({"status":"activated","mem_cube_id":cube}),
        )
        .unwrap();
        let durable = DurableSchedulerQueue::new(context.clone(), session.clone());
        let record_task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"add","content":serde_json::to_string(&[entry.id.clone()]).unwrap()})).unwrap();
        durable.enqueue(&record_task).unwrap();
        let outcomes = dispatch_durable_record_tasks(&context, &session, 30, 10).unwrap();
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].error.is_none());
        assert_eq!(outcomes[0].result.as_ref().unwrap()[0]["added"], 1);
        assert_eq!(
            read_web_log_messages(&context, &session, 0, 10)
                .unwrap()
                .len(),
            1
        );
        durable.enqueue(&record_task).unwrap();
        let retried = dispatch_durable_record_tasks(&context, &session, 30, 10).unwrap();
        assert!(retried[0].error.is_none());
        assert_eq!(
            read_web_log_messages(&context, &session, 0, 10)
                .unwrap()
                .len(),
            1,
            "retry preserves the first log instead of duplicating it"
        );
    }
    #[test]
    fn production_add_hook_recovers_existing_tasks_before_new_work() {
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
        let session = poem_protocol::SessionId::new("add-recovery").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let entry = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "fact",
            "Rust fact",
            "conversation",
            None,
            serde_json::json!({"mem_cube_id":cube}),
        )
        .unwrap();
        let old:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"item_id":"older-add","task_id":"older-business","user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"add","content":serde_json::to_string(&[entry.id.clone()]).unwrap()})).unwrap();
        DurableSchedulerQueue::new(context.clone(), session.clone())
            .enqueue(&old)
            .unwrap();
        let current = dispatch_added_memories(&context, &session, &[entry.id])
            .unwrap()
            .unwrap();
        let logs = read_web_log_messages(&context, &session, 0, 10).unwrap();
        assert_eq!(logs.len(), 2);
        assert_eq!(logs[0].1["task_id"], "older-business");
        assert_eq!(logs[1].1["task_id"], current);
        assert!(
            DurableSchedulerQueue::new(context.clone(), session.clone())
                .claim(30, 10)
                .unwrap()
                .messages
                .is_empty()
        );
        let access = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                assert_eq!(
                    store
                        .business_task_status(
                            &access,
                            "root",
                            "older-business",
                            chrono::Utc::now().timestamp()
                        )
                        .await?
                        .unwrap()["status"],
                    "completed"
                );
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
    #[test]
    fn extraction_change_log_route_uses_shared_context_identity_and_real_handler() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = poem_protocol::SessionId::new("extracted-route").unwrap();
        context.config.remove("userId");
        context.config.remove("accountId");
        assert_eq!(
            crate::memory::memory_access_context(&context, &session)
                .user_id
                .as_deref(),
            Some("root")
        );
        let cube = crate::memory::memory_workspace_id(dir.path());
        let entry = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "fact",
            "Rust fact",
            "conversation",
            None,
            serde_json::json!({"status":"activated","mem_cube_id":cube}),
        )
        .unwrap();
        let task_id = dispatch_added_memories(&context, &session, &[entry.id.clone()])
            .unwrap()
            .unwrap();
        record_query_monitor(&context, &session, "tea?", Some(vec!["tea".into()]), 10).unwrap();
        assert_eq!(
            load_query_monitor(&context, &session, 1000)
                .unwrap()
                .queries_with_timesort(true)
                .unwrap(),
            vec!["tea?"]
        );
        struct Keywords;
        impl poem_memory::SideQueryProvider for Keywords {
            fn query(&self, _: &str, user: &str) -> Result<String, poem_memory::SideQueryError> {
                assert!(user.contains("coffee?"));
                Ok("[\"coffee\"]".into())
            }
        }
        assert_eq!(
            monitor_query_with_provider(&context, &session, "coffee?", 10, &Keywords).unwrap(),
            vec!["coffee"]
        );
        assert_eq!(
            load_query_monitor(&context, &session, 1000)
                .unwrap()
                .keyword_counts()
                .unwrap()["coffee"],
            1
        );
        let working =
            update_working_monitor(&context, &session, &[entry.id.clone()], 0, 10).unwrap();
        assert_eq!(working[0].memory, "Rust fact");
        assert!(update_working_monitor(&context, &session, &["missing".into()], 0, 10).is_err());
        assert_eq!(
            update_working_monitor(&context, &session, &[], 1, 10).unwrap()[0].id,
            entry.id
        );
        struct Selection;
        impl poem_memory::SideQueryProvider for Selection {
            fn query(&self, _: &str, user: &str) -> Result<String, poem_memory::SideQueryError> {
                Ok(if user.contains("Memory Reranking Task") {
                    r#"{"new_order":[0],"reasoning":"fact"}"#
                } else {
                    r#"{"relevant_memories":[0],"filtered_count":0,"reasoning":"fact"}"#
                }
                .into())
            }
        }
        let replacement = replace_working_memory_with_provider(
            &context,
            &session,
            &[entry.id.clone()],
            10,
            0,
            0.75,
            1,
            &Selection,
        )
        .unwrap();
        assert!(replacement.failures.is_empty());
        assert_eq!(replacement.memories[0].id, entry.id);
        let page = read_web_log_messages(&context, &session, 0, 1).unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].1["metadata"], serde_json::json!([]));
        assert!(
            read_web_log_messages(&context, &session, page[0].0, 1)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            read_web_log_messages(&context, &session, 0, 1).unwrap(),
            page,
            "read is non-destructive"
        );
        assert!(read_web_log_messages(&context, &session, -1, 1).is_err());
        let mut stranger = context.clone();
        stranger.config.insert("userId".into(), "stranger".into());
        assert!(read_web_log_messages(&stranger, &session, 0, 1).is_err());
        assert!(
            monitor_query_with_provider(&stranger, &session, "must not reach model", 10, &Keywords)
                .is_err()
        );
        let answer_task = dispatch_answer(&context, &session, "Remembered tea").unwrap();
        let answer_page = read_web_log_messages(&context, &session, page[0].0, 1).unwrap();
        assert_eq!(answer_page[0].1["task_id"], answer_task);
        assert_eq!(
            answer_page[0].1["memcube_log_content"][0]["content"],
            "[Assistant] Remembered tea"
        );
        let access = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                assert_eq!(
                    store
                        .business_task_status(
                            &access,
                            "root",
                            &task_id,
                            chrono::Utc::now().timestamp()
                        )
                        .await?
                        .unwrap()["status"],
                    "completed"
                );
                let events = store.memory_events(&access, "root", &cube, 0, 10).await?;
                assert_eq!(events.len(), 2);
                assert_eq!(
                    events[0].1["memcube_log_content"][0]["content"],
                    "Rust fact"
                );
                Ok(())
            },
            Duration::from_secs(10),
        )
        .unwrap();
        context.allow_write = false;
        assert!(dispatch_added_memories(&context, &session, &[]).is_err());
    }
    #[test]
    fn add_handler_reads_real_records_and_persists_isolated_change_logs() {
        use poem_db::{MemoryEntry, MemoryScope, MemoryStore};
        use poem_memory::memos_add_handler::{AddHandlerServices, AddMessageHandler};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory.sqlite");
        let workspace = dir.path().to_path_buf();
        let session = poem_protocol::SessionId::new("add-handler").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("alice".into()), None);
        let mut original = MemoryEntry::new(
            session.clone(),
            MemoryScope::User,
            "original".into(),
            "before".into(),
        );
        original.workspace_id = "workspace".into();
        original.owner_user_id = Some("alice".into());
        original.metadata["mem_cube_id"] = serde_json::json!("cube");
        let mut updated = original.clone();
        updated.id = uuid::Uuid::now_v7().to_string();
        updated.key = "updated".into();
        updated.value = "after".into();
        updated.metadata["info"] = serde_json::json!({"merged_from":[original.id]});
        let ids = vec![original.id.clone(), updated.id.clone()];
        let database = path.clone();
        let registry_access = access.clone();
        crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(database).await?;
                store.ensure_session(&session, &workspace).await?;
                store.ensure_memos_identity(&registry_access).await?;
                store
                    .create_memos_cube(&registry_access, "cube", "Test", None)
                    .await?;
                store.save_memory(original).await?;
                store.save_memory(updated).await
            },
            Duration::from_secs(10),
        )
        .unwrap();
        let services = Arc::new(
            SqliteAddServices::new(
                path.clone(),
                access.clone(),
                "cube".into(),
                Duration::from_secs(10),
            )
            .unwrap(),
        );
        assert!(services.get("bob", "cube", &ids[0]).is_err());
        assert!(services.get("alice", "other", &ids[0]).is_err());
        let message:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"alice","mem_cube_id":"cube","label":"add","content":serde_json::to_string(&ids).unwrap()})).unwrap();
        let report = AddMessageHandler::new(services).process(&message).unwrap();
        assert_eq!(report["added"], 1);
        assert_eq!(report["updated"], 1);
        let logs = crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                let events = store.memory_events(&access, "alice", "cube", 0, 10).await?;
                assert!(
                    store
                        .memory_events(&access, "bob", "cube", 0, 10)
                        .await
                        .is_err()
                );
                store
                    .submit_memory_events(&access, "alice", "cube", &[events[0].1.clone()])
                    .await?;
                let mut conflicting = events[0].1.clone();
                conflicting["log_content"] = serde_json::json!("different");
                assert!(
                    store
                        .submit_memory_events(&access, "alice", "cube", &[conflicting])
                        .await
                        .is_err()
                );
                let malformed =
                    serde_json::json!({"item_id":"invalid","user_id":"bob","mem_cube_id":"cube"});
                assert!(
                    store
                        .submit_memory_events(
                            &access,
                            "alice",
                            "cube",
                            &[events[0].1.clone(), malformed]
                        )
                        .await
                        .is_err()
                );
                assert_eq!(
                    store
                        .memory_events(&access, "alice", "cube", events[0].0, 10)
                        .await?
                        .len(),
                    0
                );
                Ok(events)
            },
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(logs.len(), 1);
        assert_eq!(
            logs[0].1["memcube_log_content"][1]["original_content"],
            "before"
        );
    }
    #[test]
    fn dispatcher_status_is_durable_and_rejects_foreign_user() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks.sqlite");
        let session = poem_protocol::SessionId::new("scheduler").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("alice".into()), None);
        let tracker = Arc::new(
            SqliteTaskTracker::new(path.clone(), access.clone(), Duration::from_secs(10)).unwrap(),
        );
        let mut dispatcher = SchedulerDispatcher::new(
            Arc::new(SchedulerLocalQueue::new(0, Some("test".into()))),
            tracker,
            2,
        )
        .unwrap();
        dispatcher
            .register(
                "count".into(),
                Arc::new(|messages: &[ScheduleMessageItem]| Ok(serde_json::json!(messages.len()))),
            )
            .unwrap();
        let message:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"alice","mem_cube_id":"cube","label":"count","content":"input","task_id":"batch"})).unwrap();
        let mut foreign = message.clone();
        foreign.user_id = "bob".into();
        assert!(dispatcher.enqueue(foreign).is_err());
        dispatcher.enqueue(message).unwrap();
        assert_eq!(dispatcher.dispatch_once(10).unwrap()[0].status, "completed");
        drop(dispatcher);
        let state = crate::memory::run_memory_async(
            async move {
                SqliteMemoryStore::new(path)
                    .await?
                    .business_task_status(&access, "alice", "batch", chrono::Utc::now().timestamp())
                    .await
            },
            Duration::from_secs(10),
        )
        .unwrap()
        .unwrap();
        assert_eq!(state["status"], "completed");
        assert_eq!(state["item_count"], 1);
    }
}

#[cfg(test)]
mod preference_routing_tests {
    use super::*;
    use poem_db::MemoryStore;
    use poem_memory::memos_pref_add_handler::PreferenceAddServices;
    #[test]
    fn configured_preference_task_rejects_foreign_owner_before_api_configuration() {
        let context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        let services = ConfiguredPreferenceAddServices { context };
        let task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"foreign-owner","mem_cube_id":"foreign-cube","session_id":"preference-route","label":"pref_add","content":"[]"})).unwrap();
        let error = services
            .extract_and_add(&task, &[], &serde_json::Map::new())
            .unwrap_err();
        assert_eq!(error, "preference task ownership mismatch");
    }
    #[test]
    fn production_preference_registry_uses_http_and_original_session_storage() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let server_stop = stop.clone();
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            let mut models = 0;
            let mut embeddings = 0;
            while !server_stop.load(std::sync::atomic::Ordering::SeqCst)
                && std::time::Instant::now() < deadline
            {
                let (mut socket, _) = match listener.accept() {
                    Ok(value) => value,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                let end = loop {
                    let read = socket.read(&mut buffer).unwrap();
                    assert!(read > 0);
                    bytes.extend_from_slice(&buffer[..read]);
                    if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&bytes[..end]);
                        let size = header
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|size| size.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + size {
                            break end;
                        }
                    }
                };
                let header = String::from_utf8_lossy(&bytes[..end]);
                let path = header
                    .lines()
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap();
                let body: serde_json::Value = serde_json::from_slice(&bytes[end + 4..]).unwrap();
                let (content_type, response) = if path == "/v1/embeddings" {
                    embeddings += 1;
                    assert_eq!(body["model"], "embed-test");
                    (
                        "application/json",
                        serde_json::json!({"data":[{"index":0,"embedding":[1.0,0.0]}]}).to_string(),
                    )
                } else {
                    assert_eq!(path, "/v1/chat/completions");
                    assert_eq!(body["model"], "pref-test");
                    models += 1;
                    let content = "[{\"explicit_preference\":\"tea\",\"implicit_preference\":\"tea\",\"context_summary\":\"User likes tea\"}]";
                    // Non-streaming request: the client parses `choices[0].message` as JSON.
                    let completion = serde_json::json!({"id":"pref-response","model":"pref-test","choices":[{"index":0,"message":{"role":"assistant","content":content},"finish_reason":"stop"}]});
                    ("application/json", completion.to_string())
                };
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len()).unwrap();
            }
            (models, embeddings)
        });
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
                .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context.timeout = Duration::from_secs(10);
        context.runtime_config.project.sandbox = None;
        context.runtime_config.project.api.base_url = Some(format!("{endpoint}/v1"));
        context.runtime_config.project.api.api_key = Some("test-key".into());
        context.runtime_config.project.api.model = Some("pref-test".into());
        context.runtime_config.project.api.provider = Some("openai".into());
        context.runtime_config.project.api.format = "openai".into();
        context.runtime_config.project.api.retry_count = Some(0);
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        context.runtime_config.project.legacy_extra.insert("memoryEmbedding".into(),serde_json::json!({"model":"embed-test","dimensions":2,"baseUrl":format!("{endpoint}/v1"),"apiKey":"test-key"}));
        let original = poem_protocol::SessionId::new("preference-original").unwrap();
        let worker = poem_protocol::SessionId::new("preference-worker").unwrap();
        let access = crate::memory::memory_access_context(&context, &original);
        let cube = access.workspace_id.clone();
        let path = crate::memory::persistent_memory_database_path(&context);
        let workspace = context.workspace_root.clone();
        let identity = access.clone();
        let session = original.clone();
        crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                store.ensure_session(&session, &workspace).await?;
                store.ensure_memos_identity(&identity).await?;
                store
                    .create_memos_cube(&identity, &identity.workspace_id, "Workspace", None)
                    .await?;
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
        let task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":access.user_id,"mem_cube_id":cube,"session_id":original.as_str(),"label":"pref_add","content":"[{\"role\":\"user\",\"content\":\"I like tea\"}]","timestamp":"2026-10-12T12:00:00Z","info":{"source_task":"http-test"},"user_context":{"project_id":"project"}})).unwrap();
        DurableSchedulerQueue::new(context.clone(), original.clone())
            .enqueue(&task)
            .unwrap();
        let dispatched = dispatch_durable_record_tasks(&context, &worker, 30, 10);
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let counts = server.join().unwrap();
        let outcomes = dispatched.unwrap();
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].error.is_none(), "{:?}", outcomes[0].error);
        assert_eq!(counts, (2, 4));
        assert_eq!(
            outcomes[0].result.as_ref().unwrap()[0]["pref_ids"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let path = crate::memory::persistent_memory_database_path(&context);
        crate::memory::run_memory_async(
            async move {
                let store = SqliteMemoryStore::new(path).await?;
                let memories = store.list_memories_authorized(&access).await?;
                assert_eq!(memories.len(), 2);
                for memory in memories {
                    assert_eq!(memory.thread_id, original);
                    assert_eq!(memory.metadata["source_task"], "http-test");
                    assert_eq!(memory.metadata["project_id"], "project");
                }
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
}
