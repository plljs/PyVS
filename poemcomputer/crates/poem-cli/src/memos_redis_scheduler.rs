//! Configured scheduler transport factory. Redis messages use the upstream stream fields.
use crate::{
    CliContext, CliError,
    memos_scheduler_runtime::{ClaimedSchedulerTasks, DurableSchedulerQueue},
};
use poem_api::{
    memos_redis_gcra::RedisGcraClient,
    memos_redis_streams::{RedisStreamsQueue, StreamMessage},
};
use poem_config::memos_scheduler_config::SchedulerConfigFactory;
use poem_i18n::{t, t_with_params};
use poem_memory::{
    memos_scheduler::ScheduleMessageItem, memos_scheduler_orchestrator::SchedulerOrchestrator,
};
use poem_protocol::SessionId;
use poem_sandbox::NetworkGuard;
use std::{sync::Arc, time::Duration};
const NATIVE_LABELS: &[&str] = &[
    "graph_add",
    "graph_optimize",
    "tree_organize",
    "tree_optimize",
    "postgres_organize",
    "postgres_optimize",
];

pub enum ConfiguredSchedulerQueue {
    Sqlite(DurableSchedulerQueue),
    Redis(RedisSchedulerQueue),
}
pub struct RedisSchedulerQueue {
    queue: RedisStreamsQueue,
    context: CliContext,
    session: SessionId,
    user: String,
    cube: String,
    explicit_cube: bool,
    label: String,
}
/// Resolve the operator's transport; absence retains the native SQLite queue.
pub(crate) fn runtime_config(
    context: &CliContext,
) -> Result<Option<SchedulerConfigFactory>, CliError> {
    let raw = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryScheduler")
        .and_then(|value| value.get("transport"));
    let Some(raw) = raw.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let config =
        SchedulerConfigFactory::parse(raw, &context.workspace_root, &std::env::vars().collect())
            .map_err(remote)?;
    Ok(config.config.use_redis_queue.then_some(config))
}
#[cfg(test)]
pub(crate) fn runtime_queue(
    context: &CliContext,
    session: &SessionId,
    label: &str,
) -> Result<Option<RedisSchedulerQueue>, CliError> {
    runtime_queue_scoped(context, session, label, None)
}
/// Explicit API settings must agree with the operator-owned transport. Never
/// downgrade Redis work into SQLite when only a caller-side config was supplied.
pub(crate) fn validate_transport_binding(
    context: &CliContext,
    expected: &SchedulerConfigFactory,
) -> Result<(), CliError> {
    let actual = runtime_config(context)?;
    if expected.config.use_redis_queue != actual.is_some()
        || actual
            .as_ref()
            .is_some_and(|actual| actual.config.redis_config != expected.config.redis_config)
    {
        return Err(remote(t("cli.memosRedisScheduler.transportMismatch")));
    }
    Ok(())
}
pub(crate) fn runtime_queue_scoped(
    context: &CliContext,
    session: &SessionId,
    label: &str,
    cube: Option<&str>,
) -> Result<Option<RedisSchedulerQueue>, CliError> {
    let Some(config) = runtime_config(context)? else {
        return Ok(None);
    };
    if let Some(cube) = cube {
        return RedisSchedulerQueue::for_cube(
            context.clone(),
            session.clone(),
            &config,
            crate::runtime::model_api_network_guard(context),
            label,
            cube.into(),
        )
        .map(Some);
    }
    match ConfiguredSchedulerQueue::from_config(
        context.clone(),
        session.clone(),
        &config,
        crate::runtime::model_api_network_guard(context),
        label,
    )? {
        ConfiguredSchedulerQueue::Redis(queue) => Ok(Some(queue)),
        _ => unreachable!(),
    }
}
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RedisLease {
    consumer: String,
    items: std::collections::BTreeMap<String, (String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cube: Option<String>,
}
pub(crate) fn validate_receipt_scope(token: &str, cube: Option<&str>) -> Result<(), CliError> {
    if token.len() > 1024 * 1024 {
        return Err(invalid(t(
            "cli.memosRedisScheduler.leaseReceiptExceedsLimit",
        )));
    }
    let receipt: RedisLease = serde_json::from_str(token)
        .map_err(|_| invalid(t("cli.memosRedisScheduler.invalidLeaseReceipt")))?;
    if receipt.cube.as_deref() != cube {
        return Err(CliError::PermissionDenied);
    }
    Ok(())
}

pub(crate) fn runtime_claim_for_cube(
    context: &CliContext,
    session: &SessionId,
    cube: Option<&str>,
    labels: Option<Vec<String>>,
    lease_seconds: i64,
    limit: usize,
) -> Result<Option<ClaimedSchedulerTasks>, CliError> {
    if runtime_config(context)?.is_none() {
        return Ok(None);
    }
    if limit == 0 || limit > 1000 || lease_seconds < 1 {
        return Err(invalid(t("cli.memosRedisScheduler.invalidClaimBatch")));
    }
    let mut labels = labels.unwrap_or_else(|| {
        SchedulerOrchestrator::REGISTERED_TASK_LABELS
            .iter()
            .chain(NATIVE_LABELS)
            .map(|label| (*label).to_owned())
            .collect()
    });
    let policy = SchedulerOrchestrator::registered_defaults();
    if labels.len() > 1000
        || labels.iter().any(|label| {
            !SchedulerOrchestrator::is_registered_label(label)
                && !NATIVE_LABELS.contains(&label.as_str())
        })
    {
        return Err(invalid(t("cli.memosRedisScheduler.invalidClaimLabels")));
    }
    labels.sort();
    labels.dedup();
    labels.sort_by_key(|label| policy.get_task_priority(label));
    let mut lease = RedisLease {
        consumer: uuid::Uuid::new_v4().to_string(),
        items: Default::default(),
        cube: cube.map(str::to_owned),
    };
    let mut messages = vec![];
    for label in labels {
        if messages.len() == limit {
            break;
        }
        let queue = runtime_queue_scoped(context, session, &label, cube)?
            .ok_or_else(|| invalid(t("cli.memosRedisScheduler.configChangedDuringClaim")))?;
        let mut candidates = queue.reclaim_with_cursor(
            &lease.consumer,
            Duration::from_secs(lease_seconds as u64),
            limit - messages.len(),
        )?;
        if candidates.len() < limit - messages.len() {
            candidates.extend(
                queue.claim_with_consumer(
                    &lease.consumer,
                    limit - messages.len() - candidates.len(),
                )?,
            );
        }
        for message in candidates {
            if lease
                .items
                .insert(
                    message.item_id.clone(),
                    (label.clone(), message.redis_message_id.clone()),
                )
                .is_some()
            {
                return Err(invalid(t("cli.memosRedisScheduler.duplicateClaimItemId")));
            }
            messages.push(message);
        }
    }
    Ok(Some(ClaimedSchedulerTasks {
        token: serde_json::to_string(&lease).map_err(|e| invalid(e.to_string()))?,
        messages,
    }))
}
pub(crate) fn runtime_acknowledge(
    context: &CliContext,
    session: &SessionId,
    id: &str,
    token: &str,
) -> Result<Option<bool>, CliError> {
    if runtime_config(context)?.is_none() {
        return Ok(None);
    }
    if token.len() > 1024 * 1024 {
        return Err(invalid(t(
            "cli.memosRedisScheduler.leaseReceiptExceedsLimit",
        )));
    }
    let lease: RedisLease = serde_json::from_str(token)
        .map_err(|_| invalid(t("cli.memosRedisScheduler.invalidLeaseReceipt")))?;
    runtime_acknowledge_for_cube(context, session, lease.cube.as_deref(), id, token)
}
pub(crate) fn runtime_acknowledge_for_cube(
    context: &CliContext,
    session: &SessionId,
    cube: Option<&str>,
    id: &str,
    token: &str,
) -> Result<Option<bool>, CliError> {
    if runtime_config(context)?.is_none() {
        return Ok(None);
    }
    if token.len() > 1024 * 1024 {
        return Err(invalid(t(
            "cli.memosRedisScheduler.leaseReceiptExceedsLimit",
        )));
    }
    let lease: RedisLease = serde_json::from_str(token)
        .map_err(|_| invalid(t("cli.memosRedisScheduler.invalidLeaseReceipt")))?;
    if lease.cube.as_deref() != cube {
        return Err(CliError::PermissionDenied);
    }
    let Some((label, redis_id)) = lease.items.get(id) else {
        return Ok(Some(false));
    };
    let queue = runtime_queue_scoped(context, session, label, cube)?
        .ok_or_else(|| invalid(t("cli.memosRedisScheduler.configChangedDuringAck")))?;
    queue.writable()?;
    Ok(Some(
        queue
            .queue
            .transition_task(redis_id, &lease.consumer, id, None)
            .map_err(remote)?,
    ))
}
pub(crate) fn runtime_renew(
    context: &CliContext,
    session: &SessionId,
    id: &str,
    token: &str,
) -> Result<Option<bool>, CliError> {
    if runtime_config(context)?.is_none() {
        return Ok(None);
    }
    Ok(Some(renew_payload(context, session, id, token)?.is_some()))
}
pub(crate) fn runtime_cancel_claimed(
    context: &CliContext,
    session: &SessionId,
    id: &str,
    token: &str,
) -> Result<Option<bool>, CliError> {
    if runtime_config(context)?.is_none() {
        return Ok(None);
    }
    if token.len() > 1024 * 1024 {
        return Err(invalid(t(
            "cli.memosRedisScheduler.leaseReceiptExceedsLimit",
        )));
    }
    let lease: RedisLease = serde_json::from_str(token)
        .map_err(|_| invalid(t("cli.memosRedisScheduler.invalidLeaseReceipt")))?;
    let Some((label, redis_id)) = lease.items.get(id) else {
        return Ok(Some(false));
    };
    let queue =
        runtime_queue_scoped(context, session, label, lease.cube.as_deref())?.ok_or_else(|| {
            invalid(t(
                "cli.memosRedisScheduler.transportChangedDuringCancellation",
            ))
        })?;
    queue.writable()?;
    Ok(Some(
        queue
            .queue
            .cancel_task(redis_id, &lease.consumer, id)
            .map_err(remote)?,
    ))
}

pub(crate) fn runtime_request_cancellation_for_cube(
    context: &CliContext,
    session: &SessionId,
    cube: Option<&str>,
    id: &str,
) -> Result<Option<bool>, CliError> {
    let Some(status_queue) = runtime_queue_scoped(context, session, "query", cube)? else {
        return Ok(None);
    };
    status_queue.writable()?;
    let statuses = status_queue
        .queue
        .task_statuses(&[id.to_owned()])
        .map_err(remote)?;
    let Some(status) = statuses.first().and_then(Option::as_ref) else {
        return Ok(Some(false));
    };
    let label = status["task_type"]
        .as_str()
        .ok_or_else(|| invalid(t("cli.memosRedisScheduler.cancelTaskLabelMissing")))?;
    let queue = runtime_queue_scoped(context, session, label, cube)?.ok_or_else(|| {
        invalid(t(
            "cli.memosRedisScheduler.transportChangedDuringCancellation",
        ))
    })?;
    queue.writable()?;
    if !matches!(status["status"].as_str(), Some("completed" | "cancelled")) {
        let fields = queue
            .queue
            .task_fields(id)
            .map_err(remote)?
            .ok_or_else(|| invalid(t("cli.memosRedisScheduler.cancelPayloadMissing")))?;
        let message = ScheduleMessageItem::from_stream_fields(&fields).map_err(remote)?;
        queue.scoped(&message)?;
        if message.item_id != id || message.label != label {
            return Err(invalid(t("cli.memosRedisScheduler.cancelIdentityMismatch")));
        }
        crate::memos_postgres_runtime::fence_scheduler_cancellation(context, &message)
            .map_err(remote)?;
    }
    Ok(Some(queue.queue.request_cancellation(id).map_err(remote)?))
}
/// Per-item fenced transitions across streams. Earlier successes remain durable
/// if a later stream is unavailable; this is not a cross-stream transaction.
pub(crate) fn runtime_fail(
    context: &CliContext,
    session: &SessionId,
    ids: &[String],
    token: &str,
    error: &str,
    delay: i64,
) -> Result<Option<bool>, CliError> {
    if runtime_config(context)?.is_none() {
        return Ok(None);
    }
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    if ids.is_empty()
        || ids.len() > 1000
        || ids.iter().any(|id| id.trim().is_empty())
        || error.trim().is_empty()
        || error.len() > 65536
        || delay < 0
        || token.len() > 1024 * 1024
    {
        return Err(invalid(t("cli.memosRedisScheduler.invalidFailureBatch")));
    }
    let lease: RedisLease = serde_json::from_str(token)
        .map_err(|_| invalid(t("cli.memosRedisScheduler.invalidLeaseReceipt")))?;
    let unique: std::collections::BTreeSet<_> = ids.iter().collect();
    if unique.len() != ids.len() {
        return Err(invalid(t("cli.memosRedisScheduler.duplicateFailureTaskId")));
    }
    // Validate every receipt member before modifying any delivery.
    for id in ids {
        if !lease.items.contains_key(id) {
            return Ok(Some(false));
        }
    }
    let mut all = true;
    for id in ids {
        let (label, redis_id) = &lease.items[id];
        let queue = runtime_queue_scoped(context, session, label, lease.cube.as_deref())?
            .ok_or_else(|| invalid(t("cli.memosRedisScheduler.transportChangedDuringFailure")))?;
        queue.writable()?;
        all &= queue
            .queue
            .transition_task(redis_id, &lease.consumer, id, Some((error, delay)))
            .map_err(remote)?;
    }
    Ok(Some(all))
}

pub(crate) fn runtime_status_for_cube(
    context: &CliContext,
    session: &SessionId,
    cube: Option<&str>,
    ids: &[String],
) -> Result<Option<Vec<Option<serde_json::Value>>>, CliError> {
    if ids.is_empty() || ids.len() > 1000 || ids.iter().any(|id| id.trim().is_empty()) {
        return Err(invalid(t("cli.memosRedisScheduler.invalidStatusBatch")));
    }
    let Some(queue) = runtime_queue_scoped(context, session, "query", cube)? else {
        return Ok(None);
    };
    queue.authorized()?;
    let mut values = queue.queue.task_statuses(ids).map_err(remote)?;
    for value in values.iter_mut().flatten() {
        normalize_status(value)?;
    }
    Ok(Some(values))
}

pub(crate) fn runtime_business_status_for_cube(
    context: &CliContext,
    session: &SessionId,
    cube: Option<&str>,
    id: &str,
) -> Result<Option<serde_json::Value>, CliError> {
    let queue = runtime_queue_scoped(context, session, "query", cube)?
        .ok_or_else(|| invalid(t("cli.memosRedisScheduler.businessStatusRequiresRedis")))?;
    queue.authorized()?;
    queue.queue.business_task_status(id).map_err(remote)
}

pub(crate) fn runtime_all_statuses_for_cube(
    context: &CliContext,
    session: &SessionId,
    cube: Option<&str>,
) -> Result<std::collections::BTreeMap<String, serde_json::Value>, CliError> {
    let queue = runtime_queue_scoped(context, session, "query", cube)?
        .ok_or_else(|| invalid(t("cli.memosRedisScheduler.scopedListingRequiresRedis")))?;
    queue.authorized()?;
    let mut tasks = queue.queue.all_task_statuses().map_err(remote)?;
    for value in tasks.values_mut() {
        normalize_status(value)?;
    }
    Ok(tasks)
}
fn normalize_status(value: &mut serde_json::Value) -> Result<(), CliError> {
    for key in [
        "submitted_at",
        "started_at",
        "completed_at",
        "failed_at",
        "retry_at",
    ] {
        if let Some(seconds) = value[key].as_i64() {
            value[key] = chrono::DateTime::<chrono::Utc>::from_timestamp(seconds, 0)
                .ok_or_else(|| invalid(t("cli.memosRedisScheduler.invalidStatusTimestamp")))?
                .to_rfc3339()
                .into();
        }
    }
    Ok(())
}
pub(crate) fn runtime_stream_snapshots(
    context: &CliContext,
    session: &SessionId,
    cube: Option<&str>,
) -> Result<Vec<poem_api::memos_redis_streams::StreamQueueSnapshot>, CliError> {
    let labels = SchedulerOrchestrator::REGISTERED_TASK_LABELS
        .iter()
        .chain(NATIVE_LABELS)
        .copied()
        .collect::<std::collections::BTreeSet<_>>();
    let mut snapshots = Vec::new();
    for label in labels {
        let queue = runtime_queue_scoped(context, session, label, cube)?
            .ok_or_else(|| invalid(t("cli.memosRedisScheduler.configChangedDuringStats")))?;
        queue.authorized()?;
        let snapshot = queue.queue.queue_snapshot().map_err(remote)?;
        if snapshot.stream_length != 0
            || snapshot.pending != 0
            || snapshot.delayed_retries != 0
            || snapshot.group_exists
        {
            snapshots.push(snapshot);
        }
    }
    Ok(snapshots)
}
fn renew_payload(
    context: &CliContext,
    session: &SessionId,
    id: &str,
    token: &str,
) -> Result<Option<ScheduleMessageItem>, CliError> {
    if token.len() > 1024 * 1024 {
        return Err(invalid(t(
            "cli.memosRedisScheduler.leaseReceiptExceedsLimit",
        )));
    }
    let lease: RedisLease = serde_json::from_str(token)
        .map_err(|_| invalid(t("cli.memosRedisScheduler.invalidLeaseReceipt")))?;
    let Some((label, redis_id)) = lease.items.get(id) else {
        return Ok(None);
    };
    let queue = runtime_queue_scoped(context, session, label, lease.cube.as_deref())?
        .ok_or_else(|| invalid(t("cli.memosRedisScheduler.transportChangedDuringRenewal")))?;
    queue.writable()?;
    let Some(message) = queue
        .queue
        .renew(redis_id, &lease.consumer)
        .map_err(remote)?
    else {
        return Ok(None);
    };
    let mut decoded = queue.decode(vec![message])?;
    let message = decoded.pop();
    if message.as_ref().is_some_and(|m| m.item_id != id) {
        return Err(invalid(t("cli.memosRedisScheduler.receiptTaskIdMismatch")));
    }
    Ok(message)
}
pub(crate) fn runtime_execute(
    context: &CliContext,
    session: &SessionId,
    claimed: &ClaimedSchedulerTasks,
    lease_seconds: i64,
    handler: &dyn poem_memory::memos_dispatcher::MessageHandler,
) -> Result<serde_json::Value, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    if lease_seconds < 3 || claimed.messages.is_empty() {
        return Err(invalid(t("cli.memosRedisScheduler.executionRequiresLease")));
    }
    for message in &claimed.messages {
        let Some(stored) = renew_payload(context, session, &message.item_id, &claimed.token)?
        else {
            return Err(remote(t(
                "cli.memosRedisScheduler.leaseLostBeforeExecution",
            )));
        };
        if stored.to_stream_fields().map_err(invalid)?
            != message.to_stream_fields().map_err(invalid)?
        {
            return Err(invalid(t(
                "cli.memosRedisScheduler.payloadChangedBeforeExecution",
            )));
        }
    }
    let (stop_tx, stop_rx) = std::sync::mpsc::channel();
    let result = std::thread::scope(|scope| {
        let heartbeat = scope.spawn(move || -> Result<(), CliError> {
            loop {
                match stop_rx.recv_timeout(Duration::from_secs((lease_seconds / 3) as u64)) {
                    Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        for message in &claimed.messages {
                            if runtime_renew(context, session, &message.item_id, &claimed.token)?
                                != Some(true)
                            {
                                return Err(remote(t(
                                    "cli.memosRedisScheduler.leaseLostDuringExecution",
                                )));
                            }
                        }
                    }
                }
            }
        });
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            handler.handle(&claimed.messages)
        }))
        .unwrap_or_else(|_| Err(t("cli.memosRedisScheduler.handlerPanicked")));
        let _ = stop_tx.send(());
        heartbeat
            .join()
            .map_err(|_| remote(t("cli.memosRedisScheduler.heartbeatPanicked")))??;
        result.map_err(remote)
    });
    let cancelled =
        crate::memos_scheduler_runtime::cancelled_task_ids(handler, claimed).map_err(remote)?;
    if !cancelled.is_empty() {
        let lease: RedisLease = serde_json::from_str(&claimed.token)
            .map_err(|_| invalid(t("cli.memosRedisScheduler.invalidLeaseReceipt")))?;
        for id in &cancelled {
            let (label, redis_id) = lease
                .items
                .get(id)
                .ok_or_else(|| invalid(t("cli.memosRedisScheduler.missingCancellationReceipt")))?;
            let queue = runtime_queue_scoped(context, session, label, lease.cube.as_deref())?
                .ok_or_else(|| {
                    invalid(t(
                        "cli.memosRedisScheduler.transportChangedDuringCancellation",
                    ))
                })?;
            queue.writable()?;
            if !queue
                .queue
                .cancel_task(redis_id, &lease.consumer, id)
                .map_err(remote)?
            {
                return Err(remote(t(
                    "cli.memosRedisScheduler.leaseLostBeforeCancellation",
                )));
            }
        }
        if cancelled.len() == claimed.messages.len() {
            return Ok(serde_json::json!({"cancelled_tasks":cancelled}));
        }
    }
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            let ids = claimed
                .messages
                .iter()
                .filter(|message| !cancelled.contains(&message.item_id))
                .map(|m| m.item_id.clone())
                .collect::<Vec<_>>();
            runtime_fail(
                context,
                session,
                &ids,
                &claimed.token,
                &error.to_string(),
                1,
            )?;
            return Err(error);
        }
    };
    for message in &claimed.messages {
        if cancelled.contains(&message.item_id) {
            continue;
        }
        if runtime_acknowledge(context, session, &message.item_id, &claimed.token)? != Some(true) {
            return Err(remote(t("cli.memosRedisScheduler.leaseLostBeforeAck")));
        }
    }
    Ok(result)
}
fn invalid(reason: impl Into<String>) -> CliError {
    CliError::InvalidInput {
        reason: reason.into(),
    }
}
fn remote(reason: String) -> CliError {
    CliError::Config { reason }
}
impl ConfiguredSchedulerQueue {
    /// Select the configured transport for a canonical Cube, preserving workspace.
    pub fn for_cube(
        context: CliContext,
        session: SessionId,
        config: &SchedulerConfigFactory,
        guard: NetworkGuard,
        label: &str,
        cube: String,
    ) -> Result<Self, CliError> {
        if config.config.use_redis_queue {
            Ok(Self::Redis(RedisSchedulerQueue::for_cube(
                context, session, config, guard, label, cube,
            )?))
        } else {
            Ok(Self::Sqlite(DurableSchedulerQueue::for_cube(
                context, session, cube,
            )?))
        }
    }
    /// Explicit transport configuration is required for Redis; no environment
    /// fallback may silently downgrade a failed distributed queue to local data.
    pub fn from_config(
        context: CliContext,
        session: SessionId,
        config: &SchedulerConfigFactory,
        guard: NetworkGuard,
        label: &str,
    ) -> Result<Self, CliError> {
        if !config.config.use_redis_queue {
            return Ok(Self::Sqlite(DurableSchedulerQueue::new(context, session)));
        }
        Ok(Self::Redis(RedisSchedulerQueue::from_config(
            context, session, config, guard, label,
        )?))
    }
    pub fn enqueue(&self, message: &ScheduleMessageItem) -> Result<(), CliError> {
        match self {
            Self::Sqlite(queue) => queue.enqueue(message),
            Self::Redis(queue) => queue.enqueue(message).map(|_| ()),
        }
    }
    pub fn claim(
        &self,
        lease_seconds: i64,
        limit: usize,
    ) -> Result<ClaimedSchedulerTasks, CliError> {
        match self {
            Self::Sqlite(queue) => queue.claim(lease_seconds, limit),
            Self::Redis(queue) => queue.claim(limit),
        }
    }
    /// Redis acknowledgements use redis_message_id, while SQLite uses item_id.
    pub fn acknowledge(
        &self,
        message: &ScheduleMessageItem,
        token: &str,
    ) -> Result<bool, CliError> {
        match self {
            Self::Sqlite(queue) => queue.acknowledge(&message.item_id, token),
            Self::Redis(queue) => queue.acknowledge(&message.redis_message_id, token),
        }
    }
}
impl RedisSchedulerQueue {
    /// Bind a Redis stream to a canonical Cube without changing workspace identity.
    /// The caller resolves aliases; persistent scheduler policy checks access.
    pub fn for_cube(
        context: CliContext,
        session: SessionId,
        config: &SchedulerConfigFactory,
        guard: NetworkGuard,
        label: &str,
        cube: String,
    ) -> Result<Self, CliError> {
        if cube.trim().is_empty() {
            return Err(invalid(t("cli.memosRedisScheduler.emptyCubeId")));
        }
        let queue = Self::build(context, session, config, guard, label, Some(cube))?;
        queue.authorized()?;
        Ok(queue)
    }
    fn reclaim_with_cursor(
        &self,
        consumer: &str,
        min_idle: Duration,
        limit: usize,
    ) -> Result<Vec<ScheduleMessageItem>, CliError> {
        self.writable()?;
        static CURSORS: std::sync::OnceLock<
            std::sync::Mutex<std::collections::BTreeMap<String, String>>,
        > = std::sync::OnceLock::new();
        let cursors = CURSORS.get_or_init(Default::default);
        let cursor = cursors
            .lock()
            .map_err(|_| remote(t("cli.memosRedisScheduler.cursorLockPoisoned")))?
            .get(self.queue.stream())
            .cloned()
            .unwrap_or_else(|| "0-0".into());
        let reclaimed = self
            .queue
            .reclaim(consumer, min_idle, &cursor, limit)
            .map_err(remote)?;
        {
            let mut cursors = cursors
                .lock()
                .map_err(|_| remote(t("cli.memosRedisScheduler.cursorLockPoisoned")))?;
            if cursors.len() >= 4096 {
                cursors.clear();
            }
            cursors.insert(self.queue.stream().into(), reclaimed.next_cursor);
        }
        self.decode(reclaimed.messages)
    }
    pub fn from_config(
        context: CliContext,
        session: SessionId,
        config: &SchedulerConfigFactory,
        guard: NetworkGuard,
        label: &str,
    ) -> Result<Self, CliError> {
        Self::build(context, session, config, guard, label, None)
    }
    fn build(
        context: CliContext,
        session: SessionId,
        config: &SchedulerConfigFactory,
        guard: NetworkGuard,
        label: &str,
        explicit_cube: Option<String>,
    ) -> Result<Self, CliError> {
        if !SchedulerOrchestrator::is_registered_label(label) && !NATIVE_LABELS.contains(&label) {
            return Err(invalid(t("cli.memosRedisScheduler.unknownTaskLabel")));
        }
        let access = crate::memory::memory_access_context(&context, &session);
        let user = access.user_id.ok_or(CliError::PermissionDenied)?;
        let workspace = access.workspace_id;
        let explicit = explicit_cube.is_some();
        let cube = explicit_cube.unwrap_or_else(|| workspace.clone());
        let raw = &config.config.redis_config;
        let text = |key: &str, default: &str| -> Result<String, CliError> {
            raw.get(key)
                .map(|v| {
                    v.as_str().map(str::to_owned).ok_or_else(|| {
                        invalid(t_with_params(
                            "cli.memosRedisScheduler.keyMustBeString",
                            &[("key", key)],
                        ))
                    })
                })
                .unwrap_or_else(|| Ok(default.into()))
        };
        let number = |key: &str, default: u64| -> Result<u64, CliError> {
            raw.get(key)
                .map(|v| {
                    v.as_u64().ok_or_else(|| {
                        invalid(t_with_params(
                            "cli.memosRedisScheduler.keyMustBeUnsignedInteger",
                            &[("key", key)],
                        ))
                    })
                })
                .unwrap_or(Ok(default))
        };
        let optional = |key: &str| -> Result<Option<String>, CliError> {
            raw.get(key)
                .filter(|v| !v.is_null())
                .map(|v| {
                    v.as_str().map(str::to_owned).ok_or_else(|| {
                        invalid(t_with_params(
                            "cli.memosRedisScheduler.keyMustBeString",
                            &[("key", key)],
                        ))
                    })
                })
                .transpose()
        };
        let ssl = raw
            .get("ssl")
            .map(|v| {
                v.as_bool()
                    .ok_or_else(|| invalid(t("cli.memosRedisScheduler.sslMustBeBoolean")))
            })
            .unwrap_or(Ok(false))?;
        let port = u16::try_from(number("port", 6379)?)
            .map_err(|_| invalid(t("cli.memosRedisScheduler.invalidPort")))?;
        let db = u32::try_from(number("db", 0)?)
            .map_err(|_| invalid(t("cli.memosRedisScheduler.invalidDatabase")))?;
        let timeout = raw
            .get("socket_timeout")
            .map(|v| {
                v.as_f64()
                    .filter(|n| n.is_finite() && *n > 0.0)
                    .ok_or_else(|| invalid(t("cli.memosRedisScheduler.invalidSocketTimeout")))
            })
            .transpose()?
            .map(Duration::try_from_secs_f64)
            .transpose()
            .map_err(|_| invalid(t("cli.memosRedisScheduler.invalidSocketTimeout")))?
            .unwrap_or(context.timeout)
            .min(context.timeout);
        let client = Arc::new(
            RedisGcraClient::new(
                text("host", "localhost")?,
                port,
                db,
                optional("username")?,
                optional("password")?,
                timeout,
                ssl,
                guard,
            )
            .map_err(remote)?,
        );
        // Workspace and each component are hex encoded to keep tenant tuples
        // injective even when user-controlled IDs contain ':' or glob characters.
        let encode = |s: &str| {
            s.as_bytes()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        let namespace = format!(
            "{}:{}:{}:{}",
            text("stream_key_prefix", "memos:scheduler")?,
            encode(&workspace),
            encode(&user),
            encode(&cube)
        );
        let stream = format!("{namespace}:{label}");
        let queue = RedisStreamsQueue::new(
            client,
            stream,
            text("consumer_group", "scheduler_group")?,
            timeout,
        )
        .map_err(remote)?
        .with_task_tracking(&namespace)
        .map_err(remote)?;
        Ok(Self {
            queue,
            context,
            session,
            user,
            cube,
            explicit_cube: explicit,
            label: label.into(),
        })
    }
    fn writable(&self) -> Result<(), CliError> {
        if !self.context.allow_write {
            return Err(CliError::PermissionDenied);
        }
        self.authorized()
    }
    fn authorized(&self) -> Result<(), CliError> {
        if self.explicit_cube {
            let access = crate::memory::memory_access_context(&self.context, &self.session);
            if access.user_id.as_deref() != Some(self.user.as_str()) {
                return Err(CliError::PermissionDenied);
            }
            let path = crate::memory::persistent_memory_database_path(&self.context);
            let user = self.user.clone();
            let cube = self.cube.clone();
            crate::memory::run_memory_async(
                async move {
                    let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                    store.authorize_scheduler_scope(&access, &user, &cube).await
                },
                self.context.timeout,
            )?;
        }
        Ok(())
    }
    fn scoped(&self, message: &ScheduleMessageItem) -> Result<(), CliError> {
        message.validate().map_err(invalid)?;
        if message.user_id != self.user
            || message.mem_cube_id != self.cube
            || message.label != self.label
        {
            return Err(CliError::PermissionDenied);
        }
        Ok(())
    }
    pub fn enqueue(&self, message: &ScheduleMessageItem) -> Result<String, CliError> {
        self.writable()?;
        self.scoped(message)?;
        if message.session_id != self.session.as_str() {
            return Err(CliError::PermissionDenied);
        }
        self.queue
            .enqueue(&message.to_stream_fields().map_err(invalid)?)
            .map_err(remote)
    }
    fn decode(&self, messages: Vec<StreamMessage>) -> Result<Vec<ScheduleMessageItem>, CliError> {
        messages
            .into_iter()
            .map(|item| {
                let mut message =
                    ScheduleMessageItem::from_stream_fields(&item.fields).map_err(invalid)?;
                self.scoped(&message)?;
                message.redis_message_id = item.id;
                message.stream_key = self.queue.stream().into();
                Ok(message)
            })
            .collect()
    }
    pub fn claim(&self, limit: usize) -> Result<ClaimedSchedulerTasks, CliError> {
        self.writable()?;
        let token = uuid::Uuid::new_v4().to_string();
        let messages = self.claim_with_consumer(&token, limit)?;
        Ok(ClaimedSchedulerTasks { token, messages })
    }
    fn claim_with_consumer(
        &self,
        token: &str,
        limit: usize,
    ) -> Result<Vec<ScheduleMessageItem>, CliError> {
        self.writable()?;
        self.decode(self.queue.claim(token, limit).map_err(remote)?)
    }
    pub fn acknowledge(&self, id: &str, token: &str) -> Result<bool, CliError> {
        self.writable()?;
        self.queue.acknowledge(id, token).map_err(remote)
    }
    /// Renew the current consumer's lease and validate the actual stored payload.
    pub fn renew(&self, id: &str, token: &str) -> Result<Option<ScheduleMessageItem>, CliError> {
        self.writable()?;
        let Some(message) = self.queue.renew(id, token).map_err(remote)? else {
            return Ok(None);
        };
        Ok(self.decode(vec![message])?.pop())
    }
    /// Complete or retry an immutable claimed message with fenced task tracking.
    /// A receipt from a different stream/Cube is rejected before Redis I/O.
    pub fn settle(
        &self,
        message: &ScheduleMessageItem,
        token: &str,
        failure: Option<(&str, i64)>,
    ) -> Result<bool, CliError> {
        self.writable()?;
        self.scoped(message)?;
        if message.stream_key != self.queue.stream() {
            return Err(CliError::PermissionDenied);
        }
        if let Some((error, delay)) = failure {
            if error.trim().is_empty() || error.len() > 65536 || delay < 0 {
                return Err(invalid(t("cli.memosRedisScheduler.invalidTaskFailure")));
            }
        }
        self.queue
            .transition_task(&message.redis_message_id, token, &message.item_id, failure)
            .map_err(remote)
    }
    pub fn reclaim(
        &self,
        min_idle: Duration,
        cursor: &str,
        limit: usize,
    ) -> Result<(String, ClaimedSchedulerTasks), CliError> {
        self.writable()?;
        let token = uuid::Uuid::new_v4().to_string();
        let reclaimed = self
            .queue
            .reclaim(&token, min_idle, cursor, limit)
            .map_err(remote)?;
        let messages = self.decode(reclaimed.messages)?;
        Ok((
            reclaimed.next_cursor,
            ClaimedSchedulerTasks { token, messages },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_cube_streams_keep_workspace_and_recheck_live_authorization() {
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        let session = SessionId::new("cube-redis-scope").unwrap();
        let access = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        let setup_access = access.clone();
        let setup_path = path.clone();
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(setup_path).await?;
                store.ensure_memos_identity(&setup_access).await?;
                store
                    .create_and_register_owned_memos_cube(&setup_access, "cube:a")
                    .await?;
                store
                    .create_and_register_owned_memos_cube(&setup_access, "cube:b")
                    .await
            },
            context.timeout,
        )
        .unwrap();
        let config = SchedulerConfigFactory::parse(
            &serde_json::json!({"backend":"general_scheduler","config":{"use_redis_queue":true}}),
            &context.workspace_root,
            &Default::default(),
        )
        .unwrap();
        // No Redis server is started: construction validates policy but performs
        // no Redis I/O. Authorization uses the actual SQLite registry.
        let make = |cube: &str| {
            RedisSchedulerQueue::for_cube(
                context.clone(),
                session.clone(),
                &config,
                NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
                "query",
                cube.into(),
            )
        };
        let first = make("cube:a").unwrap();
        let second = make("cube:b").unwrap();
        assert_ne!(first.queue.stream(), second.queue.stream());
        let legacy = RedisSchedulerQueue::from_config(
            context.clone(),
            session.clone(),
            &config,
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
            "query",
        )
        .unwrap();
        let components = |s: &str| s.split(':').map(str::to_owned).collect::<Vec<_>>();
        let old = components(legacy.queue.stream());
        let new = components(first.queue.stream());
        assert_eq!(&old[..old.len() - 2], &new[..new.len() - 2]);
        assert!(make("missing").is_err());
        let message: ScheduleMessageItem = serde_json::from_value(serde_json::json!({
            "item_id":"scope-test", "user_id":access.user_id, "mem_cube_id":"cube:b",
            "session_id":session.as_str(), "label":"query", "content":"hello"
        }))
        .unwrap();
        assert!(first.scoped(&message).is_err());
        let revoke_access = access.clone();
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store.delete_memos_cube(&revoke_access, "cube:b").await
            },
            context.timeout,
        )
        .unwrap();
        assert!(first.writable().is_ok());
        assert!(second.writable().is_err());
        assert!(second.enqueue(&message).is_err());
        assert!(second.claim(1).is_err());
        assert!(second.acknowledge("1-0", "token").is_err());
        assert!(second.renew("1-0", "token").is_err());
        assert!(second.settle(&message, "token", None).is_err());
        assert!(second.reclaim(Duration::from_secs(30), "0-0", 1).is_err());
    }
    #[test]
    #[ignore = "requires dedicated real Redis via MEMOS_REDIS_ACCEPTANCE_PASSWORD"]
    fn real_redis_durable_queue_executes_and_tracks_handler_success_and_failure() {
        let password =
            std::env::var("MEMOS_REDIS_ACCEPTANCE_PASSWORD").expect("real password required");
        let host =
            std::env::var("MEMOS_REDIS_ACCEPTANCE_HOST").unwrap_or_else(|_| "127.0.0.1".into());
        let port: u16 = std::env::var("MEMOS_REDIS_ACCEPTANCE_PORT")
            .unwrap_or_else(|_| "26379".into())
            .parse()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context.timeout = Duration::from_secs(10);
        context.runtime_config.project.sandbox = None;
        context.runtime_config.project.legacy_extra.insert("memoryScheduler".into(),serde_json::json!({"enabled":true,"transport":{"backend":"general_scheduler","config":{"use_redis_queue":true,"redis_config":{"host":host,"port":port,"password":password}}}}));
        let session = SessionId::new("real-redis-worker").unwrap();
        let access = crate::memory::memory_access_context(&context, &session);
        let bound = runtime_queue(&context, &session, "query").unwrap().unwrap();
        let stream = bound.queue.stream().to_owned();
        let namespace = stream.strip_suffix(":query").unwrap();
        let client = RedisGcraClient::new(
            host,
            port,
            0,
            None,
            Some(password),
            Duration::from_secs(10),
            false,
            NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
        )
        .unwrap();
        struct Cleanup<'a> {
            client: &'a RedisGcraClient,
            keys: Vec<String>,
        }
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let mut parts = vec![b"DEL".as_slice()];
                parts.extend(self.keys.iter().map(|key| key.as_bytes()));
                let _ = self.client.execute_command(&parts, Duration::from_secs(10));
            }
        }
        let _cleanup = Cleanup {
            client: &client,
            keys: vec![
                stream.clone(),
                format!("{stream}:retries"),
                format!("{namespace}:task_meta"),
                format!("{namespace}:task_payload"),
            ],
        };
        let queue = DurableSchedulerQueue::new(context.clone(), session.clone());
        for fail in [false, true] {
            let id = if fail { "failure" } else { "success" };
            let message:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"item_id":id,"user_id":access.user_id,"mem_cube_id":access.workspace_id,"session_id":session.as_str(),"label":"query","content":"tea"})).unwrap();
            queue.enqueue(&message).unwrap();
            let claimed = queue.claim(30, 1).unwrap();
            assert_eq!(claimed.messages[0].item_id, id);
            let handler = |messages: &[ScheduleMessageItem]| -> Result<serde_json::Value, String> {
                assert_eq!(messages[0].content, "tea");
                if fail {
                    Err("real handler failure".into())
                } else {
                    Ok(serde_json::json!({"executed":true}))
                }
            };
            let result = queue.execute_claimed(&claimed, 30, &handler);
            if fail {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("real handler failure")
                );
            } else {
                assert_eq!(result.unwrap()["executed"], true);
            }
            let status = bound
                .queue
                .task_statuses(&[id.into()])
                .unwrap()
                .remove(0)
                .unwrap();
            assert_eq!(status["status"], if fail { "failed" } else { "completed" });
        }
    }
    use poem_api::memos_redis_resp::{self, Reply};
    use std::io::{BufReader, Write};
    fn strings(reply: Reply) -> Vec<String> {
        let Reply::Array(Some(values)) = reply else {
            panic!("invalid command")
        };
        values
            .into_iter()
            .map(|v| {
                let Reply::Bulk(Some(bytes)) = v else {
                    panic!("invalid bulk")
                };
                String::from_utf8(bytes).unwrap()
            })
            .collect()
    }
    fn bulk(s: &str) -> Vec<u8> {
        format!("${}\r\n{}\r\n", s.len(), s).into_bytes()
    }
    #[test]
    fn production_durable_entry_uses_configured_redis_for_enqueue_claim_ack() {
        run_production_case(false);
    }
    #[test]
    fn production_handler_failure_persists_fenced_retry_instead_of_completing() {
        run_production_case(true);
    }
    fn run_production_case(fail: bool) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut commands = vec![];
            let mut stream = String::new();
            let mut fields = vec![];
            for step in 0..9 {
                let (socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(socket);
                let command = strings(memos_redis_resp::read_reply(&mut reader).unwrap());
                let reply = match step {
                    0 => {
                        stream = command[3].clone();
                        fields = serde_json::from_str::<Vec<String>>(&command[8]).unwrap();
                        bulk("15-0")
                    }
                    1 => b"+OK\r\n".to_vec(),
                    2 => b"*3\r\n$3\r\n0-0\r\n*0\r\n*0\r\n".to_vec(),
                    3 => b":0\r\n".to_vec(),
                    4 => b"-BUSYGROUP Consumer Group name already exists\r\n".to_vec(),
                    5 | 7 => {
                        let mut data = [
                            if step == 5 {
                                [b"*1\r\n*2\r\n".to_vec(), bulk(&stream)].concat()
                            } else {
                                vec![]
                            },
                            b"*1\r\n*2\r\n".to_vec(),
                            bulk("15-0"),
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
        let session = SessionId::new("redis-production").unwrap();
        let access = crate::memory::memory_access_context(&context, &session);
        let message:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"item_id":"job-1","user_id":access.user_id.unwrap(),"mem_cube_id":access.workspace_id,"session_id":session.as_str(),"label":"add","content":"tea"})).unwrap();
        let queue = DurableSchedulerQueue::new(context.clone(), session);
        // The fixture serves one stream; add is first in the default claim order.
        queue.enqueue(&message).unwrap();
        let claimed = queue.claim(30, 1).unwrap();
        assert_eq!(claimed.messages.len(), 1);
        assert_eq!(claimed.messages[0].item_id, "job-1");
        assert_eq!(claimed.messages[0].label, "add");
        assert_eq!(claimed.messages[0].redis_message_id, "15-0");
        let handled = std::sync::atomic::AtomicUsize::new(0);
        let handler = |messages: &[ScheduleMessageItem]| -> Result<serde_json::Value, String> {
            assert_eq!(messages[0].content, "tea");
            handled.fetch_add(messages.len(), std::sync::atomic::Ordering::SeqCst);
            if fail {
                return Err("model unavailable".into());
            }
            Ok(serde_json::json!({"executed":true}))
        };
        let result = queue.execute_claimed(&claimed, 30, &handler);
        if fail {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("model unavailable")
            );
        } else {
            assert_eq!(result.unwrap()["executed"], true);
        }
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(
            !crate::memory::persistent_memory_database_path(&context).exists(),
            "Redis operations must not silently enqueue in local SQLite"
        );
        let commands = server.join().unwrap();
        assert_eq!(commands[0][0], "EVAL");
        assert!(commands[0][1].contains("task ID already has different payload"));
        assert_eq!(commands[2][0], "XAUTOCLAIM");
        assert!(commands[3][1].contains("ZRANGEBYSCORE"));
        assert_eq!(commands[5][0], "XREADGROUP");
        assert_eq!(commands[6][0], "EVAL");
        assert_eq!(commands[6][8], commands[5][3]);
        assert_eq!(commands[6][10], "started");
        assert_eq!(commands[7][5], commands[5][3]);
        assert_eq!(commands[8][10], if fail { "failed" } else { "completed" });
        if fail {
            assert!(commands[8][11].contains("model unavailable"));
            assert_eq!(commands[8][12], "1");
        }
    }
    #[test]
    fn scheduler_api_and_facade_use_persisted_redis_failure_metadata() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let raw = r#"{"status":"failed","error":"model unavailable","retry_count":3,"retry_at":1800000000,"failed_at":1799999999}"#;
            let replies = vec![
                [b"*2\r\n".to_vec(), bulk(raw), b"$-1\r\n".to_vec()].concat(),
                b":1\r\n".to_vec(),
                b":0\r\n".to_vec(),
            ];
            let mut commands = vec![];
            for reply in replies {
                let (socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(socket);
                commands.push(strings(memos_redis_resp::read_reply(&mut reader).unwrap()));
                reader.get_mut().write_all(&reply).unwrap();
            }
            commands
        });
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_owned());
        context.allow_write = true;
        context.timeout = Duration::from_secs(3);
        context.runtime_config.project.sandbox = None;
        context.runtime_config.project.legacy_extra.insert("memoryScheduler".into(),serde_json::json!({"transport":{"backend":"general_scheduler","config":{"use_redis_queue":true,"redis_config":{"host":"127.0.0.1","port":port}}}}));
        let session = SessionId::new("redis-status-api").unwrap();
        let api = crate::memos_scheduler_api::SchedulerApi::new(context.clone(), session.clone());
        let statuses = api.status(&["job".into(), "missing".into()]).unwrap();
        let status = statuses[0].as_ref().unwrap();
        assert_eq!(status.status, "failed");
        assert_eq!(status.retry.count, 3);
        assert_eq!(
            status.retry.retry_at.as_deref(),
            Some("2027-01-15T08:00:00+00:00")
        );
        assert!(statuses[1].is_none());
        let receipt = serde_json::to_string(&RedisLease {
            consumer: "fenced-consumer".into(),
            cube: None,
            items: std::collections::BTreeMap::from([(
                "job".into(),
                ("query".into(), "25-0".into()),
            )]),
        })
        .unwrap();
        assert!(
            api.fail(&["job".into()], &receipt, "model unavailable", 5)
                .unwrap()
        );
        let facade = crate::memos_service_runtime::MosFacade::new(context.clone(), session);
        assert!(
            !facade
                .fail_tasks(&["job".into()], &receipt, "late failure", 5)
                .unwrap()
        );
        assert!(!crate::memory::persistent_memory_database_path(&context).exists());
        let commands = server.join().unwrap();
        assert_eq!(commands[0][0], "HMGET");
        for command in &commands[1..] {
            assert_eq!(command[8], "fenced-consumer");
            assert_eq!(command[9], "25-0");
            assert_eq!(command[10], "failed");
            assert_eq!(command[12], "5");
            assert_eq!(command[14], "job");
            assert!(command[1].contains("id~=ARGV[8]"));
        }
    }
}
