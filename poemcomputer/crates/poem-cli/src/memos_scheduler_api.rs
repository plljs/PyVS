//! Typed facade for the configured durable scheduler and explicit Cube scopes.

use crate::{CliContext, CliError, memos_scheduler_runtime::DurableSchedulerQueue};
use poem_i18n::{t, t_with_params};
use poem_memory::memos_scheduler::ScheduleMessageItem;
use poem_protocol::SessionId;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedulerBackend {
    Sqlite,
    Redis,
    RabbitMq,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchedulerApiError {
    UnsupportedBackend(SchedulerBackend),
    ConfigurationRequired(SchedulerBackend),
    InvalidConfiguration(String),
}

impl std::fmt::Display for SchedulerApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedBackend(backend) => write!(
                f,
                "{}",
                t_with_params(
                    "cli.memosSchedulerApi.unsupportedBackend",
                    &[("backend", &format!("{backend:?}"))]
                )
            ),
            Self::ConfigurationRequired(backend) => write!(
                f,
                "{}",
                t_with_params(
                    "cli.memosSchedulerApi.configurationRequired",
                    &[("backend", &format!("{backend:?}"))]
                )
            ),
            Self::InvalidConfiguration(reason) => write!(
                f,
                "{}",
                t_with_params(
                    "cli.memosSchedulerApi.invalidTransportConfig",
                    &[("reason", reason.as_str())]
                )
            ),
        }
    }
}
impl std::error::Error for SchedulerApiError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnqueueReceipt {
    pub task_id: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimRequest {
    pub lease_seconds: i64,
    pub limit: usize,
}
#[derive(Debug, Clone, PartialEq)]
pub struct ClaimSnapshot {
    pub fencing_token: String,
    pub tasks: Vec<ScheduleMessageItem>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryMetadata {
    pub count: u64,
    pub retry_at: Option<String>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct TaskSnapshot {
    pub task_id: String,
    pub status: String,
    pub error: Option<String>,
    pub retry: RetryMetadata,
    pub raw: Value,
}
#[derive(Debug, Clone, PartialEq)]
pub struct WaitSnapshot {
    pub tasks: Vec<TaskSnapshot>,
    pub complete: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlState {
    Paused,
}

pub struct SchedulerApi {
    queue: DurableSchedulerQueue,
    context: CliContext,
    session: SessionId,
    cube: Option<String>,
    controls: Arc<Mutex<BTreeMap<String, ControlState>>>,
}

impl SchedulerApi {
    pub fn new(context: CliContext, session: SessionId) -> Self {
        Self {
            queue: DurableSchedulerQueue::new(context.clone(), session.clone()),
            context,
            session,
            cube: None,
            controls: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }
    /// Bind a canonical Cube; aliases are resolved by the MOS facade.
    pub fn for_cube(
        context: CliContext,
        session: SessionId,
        cube: String,
    ) -> Result<Self, CliError> {
        let queue =
            DurableSchedulerQueue::for_cube(context.clone(), session.clone(), cube.clone())?;
        Ok(Self {
            queue,
            context,
            session,
            cube: Some(cube),
            controls: Arc::new(Mutex::new(BTreeMap::new())),
        })
    }
    fn cube_id(&self, access: &poem_db::MemoryAccessContext) -> String {
        self.cube
            .clone()
            .unwrap_or_else(|| access.workspace_id.clone())
    }
    pub fn try_with_backend(
        context: CliContext,
        session: SessionId,
        backend: SchedulerBackend,
    ) -> Result<Self, SchedulerApiError> {
        match backend {
            SchedulerBackend::RabbitMq => {
                return Err(SchedulerApiError::UnsupportedBackend(backend));
            }
            SchedulerBackend::Redis => {
                if crate::memos_redis_scheduler::runtime_config(&context)
                    .map_err(|e| SchedulerApiError::InvalidConfiguration(e.to_string()))?
                    .is_none()
                {
                    return Err(SchedulerApiError::ConfigurationRequired(backend));
                }
            }
            SchedulerBackend::Sqlite => {
                if crate::memos_redis_scheduler::runtime_config(&context)
                    .map_err(|e| SchedulerApiError::InvalidConfiguration(e.to_string()))?
                    .is_some()
                {
                    return Err(SchedulerApiError::InvalidConfiguration(t(
                        "cli.memosSchedulerApi.redisSqliteConflict",
                    )));
                }
            }
        }
        Ok(Self::new(context, session))
    }
    pub fn enqueue(&self, message: ScheduleMessageItem) -> Result<EnqueueReceipt, CliError> {
        let task_id = message.item_id.clone();
        self.queue.enqueue(&message)?;
        Ok(EnqueueReceipt { task_id })
    }
    pub fn claim(&self, request: ClaimRequest) -> Result<ClaimSnapshot, CliError> {
        if self.is_paused()? {
            return Ok(ClaimSnapshot {
                fencing_token: String::new(),
                tasks: Vec::new(),
            });
        }
        let claimed = self.queue.claim(request.lease_seconds, request.limit)?;
        Ok(ClaimSnapshot {
            fencing_token: claimed.token,
            tasks: claimed.messages,
        })
    }
    pub fn acknowledge(&self, task_id: &str, fencing_token: &str) -> Result<bool, CliError> {
        self.queue.acknowledge(task_id, fencing_token)
    }
    pub fn renew(
        &self,
        task_id: &str,
        fencing_token: &str,
        lease_seconds: i64,
    ) -> Result<bool, CliError> {
        if lease_seconds < 1 {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosSchedulerApi.leasePositive"),
            });
        }
        self.queue.renew(task_id, fencing_token, lease_seconds)
    }
    pub fn cancel_claimed(&self, task_id: &str, fencing_token: &str) -> Result<bool, CliError> {
        self.queue.cancel_claimed(task_id, fencing_token)
    }
    pub fn fail(
        &self,
        task_ids: &[String],
        fencing_token: &str,
        error: &str,
        retry_delay_seconds: i64,
    ) -> Result<bool, CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        if crate::memos_redis_scheduler::runtime_config(&self.context)?.is_some() {
            crate::memos_redis_scheduler::validate_receipt_scope(
                fencing_token,
                self.cube.as_deref(),
            )?;
        }
        if let Some(result) = crate::memos_redis_scheduler::runtime_fail(
            &self.context,
            &self.session,
            task_ids,
            fencing_token,
            error,
            retry_delay_seconds,
        )? {
            return Ok(result);
        }
        if task_ids.is_empty()
            || task_ids.len() > 1000
            || task_ids.iter().any(|id| id.trim().is_empty())
        {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosSchedulerApi.invalidFailureBatch"),
            });
        }
        if retry_delay_seconds < 0 || error.trim().is_empty() {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosSchedulerApi.invalidRetryMetadata"),
            });
        }
        let access = crate::memory::memory_access_context(&self.context, &self.session);
        let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
        let cube = self.cube_id(&access);
        let path = crate::memory::persistent_memory_database_path(&self.context);
        let ids = task_ids.to_vec();
        let token = fencing_token.to_string();
        let error = error.to_string();
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store
                    .fail_scheduler_tasks(
                        &access,
                        &user,
                        &cube,
                        &ids,
                        &token,
                        &error,
                        chrono::Utc::now().timestamp(),
                        retry_delay_seconds,
                    )
                    .await
            },
            self.context.timeout,
        )
    }
    pub fn status(&self, task_ids: &[String]) -> Result<Vec<Option<TaskSnapshot>>, CliError> {
        if let Some(values) = crate::memos_redis_scheduler::runtime_status_for_cube(
            &self.context,
            &self.session,
            self.cube.as_deref(),
            task_ids,
        )? {
            return Ok(values
                .into_iter()
                .enumerate()
                .map(|(index, value)| value.map(|raw| parse_snapshot(&task_ids[index], raw)))
                .collect());
        }
        if task_ids.is_empty()
            || task_ids.len() > 1000
            || task_ids.iter().any(|id| id.trim().is_empty())
        {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosSchedulerApi.invalidStatusBatch"),
            });
        }
        let access = crate::memory::memory_access_context(&self.context, &self.session);
        let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
        let cube = self.cube_id(&access);
        let path = crate::memory::persistent_memory_database_path(&self.context);
        let ids = task_ids.to_vec();
        let query_ids = ids.clone();
        let values = crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store
                    .scheduler_task_statuses(
                        &access,
                        &user,
                        &cube,
                        &query_ids,
                        chrono::Utc::now().timestamp(),
                    )
                    .await
            },
            self.context.timeout,
        )?;
        Ok(values
            .into_iter()
            .enumerate()
            .map(|(index, value)| value.map(|raw| parse_snapshot(&ids[index], raw)))
            .collect())
    }
    pub fn business_task_status(&self, task_id: &str) -> Result<Option<Value>, CliError> {
        if crate::memos_redis_scheduler::runtime_config(&self.context)?.is_some() {
            return crate::memos_redis_scheduler::runtime_business_status_for_cube(
                &self.context,
                &self.session,
                self.cube.as_deref(),
                task_id,
            );
        }
        let access = crate::memory::memory_access_context(&self.context, &self.session);
        let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
        let cube = self.cube_id(&access);
        let task_id = task_id.to_owned();
        let path = crate::memory::persistent_memory_database_path(&self.context);
        crate::memory::run_memory_async(
            async move {
                poem_db::sqlite_async::SqliteMemoryStore::new(path)
                    .await?
                    .cube_business_task_status(
                        &access,
                        &user,
                        &cube,
                        &task_id,
                        chrono::Utc::now().timestamp(),
                    )
                    .await
            },
            self.context.timeout,
        )
    }
    pub fn all_task_statuses(&self) -> Result<BTreeMap<String, TaskSnapshot>, CliError> {
        Ok(self
            .all_status_values()?
            .into_iter()
            .map(|(id, raw)| {
                let task = parse_snapshot(&id, raw);
                (id, task)
            })
            .collect())
    }
    /// Read-only transport snapshot. Redis stream/group/retry counters are read
    /// directly; per-task queue entries retain the durable tracker identities.
    pub fn snapshot(&self) -> Result<Value, CliError> {
        let access = crate::memory::memory_access_context(&self.context, &self.session);
        let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
        let cube = self.cube_id(&access);
        if crate::memos_redis_scheduler::runtime_config(&self.context)?.is_some() {
            let tasks = self.all_status_values()?;
            let streams = crate::memos_redis_scheduler::runtime_stream_snapshots(
                &self.context,
                &self.session,
                self.cube.as_deref(),
            )?;
            let queue = tasks
                .iter()
                .filter(|(_, task)| {
                    matches!(task["status"].as_str(), Some("waiting" | "in_progress"))
                        || (task["status"] == "failed" && !task["retry_at"].is_null())
                })
                .map(|(id, task)| {
                    serde_json::json!({"task_id":id,"cube_id":cube,
                    "payload":{"label":task["task_type"]},"stream_key":task["stream_key"],
                    "in_progress":task["status"]=="in_progress","retry_at":task["retry_at"]})
                })
                .collect::<Vec<_>>();
            return Ok(
                serde_json::json!({"tasks":tasks,"queue":queue,"streams":streams,"backend":"redis","queue_source":"stream_group_and_retries"}),
            );
        }
        let path = crate::memory::persistent_memory_database_path(&self.context);
        crate::memory::run_memory_async(
            async move {
                poem_db::sqlite_async::SqliteMemoryStore::new(path)
                    .await?
                    .scheduler_scope_snapshot(
                        &access,
                        &user,
                        &[cube],
                        chrono::Utc::now().timestamp(),
                    )
                    .await
            },
            self.context.timeout,
        )
    }
    fn all_status_values(&self) -> Result<BTreeMap<String, Value>, CliError> {
        if crate::memos_redis_scheduler::runtime_config(&self.context)?.is_some() {
            return crate::memos_redis_scheduler::runtime_all_statuses_for_cube(
                &self.context,
                &self.session,
                self.cube.as_deref(),
            );
        }
        let access = crate::memory::memory_access_context(&self.context, &self.session);
        let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
        let cube = self.cube_id(&access);
        let path = crate::memory::persistent_memory_database_path(&self.context);
        let snapshot = crate::memory::run_memory_async(
            async move {
                poem_db::sqlite_async::SqliteMemoryStore::new(path)
                    .await?
                    .scheduler_scope_snapshot(
                        &access,
                        &user,
                        &[cube],
                        chrono::Utc::now().timestamp(),
                    )
                    .await
            },
            self.context.timeout,
        )?;
        let tasks = snapshot["tasks"]
            .as_object()
            .ok_or_else(|| CliError::Config {
                reason: t("cli.memosSchedulerApi.snapshotTaskMapMissing"),
            })?;
        Ok(tasks
            .iter()
            .map(|(id, value)| (id.clone(), value.clone()))
            .collect())
    }
    pub fn wait(&self, task_ids: &[String], timeout: Duration) -> Result<WaitSnapshot, CliError> {
        let started = Instant::now();
        loop {
            let tasks = self
                .status(task_ids)?
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            let complete = tasks.len() == task_ids.len()
                && tasks.iter().all(|task| {
                    matches!(task.status.as_str(), "completed" | "failed" | "cancelled")
                });
            if complete || started.elapsed() >= timeout {
                return Ok(WaitSnapshot { tasks, complete });
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    pub fn pause(&self, task_id: &str) -> Result<(), CliError> {
        self.set_control(task_id, ControlState::Paused)
    }
    pub fn resume(&self, task_id: &str) -> Result<(), CliError> {
        let mut controls = self.controls.lock().map_err(|_| CliError::Config {
            reason: t("cli.memosSchedulerApi.controlStatePoisoned"),
        })?;
        if controls.get(task_id) == Some(&ControlState::Paused) {
            controls.remove(task_id);
        }
        Ok(())
    }
    pub fn cancel(&self, task_id: &str) -> Result<(), CliError> {
        if !self.queue.request_cancellation(task_id)? {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosSchedulerApi.cancelTaskNotFound"),
            });
        }
        Ok(())
    }
    fn set_control(&self, task_id: &str, state: ControlState) -> Result<(), CliError> {
        if task_id.trim().is_empty() {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosSchedulerApi.emptyTaskId"),
            });
        }
        self.controls
            .lock()
            .map_err(|_| CliError::Config {
                reason: t("cli.memosSchedulerApi.controlStatePoisoned"),
            })?
            .insert(task_id.to_string(), state);
        Ok(())
    }
    fn is_paused(&self) -> Result<bool, CliError> {
        Ok(self
            .controls
            .lock()
            .map_err(|_| CliError::Config {
                reason: t("cli.memosSchedulerApi.controlStatePoisoned"),
            })?
            .values()
            .any(|state| *state == ControlState::Paused))
    }
}

fn parse_snapshot(task_id: &str, raw: Value) -> TaskSnapshot {
    TaskSnapshot {
        task_id: task_id.to_string(),
        status: raw["status"].as_str().unwrap_or("unknown").to_string(),
        error: raw["error"].as_str().map(str::to_string),
        retry: RetryMetadata {
            count: raw["retry_count"].as_u64().unwrap_or(0),
            retry_at: raw["retry_at"].as_str().map(str::to_string),
        },
        raw,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn redis_requires_configuration_and_rabbitmq_remains_unsupported() {
        let error = SchedulerApiError::ConfigurationRequired(SchedulerBackend::Redis);
        assert!(error.to_string().contains("memoryScheduler.transport"));
        assert!(
            SchedulerApiError::UnsupportedBackend(SchedulerBackend::RabbitMq)
                .to_string()
                .contains("RabbitMq")
        );
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        let session = SessionId::new("redis-api-config").unwrap();
        assert!(matches!(
            SchedulerApi::try_with_backend(
                context.clone(),
                session.clone(),
                SchedulerBackend::Redis
            ),
            Err(SchedulerApiError::ConfigurationRequired(
                SchedulerBackend::Redis
            ))
        ));
        context.runtime_config.project.legacy_extra.insert("memoryScheduler".into(),serde_json::json!({"transport":{"backend":"general_scheduler","config":{"use_redis_queue":true}}}));
        assert!(
            SchedulerApi::try_with_backend(
                context.clone(),
                session.clone(),
                SchedulerBackend::Redis
            )
            .is_ok()
        );
        assert!(matches!(
            SchedulerApi::try_with_backend(context, session, SchedulerBackend::Sqlite),
            Err(SchedulerApiError::InvalidConfiguration(_))
        ));
    }
    #[test]
    fn cancelled_claim_is_terminal_without_failure_retry() {
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path().to_path_buf());
        context.allow_write = true;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = SessionId::new("cancel-api").unwrap();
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
        let api = SchedulerApi::new(context.clone(), session.clone());
        let message: ScheduleMessageItem = serde_json::from_value(serde_json::json!({"user_id":access.user_id,"mem_cube_id":access.workspace_id,"session_id":session.as_str(),"label":"query","content":"cancel me"})).unwrap();
        let id = api.enqueue(message.clone()).unwrap().task_id;
        api.cancel(&id).unwrap();
        let peer = SchedulerApi::new(context.clone(), session.clone());
        let claimed = peer
            .claim(ClaimRequest {
                lease_seconds: 30,
                limit: 10,
            })
            .unwrap();
        assert!(claimed.tasks.is_empty());
        let reopened = SchedulerApi::new(context, session);
        let result = reopened.wait(&[id], Duration::from_millis(1)).unwrap();
        assert!(result.complete);
        assert_eq!(result.tasks[0].status, "cancelled");
        assert_eq!(result.tasks[0].retry.count, 0);
        assert!(result.tasks[0].retry.retry_at.is_none());
        reopened.enqueue(message).unwrap();
        assert!(
            !reopened
                .acknowledge(&result.tasks[0].task_id, &claimed.fencing_token)
                .unwrap()
        );
        assert!(
            reopened
                .claim(ClaimRequest {
                    lease_seconds: 30,
                    limit: 10
                })
                .unwrap()
                .tasks
                .is_empty()
        );
        assert!(reopened.cancel("unknown-task").is_err());
        let running: ScheduleMessageItem = serde_json::from_value(serde_json::json!({"user_id":access.user_id,"mem_cube_id":access.workspace_id,"session_id":"cancel-api","label":"query","content":"running"})).unwrap();
        let running_id = reopened.enqueue(running).unwrap().task_id;
        let running_claim = reopened
            .claim(ClaimRequest {
                lease_seconds: 30,
                limit: 10,
            })
            .unwrap();
        assert_eq!(running_claim.tasks.len(), 1);
        api.cancel(&running_id).unwrap();
        assert!(
            !reopened
                .fail(
                    &[running_id.clone()],
                    &running_claim.fencing_token,
                    "late worker failure",
                    0
                )
                .unwrap()
        );
        assert!(
            !reopened
                .acknowledge(&running_id, &running_claim.fencing_token)
                .unwrap()
        );
        assert_eq!(
            reopened.status(&[running_id]).unwrap()[0]
                .as_ref()
                .unwrap()
                .status,
            "cancelled"
        );
    }
    #[test]
    fn status_parser_preserves_retry_metadata() {
        let snapshot = parse_snapshot(
            "task-1",
            serde_json::json!({"status":"failed","error":"boom","retry_count":2,"retry_at":"2026-10-15T01:02:03Z"}),
        );
        assert_eq!(snapshot.status, "failed");
        assert_eq!(snapshot.retry.count, 2);
        assert_eq!(
            snapshot.retry.retry_at.as_deref(),
            Some("2026-10-15T01:02:03Z")
        );
    }
}
