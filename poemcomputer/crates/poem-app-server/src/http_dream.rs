//! Native Dream HTTP execution using upstream motive, recall, reasoning and
//! diary stages. Local SQLite and configured Neo4j persistence share the
//! algorithms and callbacks; graph sources never enter canonical SQLite rows.
use crate::memos_generation::MemoryModel;
use crate::{HttpMethod, HttpRequest, MemoryApi, MemoryApiError, MemoryIdentity};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
#[path = "http_dream_context.rs"]
mod contextualization;
#[cfg(test)]
#[path = "http_dream_graph_tests.rs"]
mod graph_tests;

type Key = (String, String, String);
#[derive(Default)]
struct Signals {
    locks: BTreeMap<Key, Arc<tokio::sync::Mutex<()>>>,
}
#[derive(Clone, Default)]
pub(crate) struct DreamRuntime {
    signals: Arc<tokio::sync::Mutex<Signals>>,
    context: Option<poem_cli::CliContext>,
    hooks: Vec<Arc<dyn crate::DreamPersistenceHook>>,
}

pub(crate) fn is_route(path: &str) -> bool {
    matches!(
        path.split('?').next(),
        Some(
            "/dream/diary"
                | "/dream/diary/health"
                | "/dream/trigger/cube"
                | "/dream/run"
                | "/dream/hooks/drain"
        )
    )
}
fn validation(s: impl Into<String>) -> MemoryApiError {
    MemoryApiError::Validation(s.into())
}
fn key(identity: &MemoryIdentity) -> Key {
    (
        identity.workspace_id.clone(),
        identity.user_id.clone().unwrap_or_default(),
        identity.cube_id.clone(),
    )
}
pub(crate) fn enrich_extracted(entries: &mut [poem_db::MemoryEntry], identity: &MemoryIdentity) {
    use poem_memory::memos_dream_enrichment::{EnrichmentOptions, EnrichmentRecord};
    let mut items = entries
        .iter()
        .map(|entry| EnrichmentRecord {
            memory: entry.value.clone(),
            metadata: entry.metadata.clone(),
        })
        .collect::<Vec<_>>();
    poem_memory::memos_dream_enrichment::enrich(
        &mut items,
        Some(&json!({"session_id":identity.session_id})),
        "fine",
        EnrichmentOptions::from_env(),
    );
    for (entry, item) in entries.iter_mut().zip(items) {
        entry.metadata = item.metadata;
    }
}
fn timestamp(entry: &poem_db::MemoryEntry) -> &str {
    entry.metadata["created_at"].as_str().unwrap_or("")
}
fn unique(prefix: &str) -> String {
    format!("{prefix}{}", uuid::Uuid::new_v4().simple())
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiaryFilter {
    task_id: Option<String>,
    created_after: Option<String>,
    created_before: Option<String>,
    limit: Option<usize>,
}

impl DreamRuntime {
    pub(crate) fn has_hooks(&self) -> bool {
        !self.hooks.is_empty()
    }
    pub(crate) async fn retry_hooks(
        &self,
        api: &MemoryApi,
        identity: &MemoryIdentity,
    ) -> Result<usize, MemoryApiError> {
        crate::http_dream_hooks::drain_after_hooks(api, identity, &self.hooks).await
    }
    pub(crate) fn with_context(mut self, context: poem_cli::CliContext) -> Self {
        self.context = Some(context);
        self
    }
    pub(crate) fn with_persistence_hook(
        mut self,
        hook: Arc<dyn crate::DreamPersistenceHook>,
    ) -> Self {
        self.hooks.push(hook);
        self
    }
    #[cfg(test)]
    pub(crate) async fn record_add(&self, api: &MemoryApi, identity: &MemoryIdentity, id: String) {
        let Some(user) = identity.user_id.as_deref() else {
            return;
        };
        if let Err(error) = api
            .sqlite_store()
            .record_dream_signal(&identity.access(), user, &identity.cube_id, &id)
            .await
        {
            tracing::error!(%error,"Dream signal persistence failed");
        }
    }
    pub(crate) async fn should_trigger(&self, api: &MemoryApi, identity: &MemoryIdentity) -> bool {
        let Some(user) = identity.user_id.as_deref() else {
            return false;
        };
        match api
            .sqlite_store()
            .dream_signal_snapshot(&identity.access(), user, &identity.cube_id)
            .await
        {
            Ok(signals) => signals.len() >= 100,
            Err(error) => {
                tracing::error!(%error,"Dream signal lookup failed");
                false
            }
        }
    }
    pub(crate) async fn handle(
        &self,
        api: &MemoryApi,
        model: Option<Arc<dyn MemoryModel>>,
        enabled: bool,
        request: HttpRequest,
        scope: &[MemoryIdentity],
    ) -> Result<Value, MemoryApiError> {
        let path = request.path.split('?').next().unwrap();
        if path == "/dream/diary/health" {
            if request.method != HttpMethod::Get {
                return Err(validation("Dream health requires GET"));
            }
            return Ok(
                json!({"plugin":"dream","version":"0.1.0","scheduler_connected":false,
                "local_execution_enabled":enabled,"trigger_threshold":100,"enabled":enabled,"persistence":"canonical_sqlite","execution_transport":"local_task"}),
            );
        }
        if request.method != HttpMethod::Post {
            return Err(validation("Dream operation requires POST"));
        }
        let mut body = request.body.unwrap_or(json!({}));
        let query = crate::http_scheduler::parameters(&request.path)?;
        if path == "/dream/trigger/cube" {
            let fields = body
                .as_object_mut()
                .ok_or_else(|| validation("Dream body must be an object"))?;
            for name in [
                "cube_id",
                "user_id",
                "user_name",
                "session_id",
                "recover_task_id",
            ] {
                if let Some(value) = query.get(name) {
                    if fields
                        .get(name)
                        .is_some_and(|old| old.as_str() != Some(value))
                    {
                        return Err(validation("conflicting Dream parameters"));
                    }
                    fields.insert(name.into(), json!(value));
                }
            }
        }
        let cube = body["cube_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| validation("cube_id is required"))?
            .to_owned();
        let mut identity = if !scope.is_empty() {
            scope
                .iter()
                .find(|i| i.cube_id == cube)
                .cloned()
                .ok_or_else(|| {
                    MemoryApiError::Forbidden("Dream cube outside authenticated scope".into())
                })?
        } else {
            let identity: MemoryIdentity = serde_json::from_value(body["identity"].clone())
                .map_err(|e| validation(e.to_string()))?;
            if identity.cube_id != cube {
                return Err(MemoryApiError::Forbidden(
                    "Dream cube identity mismatch".into(),
                ));
            }
            identity
        };
        if let Some(session) = body
            .get("session_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            identity.session_id = Some(session.into());
        }
        identity.validate()?;
        if body
            .get("user_id")
            .and_then(Value::as_str)
            .is_some_and(|u| !u.is_empty() && identity.user_id.as_deref() != Some(u))
        {
            return Err(MemoryApiError::Forbidden(
                "Dream user outside authenticated scope".into(),
            ));
        }
        if !api
            .sqlite_store()
            .memos_cube_access(&identity.access(), &cube)
            .await?
        {
            return Err(MemoryApiError::Forbidden("Dream cube access denied".into()));
        }
        match path {
            "/dream/hooks/drain" => {
                let completed =
                    crate::http_dream_hooks::drain_after_hooks(api, &identity, &self.hooks).await?;
                Ok(json!({"mem_cube_id":cube,"completed_batches":completed}))
            }
            "/dream/diary" => {
                Self::diaries(
                    api,
                    &identity,
                    body.get("filter").cloned(),
                    self.context.as_ref(),
                )
                .await
            }
            "/dream/run" => {
                let user = identity
                    .user_id
                    .as_deref()
                    .ok_or_else(|| validation("Dream requires user identity"))?;
                let task = api
                    .sqlite_store()
                    .current_dream_run(&identity.access(), user, &identity.cube_id)
                    .await?;
                Ok(json!({"mem_cube_id":cube,"running_task_id":task}))
            }
            "/dream/trigger/cube" => {
                let recover = match body.get("recover_task_id") {
                    None => None,
                    Some(Value::String(task)) if !task.trim().is_empty() && task.len() <= 4096 => {
                        Some(task.as_str())
                    }
                    _ => return Err(validation("invalid recover_task_id")),
                };
                let accepted = if enabled {
                    self.trigger_replacing(api.clone(), identity, model, recover)
                        .await?
                } else {
                    false
                };
                Ok(json!({"accepted":accepted,"plugin":"dream","scope":"cube","mem_cube_id":cube}))
            }
            _ => unreachable!(),
        }
    }
    async fn diaries(
        api: &MemoryApi,
        identity: &MemoryIdentity,
        filter: Option<Value>,
        context: Option<&poem_cli::CliContext>,
    ) -> Result<Value, MemoryApiError> {
        let filter: DiaryFilter =
            serde_json::from_value(filter.filter(|v| !v.is_null()).unwrap_or(json!({})))
                .map_err(|e| validation(e.to_string()))?;
        let limit = filter.limit.unwrap_or(20);
        if limit > 10000 {
            return Err(validation("Dream diary limit exceeds 10000"));
        }
        let entries = if let Some(graph) = bind_graph(context, identity).await? {
            require_graph_access(api, identity).await?;
            let snapshot = tokio::task::spawn_blocking(move || graph.snapshot())
                .await
                .map_err(|error| MemoryApiError::Upstream(error.to_string()))?
                .map_err(MemoryApiError::Upstream)?;
            require_graph_access(api, identity).await?;
            snapshot.entries
        } else {
            api.list_cube_memories(identity).await?
        };
        let mut entries = entries
            .into_iter()
            .filter(|e| e.metadata["memory_type"] == "DreamDiary")
            .collect::<Vec<_>>();
        if let Some(id) = filter.task_id {
            entries.retain(|e| e.id == id);
        } else {
            entries.retain(|e| {
                filter
                    .created_after
                    .as_deref()
                    .is_none_or(|after| timestamp(e) >= after)
                    && filter
                        .created_before
                        .as_deref()
                        .is_none_or(|before| timestamp(e) < before)
            });
            entries.sort_by(|a, b| timestamp(b).cmp(timestamp(a)));
            entries.truncate(limit);
        }
        let data=entries.iter().map(|e|{
            let m=&e.metadata;
            json!({"task_id":e.id,"status":m.get("status").unwrap_or(&json!("completed")),
                "created_at":m.get("created_at").unwrap_or(&json!("")),"title":m.get("title").unwrap_or(&json!("")),
                "provenance":m.get("provenance").unwrap_or(&json!("unknown")),"summary":m.get("summary").unwrap_or(&json!("")),"dream_entry":m.get("dream_entry").unwrap_or(&json!("")),
                "motive":m.get("motive").unwrap_or(&Value::Null),"context_events":m.get("context_events").unwrap_or(&json!([])),
                "themes":m.get("themes").unwrap_or(&json!([]))})
        }).collect::<Vec<_>>();
        Ok(json!({"code":200,"message":"Dream diary retrieved successfully","data":data}))
    }
    pub(crate) async fn trigger(
        &self,
        api: MemoryApi,
        identity: MemoryIdentity,
        model: Option<Arc<dyn MemoryModel>>,
    ) -> Result<bool, MemoryApiError> {
        self.trigger_replacing(api, identity, model, None).await
    }
    async fn trigger_replacing(
        &self,
        api: MemoryApi,
        identity: MemoryIdentity,
        model: Option<Arc<dyn MemoryModel>>,
        expected: Option<&str>,
    ) -> Result<bool, MemoryApiError> {
        self.trigger_guarded(api, identity, model, expected, false)
            .await
    }
    pub(crate) async fn recover_expired(
        &self,
        api: MemoryApi,
        identity: MemoryIdentity,
        model: Option<Arc<dyn MemoryModel>>,
        expected: &str,
    ) -> Result<bool, MemoryApiError> {
        self.trigger_guarded(api, identity, model, Some(expected), true)
            .await
    }
    async fn trigger_guarded(
        &self,
        api: MemoryApi,
        identity: MemoryIdentity,
        model: Option<Arc<dyn MemoryModel>>,
        expected: Option<&str>,
        expired_only: bool,
    ) -> Result<bool, MemoryApiError> {
        if let Err(error) =
            crate::http_dream_hooks::drain_after_hooks(&api, &identity, &self.hooks).await
        {
            tracing::warn!(%error, "Dream hook retry deferred");
        }
        let key = key(&identity);
        let lock = {
            let mut signals = self.signals.lock().await;
            signals.locks.entry(key.clone()).or_default().clone()
        };
        let Ok(guard) = lock.try_lock_owned() else {
            return Ok(false);
        };
        // The previous owner may have drained the signals while we obtained the
        // per-cube lock. Capture only signals belonging to this ownership period.
        let task_id = unique("dream_task_");
        let user = identity
            .user_id
            .as_deref()
            .ok_or_else(|| MemoryApiError::Forbidden("Dream requires user identity".into()))?;
        let snapshot = if expired_only {
            api.sqlite_store()
                .claim_expired_dream_run(
                    &identity.access(),
                    user,
                    &identity.cube_id,
                    &task_id,
                    expected.unwrap(),
                    chrono::Utc::now().timestamp(),
                )
                .await?
        } else {
            api.sqlite_store()
                .claim_dream_run_replacing(
                    &identity.access(),
                    user,
                    &identity.cube_id,
                    &task_id,
                    expected,
                )
                .await?
        };
        let Some(snapshot) = snapshot else {
            return Ok(false);
        };
        let through = snapshot.last().map(|(sequence, _)| *sequence).unwrap_or(0);
        let ids = snapshot.into_iter().map(|(_, id)| id).collect::<Vec<_>>();
        let runtime = self.clone();
        tokio::spawn(async move {
            let _guard = guard;
            let user = identity.user_id.as_deref().unwrap();
            let store = api.sqlite_store();
            let result = {
                let execution = async {
                    if !store
                        .start_dream_run(&identity.access(), user, &identity.cube_id, &task_id)
                        .await?
                    {
                        return Ok(());
                    }
                    if let Some(plan) = store
                        .remote_dream_plan(&identity.access(), &identity.cube_id, &task_id)
                        .await?
                    {
                        let graph = bind_graph(runtime.context.as_ref(), &identity)
                            .await?
                            .ok_or_else(|| {
                                MemoryApiError::Upstream(
                                    "remote Dream backend is no longer configured".into(),
                                )
                            })?;
                        settle_remote_plan(&api, &identity, graph, &task_id, &plan).await?;
                        if let Err(error) = crate::http_dream_hooks::drain_after_hooks(
                            &api,
                            &identity,
                            &runtime.hooks,
                        )
                        .await
                        {
                            tracing::warn!(%error, "Dream recovered remote hook batch awaits retry");
                        }
                        return Ok(());
                    }
                    if let Some(plan) = store
                        .dream_plan(&identity.access(), &identity.cube_id, &task_id)
                        .await?
                    {
                        for entry in &plan.writes {
                            store
                                .ensure_session(&entry.thread_id, std::path::Path::new("."))
                                .await?;
                        }
                        store
                            .commit_dream_outputs(
                                &identity.access(),
                                &identity.cube_id,
                                plan.writes,
                                &plan.sources,
                                &task_id,
                                plan.through_sequence,
                            )
                            .await?;
                        if let Err(error) = crate::http_dream_hooks::drain_after_hooks(
                            &api,
                            &identity,
                            &runtime.hooks,
                        )
                        .await
                        {
                            tracing::warn!(%error, "Dream recovered hook batch awaits retry");
                        }
                        return Ok(());
                    }
                    run_pipeline_with_context(
                        &api,
                        &identity,
                        &ids,
                        model,
                        runtime.context.as_ref(),
                        &runtime.hooks,
                        Some((&task_id, through)),
                    )
                    .await
                };
                tokio::pin!(execution);
                let heartbeat = async {
                    let mut ticks = tokio::time::interval(std::time::Duration::from_secs(30));
                    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    loop {
                        ticks.tick().await;
                        match store
                            .renew_dream_run(
                                &identity.access(),
                                user,
                                &identity.cube_id,
                                &task_id,
                                chrono::Utc::now().timestamp(),
                            )
                            .await
                        {
                            Ok(true) => {}
                            Ok(false) => {
                                return Err(validation("Dream run ownership expired or replaced"));
                            }
                            Err(error) => return Err(error.into()),
                        }
                    }
                };
                tokio::pin!(heartbeat);
                tokio::select! {
                    biased;
                    result = &mut execution => result,
                    result = &mut heartbeat => result,
                }
            }; // Drop both futures and their transactions before updating failure status.
            if let Err(error) = result {
                tracing::warn!(%error,"Dream execution failed");
                let status = if matches!(
                    &error,
                    MemoryApiError::Database(_)
                        | MemoryApiError::ServiceUnavailable(_)
                        | MemoryApiError::Upstream(_)
                ) {
                    store
                        .schedule_dream_retry(
                            &identity.access(),
                            user,
                            &identity.cube_id,
                            &task_id,
                            &error.to_string(),
                            chrono::Utc::now().timestamp(),
                        )
                        .await
                } else {
                    store
                        .fail_dream_run(
                            &identity.access(),
                            user,
                            &identity.cube_id,
                            &task_id,
                            &error.to_string(),
                        )
                        .await
                };
                if let Err(status_error) = status {
                    tracing::error!(%status_error,"Dream failure status and ownership update failed");
                }
            }
        });
        Ok(true)
    }
}

#[derive(Deserialize)]
struct Motive {
    #[serde(default)]
    motive_id: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    memory_ids: Vec<String>,
}
async fn generate(model: &Arc<dyn MemoryModel>, prompt: String) -> Result<Value, String> {
    generate_json(model, prompt, false).await
}
async fn generate_json(
    model: &Arc<dyn MemoryModel>,
    prompt: String,
    generic_fence: bool,
) -> Result<Value, String> {
    let mut budget = poem_memory::memos_operation_budget::OperationBudget::new(1, 4096)
        .map_err(|error| error.to_string())?;
    let estimated_tokens = (prompt.len() as u32 / 4).saturating_add(256);
    if !budget.reserve(estimated_tokens) {
        return Err("Dream LLM operation budget exceeded".into());
    }
    let model = model.clone();
    let response = tokio::task::spawn_blocking(move || {
        model.generate_for_operation(
            "dream_reconcile",
            &json!([{"role":"user","content":prompt}]),
            &Default::default(),
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    let text = response.trim();
    let text = text
        .strip_prefix("```json")
        .or_else(|| {
            if generic_fence {
                text.strip_prefix("```")
            } else {
                None
            }
        })
        .unwrap_or(text)
        .trim();
    serde_json::from_str(text.strip_suffix("```").unwrap_or(text).trim()).map_err(|e| e.to_string())
}
fn dream_insight_confidence(raw: &Value) -> f64 {
    raw.get("confidence")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
        .unwrap_or(0.5)
        .min(0.8)
}

fn template(text: &str, values: &[(&str, String)]) -> String {
    // Python universal-newline loading normalizes the template, while inserted
    // memory content must retain its original characters and line endings.
    let normalized = text.replace("\r\n", "\n");
    let mut rest = normalized.as_str();
    let mut result = String::new();
    while !rest.is_empty() {
        if rest.starts_with("{{") {
            result.push('{');
            rest = &rest[2..];
        } else if rest.starts_with("}}") {
            result.push('}');
            rest = &rest[2..];
        } else if rest.starts_with('{') {
            if let Some(end) = rest.find('}') {
                if let Some((_, value)) = values.iter().find(|(name, _)| *name == &rest[1..end]) {
                    result.push_str(value);
                    rest = &rest[end + 1..];
                    continue;
                }
            }
            result.push('{');
            rest = &rest[1..];
        } else {
            let character = rest.chars().next().unwrap();
            result.push(character);
            rest = &rest[character.len_utf8()..];
        }
    }
    result
}
fn title(description: &str) -> String {
    let text = description.trim();
    if text.is_empty() {
        return "Dream".into();
    }
    let first = text
        .char_indices()
        .find(|(_, c)| "。！？.!?\n".contains(*c))
        .map(|(offset, c)| &text[..offset + c.len_utf8()])
        .unwrap_or(text)
        .trim_end();
    if first.chars().count() <= 30 {
        first.into()
    } else {
        format!("{}…", first.chars().take(30).collect::<String>().trim_end())
    }
}
fn block(entries: &[&poem_db::MemoryEntry], scores: Option<&BTreeMap<String, f64>>) -> String {
    if entries.is_empty() {
        return "(none)".into();
    }
    let mut ordered = entries.to_vec();
    ordered.sort_by(|a, b| timestamp(a).cmp(timestamp(b)));
    ordered
        .iter()
        .map(|e| {
            let suffix = scores
                .and_then(|s| s.get(&e.id))
                .map(|s| format!(" (relevance: {s:.3})"))
                .unwrap_or_default();
            format!(
                "- [{}]{} {}",
                e.id,
                suffix,
                e.value.chars().take(1200).collect::<String>()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

async fn bind_graph(
    context: Option<&poem_cli::CliContext>,
    identity: &MemoryIdentity,
) -> Result<Option<crate::memos_dream_graph_runtime::GraphDreamRuntime>, MemoryApiError> {
    let Some(context) = context else {
        return Ok(None);
    };
    let context = context.clone();
    let identity = identity.clone();
    tokio::task::spawn_blocking(move || crate::memos_dream_graph_runtime::bind(&context, &identity))
        .await
        .map_err(|error| MemoryApiError::Upstream(error.to_string()))?
        .map_err(MemoryApiError::Upstream)
}

async fn require_graph_access(
    api: &MemoryApi,
    identity: &MemoryIdentity,
) -> Result<(), MemoryApiError> {
    if !api.has_registered_cube_access(identity).await? {
        return Err(MemoryApiError::Forbidden(
            "remote Dream requires current Cube authorization".into(),
        ));
    }
    Ok(())
}

/// Replay the graph's immutable plan before settling the local coordinator.
/// A crash between these steps reuses the graph receipt on the next lease.
async fn settle_remote_plan(
    api: &MemoryApi,
    identity: &MemoryIdentity,
    graph: crate::memos_dream_graph_runtime::GraphDreamRuntime,
    task: &str,
    plan: &Value,
) -> Result<(), MemoryApiError> {
    require_graph_access(api, identity).await?;
    let through = plan["through_sequence"]
        .as_i64()
        .ok_or_else(|| MemoryApiError::Validation("remote Dream signal boundary missing".into()))?;
    let remote = plan["remote_dream"].clone();
    let receipt = tokio::task::spawn_blocking(move || graph.replay(&remote))
        .await
        .map_err(|error| MemoryApiError::Upstream(error.to_string()))?
        .map_err(MemoryApiError::Upstream)?;
    require_graph_access(api, identity).await?;
    api.sqlite_store()
        .commit_remote_dream_outputs(
            &identity.access(),
            &identity.cube_id,
            task,
            through,
            &receipt,
        )
        .await?;
    Ok(())
}

async fn persist_remote_graph(
    api: &MemoryApi,
    identity: &MemoryIdentity,
    graph: crate::memos_dream_graph_runtime::GraphDreamRuntime,
    snapshot: crate::memos_dream_graph_runtime::GraphDreamSnapshot,
    writes: Vec<poem_db::MemoryEntry>,
    existing: &[poem_db::MemoryEntry],
    pending: &[String],
    mut snapshots: BTreeMap<String, poem_db::MemoryEntry>,
    hooks: &[Arc<dyn crate::DreamPersistenceHook>],
    run: Option<(&str, i64)>,
) -> Result<(), MemoryApiError> {
    let keys = crate::http_dream_hooks::hook_keys(hooks).map_err(MemoryApiError::Validation)?;
    let mut results = crate::http_dream_hooks::results_from_writes(&writes);
    if !writes.is_empty() {
        for hook in hooks {
            if let Err(error) = hook.before_persist(&identity.cube_id, &mut results) {
                tracing::warn!(%error, "Dream remote before_persist hook failed");
            }
        }
    }
    let writes = crate::http_dream_hooks::plan_results(
        identity,
        &results,
        existing,
        &writes,
        pending,
        &mut snapshots,
    )?;
    let sources = snapshots.into_values().collect::<Vec<_>>();
    let hook_results =
        (!hooks.is_empty()).then(|| crate::http_dream_hooks::delivery_payload(&keys, &results));
    let graph_task = run
        .map(|(task, _)| task.to_owned())
        .unwrap_or_else(|| format!("dream-direct-{}", uuid::Uuid::new_v4()));
    require_graph_access(api, identity).await?;
    let remote = tokio::task::spawn_blocking(move || {
        snapshot.reserve(&graph_task, &writes, &sources, hook_results)
    })
    .await
    .map_err(|error| MemoryApiError::Upstream(error.to_string()))?
    .map_err(MemoryApiError::Upstream)?;
    if let Some((task, through)) = run {
        // The selected remote plan can be a prior reservation after a crash;
        // stage its original hooks as well, never a regenerated callback batch.
        let selected_hooks = remote["plan"]["hook_results"].as_array().cloned();
        api.sqlite_store()
            .stage_remote_dream_plan(
                &identity.access(),
                &identity.cube_id,
                task,
                through,
                &remote,
                selected_hooks,
            )
            .await?;
        settle_remote_plan(
            api,
            identity,
            graph,
            task,
            &json!({"through_sequence":through,"remote_dream":remote}),
        )
        .await?;
        if let Err(error) = crate::http_dream_hooks::drain_after_hooks(api, identity, hooks).await {
            tracing::warn!(%error, "Dream remote hook batch awaits retry");
        }
    } else {
        tokio::task::spawn_blocking(move || graph.replay(&remote))
            .await
            .map_err(|error| MemoryApiError::Upstream(error.to_string()))?
            .map_err(MemoryApiError::Upstream)?;
        require_graph_access(api, identity).await?;
        for hook in hooks {
            if let Err(error) = hook.after_persist(&identity.cube_id, &mut results) {
                tracing::warn!(%error, "Dream remote after_persist hook failed");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
async fn run_pipeline(
    api: &MemoryApi,
    identity: &MemoryIdentity,
    ids: &[String],
    model: Option<Arc<dyn MemoryModel>>,
) -> Result<(), MemoryApiError> {
    run_pipeline_with_context(api, identity, ids, model, None, &[], None).await
}
async fn run_pipeline_with_context(
    api: &MemoryApi,
    identity: &MemoryIdentity,
    ids: &[String],
    model: Option<Arc<dyn MemoryModel>>,
    context: Option<&poem_cli::CliContext>,
    hooks: &[Arc<dyn crate::DreamPersistenceHook>],
    run: Option<(&str, i64)>,
) -> Result<(), MemoryApiError> {
    let started = std::time::Instant::now();
    if ids.is_empty() {
        if let Some((task, through)) = run {
            api.sqlite_store()
                .commit_dream_outputs(
                    &identity.access(),
                    &identity.cube_id,
                    Vec::new(),
                    &[],
                    task,
                    through,
                )
                .await?;
        }
        return Ok(());
    }
    let model = if let Some(context) = context {
        let context = context.clone();
        match tokio::task::spawn_blocking(move || {
            crate::memos_generation::configured_dream_model(&context)
        })
        .await
        {
            Ok(Ok(Some(configured))) => Some(configured),
            Ok(Ok(None)) => model,
            _ => {
                tracing::warn!("Dream role model unavailable; using fallback");
                model
            }
        }
    } else {
        model
    };
    let remote_graph = bind_graph(context, identity).await?;
    let remote_snapshot = if let Some(graph) = &remote_graph {
        require_graph_access(api, identity).await?;
        let graph = graph.clone();
        Some(
            tokio::task::spawn_blocking(move || graph.snapshot())
                .await
                .map_err(|error| MemoryApiError::Upstream(error.to_string()))?
                .map_err(MemoryApiError::Upstream)?,
        )
    } else {
        None
    };
    let entries = match &remote_snapshot {
        Some(snapshot) => snapshot.entries.clone(),
        None => api.list_cube_memories(identity).await?,
    };
    let context_plan = contextualization::plan(
        identity,
        &entries,
        ids,
        model.as_ref(),
        context,
        &contextualization::Options::from_env(),
    )
    .await?;
    let by_id = entries
        .iter()
        .map(|e| (e.id.as_str(), e))
        .collect::<BTreeMap<_, _>>();
    let source = ids
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).copied())
        .collect::<Vec<_>>();
    // Every input to motive formation can influence the eventual insight, even
    // if the model excludes it from the selected motive's memory_ids.
    let mut source_snapshots = source
        .iter()
        .map(|entry| (entry.id.clone(), (**entry).clone()))
        .collect::<BTreeMap<_, _>>();
    for snapshot in context_plan.snapshots {
        source_snapshots
            .entry(snapshot.id.clone())
            .or_insert(snapshot);
    }
    let fallback = || {
        vec![Motive {
            motive_id: format!("motive:{}", identity.cube_id),
            description: "Fallback: pending memories accumulated without LLM analysis.".into(),
            memory_ids: ids.to_vec(),
        }]
    };
    let motives = if let Some(model) = model.as_ref().filter(|_| !source.is_empty()) {
        let memories = source
            .iter()
            .map(|e| {
                format!(
                    "- [{}] {}",
                    e.id,
                    e.value.chars().take(8000).collect::<String>()
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let prompt = template(
            include_str!("dream_prompts/motive_prompt.txt"),
            &[("memories_block", memories), ("max_motives", "3".into())],
        );
        match generate(model, prompt).await {
            Ok(Value::Array(raw)) => raw
                .into_iter()
                .take(3)
                .map(serde_json::from_value::<Motive>)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| MemoryApiError::Upstream(e.to_string()))?,
            Ok(_) => Vec::new(),
            Err(error) => {
                tracing::warn!(%error,"Dream motive formation fallback");
                fallback()
            }
        }
    } else {
        fallback()
    };
    let mut writes = context_plan.writes;
    for mut motive in motives {
        if motive.motive_id.is_empty() {
            motive.motive_id = format!("motive:{}", identity.cube_id);
        }
        // Model-selected IDs remain constrained to the authorized pending set.
        motive.memory_ids.retain(|id| ids.contains(id));
        let source = motive
            .memory_ids
            .iter()
            .filter_map(|id| by_id.get(id.as_str()).copied())
            .collect::<Vec<_>>();
        let source_ids = motive
            .memory_ids
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        let mut recalled = BTreeMap::<String, f64>::new();
        for source in &source {
            let Some(vector) = source.metadata["embedding"]
                .as_array()
                .filter(|v| !v.is_empty())
            else {
                continue;
            };
            let Some(vector) = vector.iter().map(Value::as_f64).collect::<Option<Vec<_>>>() else {
                continue;
            };
            for scope in ["UserMemory", "LongTermMemory"] {
                let mut hits = Vec::new();
                for candidate in &entries {
                    if candidate.metadata["memory_type"] != scope
                        || candidate.metadata["status"] != "activated"
                    {
                        continue;
                    }
                    let Some(other) = candidate.metadata["embedding"]
                        .as_array()
                        .and_then(|a| a.iter().map(Value::as_f64).collect::<Option<Vec<_>>>())
                    else {
                        continue;
                    };
                    if let Ok(score) = poem_memory::memos_reranker::cosine(&vector, &other) {
                        hits.push((candidate.id.clone(), score));
                    }
                }
                hits.sort_by(|a, b| b.1.total_cmp(&a.1));
                for (id, score) in hits
                    .into_iter()
                    .take(10)
                    .filter(|(id, _)| !source_ids.contains(id.as_str()))
                {
                    recalled
                        .entry(id)
                        .and_modify(|old| *old = old.max(score))
                        .or_insert(score);
                }
            }
        }
        let mut ranked = recalled.iter().collect::<Vec<_>>();
        ranked.sort_by(|a, b| b.1.total_cmp(a.1));
        let related = ranked
            .into_iter()
            .take(10)
            .filter_map(|(id, _)| by_id.get(id.as_str()).copied())
            .collect::<Vec<_>>();
        let fallback_action = || {
            (
                String::new(),
                "Fallback: LLM unavailable, placeholder for manual review.".to_owned(),
                !motive.memory_ids.is_empty(),
                0.0,
            )
        };
        let (content, rationale, has_action, confidence) = if let Some(model) = &model {
            for entry in source.iter().chain(&related) {
                source_snapshots
                    .entry(entry.id.clone())
                    .or_insert_with(|| (**entry).clone());
            }
            let prompt = template(
                include_str!("dream_prompts/reasoning_prompt.txt"),
                &[
                    ("motive_description", motive.description.clone()),
                    ("source_memories_block", block(&source, None)),
                    ("related_memories_block", block(&related, Some(&recalled))),
                ],
            );
            match generate(model, prompt).await {
                Ok(raw) if raw.is_object() => {
                    let text = |name: &str| -> Result<String, MemoryApiError> {
                        match raw.get(name) {
                            None => Ok(String::new()),
                            Some(Value::String(value)) => Ok(value.trim().to_owned()),
                            Some(_) => Err(MemoryApiError::Upstream(format!(
                                "Dream {name} must be text"
                            ))),
                        }
                    };
                    let content = text("dream_content")?;
                    let rationale = text("hypothetical_question")?;
                    let has_action = !content.is_empty();
                    let confidence = dream_insight_confidence(&raw);
                    (content, rationale, has_action, confidence)
                }
                Ok(_) => fallback_action(),
                Err(error) => {
                    tracing::warn!(%error,"Dream reasoning fallback");
                    fallback_action()
                }
            }
        } else {
            fallback_action()
        };
        let now = chrono::Utc::now()
            .naive_utc()
            .format("%Y-%m-%dT%H:%M:%S%.6f")
            .to_string();
        let session = poem_protocol::SessionId::new(
            identity
                .session_id
                .clone()
                .unwrap_or_else(|| unique("dream_session_")),
        )
        .map_err(|e| validation(e.to_string()))?;
        api.sqlite_store()
            .ensure_session(&session, std::path::Path::new("."))
            .await?;
        let make = |id: String, value: String, metadata: Value| {
            let mut entry = poem_db::MemoryEntry::new(
                session.clone(),
                poem_db::MemoryScope::Project,
                id.clone(),
                value,
            )
            .with_ownership(
                identity.workspace_id.clone(),
                identity.user_id.clone(),
                identity.agent_id.clone(),
            );
            entry.id = id;
            entry.metadata = metadata;
            entry.metadata["mem_cube_id"] = json!(identity.cube_id);
            entry.metadata["memory_mode"] = json!("memos");
            entry
        };
        if !content.is_empty() && !rationale.is_empty() {
            writes.push(make(unique("dream_mem_"),content.clone(),json!({"type":"InsightMemory","memory_type":"InsightMemory",
                "status":"activated","source":"dream","created_at":now,"dream_action_type":"create","target_memory_type":"InsightMemory",
                "provenance":"model","rationale":rationale,"confidence":confidence,"epistemic_status":"hypothesis","source_memory_ids":motive.memory_ids,"info":{"cluster_id":format!("cluster:{}",motive.motive_id)}})));
        }
        let title = title(&motive.description);
        let summary = if motive.description.is_empty() {
            "(no motive description)"
        } else {
            &motive.description
        };
        let formatted = if content.is_empty() {
            format!("{title}\n\n{summary}")
        } else {
            format!("{title}\n\n{summary}\n\n{content}")
        };
        writes.push(make(unique("dream_diary_"),formatted,json!({"type":"dream_diary","memory_type":"DreamDiary",
            "provenance":if content.is_empty(){"fallback"}else{"model"},"status":if content.is_empty(){"skipped"}else{"completed"},"source":"system","title":title,"summary":summary,
            "dream_entry":content,"motive":{"type":"newness","why_now":motive.description,"source_memory_count":motive.memory_ids.len(),
                "related_memory_count":related.len()},"context_events":[],"themes":[],"tags":["dream","diary"],"created_at":now,"updated_at":now,
            "actions_summary":if has_action {json!([{"type":"create","target":"InsightMemory","rationale":rationale}])}else{json!([])},
            "dream_actions":if has_action {json!([{"action_type":"create","target_memory_type":"InsightMemory","target_memory_id":null,"source_memory_ids":motive.memory_ids,"new_content":content,"rationale":rationale,"confidence":if content.is_empty(){0.0}else{confidence},"metadata":{"provenance":"model","epistemic_status":"hypothesis"}}])}else{json!([])},
            "user_id":identity.user_id,"session_id":identity.session_id.clone().unwrap_or_default(),"info":{"cluster_id":format!("cluster:{}",motive.motive_id),
                "mem_cube_id":identity.cube_id,"pending_memory_ids":ids,"source_memory_ids":motive.memory_ids}})));
    }
    if let (Some(graph), Some(snapshot)) = (remote_graph, remote_snapshot) {
        let result = persist_remote_graph(
            api,
            identity,
            graph,
            snapshot,
            writes,
            &entries,
            ids,
            source_snapshots,
            hooks,
            run,
        )
        .await;
        let _ = api
            .sqlite_store()
            .record_metric(identity.session_id.as_deref(), "memos.dream.calls", 1.0)
            .await;
        let _ = api
            .sqlite_store()
            .record_metric(
                identity.session_id.as_deref(),
                "memos.dream.tokens_estimated",
                ids.len() as f64 * 256.0,
            )
            .await;
        let _ = api
            .sqlite_store()
            .record_metric(
                identity.session_id.as_deref(),
                "memos.dream.latency_ms",
                started.elapsed().as_secs_f64() * 1000.0,
            )
            .await;
        return result;
    }
    let result = crate::http_dream_hooks::persist_with_run(
        api,
        identity,
        writes,
        &entries,
        ids,
        source_snapshots,
        hooks,
        run,
    )
    .await;
    let _ = api
        .sqlite_store()
        .record_metric(identity.session_id.as_deref(), "memos.dream.calls", 1.0)
        .await;
    let _ = api
        .sqlite_store()
        .record_metric(
            identity.session_id.as_deref(),
            "memos.dream.tokens_estimated",
            ids.len() as f64 * 256.0,
        )
        .await;
    let _ = api
        .sqlite_store()
        .record_metric(
            identity.session_id.as_deref(),
            "memos.dream.latency_ms",
            started.elapsed().as_secs_f64() * 1000.0,
        )
        .await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AddMemoryRequest;
    struct Model {
        ids: Vec<String>,
        seen: std::sync::Mutex<Vec<Value>>,
        empty: bool,
    }
    impl MemoryModel for Model {
        fn generate(
            &self,
            messages: &Value,
            _: &poem_memory::memos_openai::Overrides,
        ) -> Result<String, String> {
            if messages[0]["content"]
                .as_str()
                .is_some_and(|s| s.starts_with("You are grouping memories into Contexts"))
            {
                return Ok("{\"contexts\": []}".into());
            }
            self.seen.lock().unwrap().push(messages.clone());
            if self.seen.lock().unwrap().len() == 1 {
                if self.empty {
                    return Ok("[]".into());
                }
                Ok(json!([{"motive_id":"m1","description":"A connected problem. Another sentence.","memory_ids":self.ids}]).to_string())
            } else {
                Ok(json!({"dream_content":"A model-derived insight","hypothetical_question":"Which connection matters?"}).to_string())
            }
        }
        fn generate_stream(
            &self,
            _: &Value,
            _: &poem_memory::memos_openai::Overrides,
            _: &mut dyn FnMut(&str) -> bool,
        ) -> Result<(), String> {
            unreachable!()
        }
    }
    async fn fixture() -> (tempfile::TempDir, MemoryApi, MemoryIdentity) {
        let dir = tempfile::tempdir().unwrap();
        let api = MemoryApi::open(dir.path().join("m.sqlite")).await.unwrap();
        let identity = MemoryIdentity {
            workspace_id: "w".into(),
            cube_id: "c".into(),
            user_id: Some("u".into()),
            agent_id: None,
            session_id: Some("s".into()),
        };
        api.create_cube(crate::CreateCubeRequest {
            identity: identity.clone(),
            name: None,
            path: None,
        })
        .await
        .unwrap();
        (dir, api, identity)
    }
    async fn add(
        api: &MemoryApi,
        identity: &MemoryIdentity,
        key: &str,
        kind: &str,
        vector: Vec<f64>,
    ) -> String {
        api.add(AddMemoryRequest {identity:identity.clone(),key:key.into(),value:key.into(),scope:Default::default(),
            metadata:Some(json!({"memory_type":kind,"status":"activated","embedding":vector,"created_at":"2026-10-01"}))}).await.unwrap().memory.id
    }
    #[tokio::test]
    async fn upstream_motive_recall_reasoning_and_diary_run_against_authorized_records() {
        let (_dir, api, identity) = fixture().await;
        let id = add(&api, &identity, "source", "LongTermMemory", vec![1., 0.]).await;
        add(&api, &identity, "related-human", "UserMemory", vec![1., 0.]).await;
        add(
            &api,
            &identity,
            "exclude-working",
            "WorkingMemory",
            vec![1., 0.],
        )
        .await;
        add(
            &api,
            &identity,
            "exclude-prior-dream",
            "InsightMemory",
            vec![1., 0.],
        )
        .await;
        let mut other = identity.clone();
        other.cube_id = "other".into();
        api.create_cube(crate::CreateCubeRequest {
            identity: other.clone(),
            name: None,
            path: None,
        })
        .await
        .unwrap();
        add(
            &api,
            &other,
            "exclude-other-cube",
            "LongTermMemory",
            vec![1., 0.],
        )
        .await;
        let model = Arc::new(Model {
            ids: vec![id.clone()],
            seen: Default::default(),
            empty: false,
        });
        run_pipeline(&api, &identity, &[id], Some(model.clone()))
            .await
            .unwrap();
        let rows = api.list_cube_memories(&identity).await.unwrap();
        let diary = rows
            .iter()
            .find(|e| e.metadata["memory_type"] == "DreamDiary")
            .unwrap();
        assert_eq!(diary.metadata["dream_entry"], "A model-derived insight");
        assert_eq!(diary.metadata["provenance"], "model");
        assert_eq!(diary.metadata["title"], "A connected problem.");
        assert_eq!(diary.metadata["motive"]["related_memory_count"], 1);
        let metric_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM metrics WHERE metric_type LIKE 'memos.dream.%'",
        )
        .fetch_one(api.sqlite_store().pool())
        .await
        .unwrap();
        assert_eq!(metric_count, 3);
        let insight = rows
            .iter()
            .find(|e| e.id.starts_with("dream_mem_"))
            .unwrap();
        assert_eq!(insight.metadata["confidence"], 0.5);
        assert_eq!(insight.metadata["epistemic_status"], "hypothesis");
        let seen = model.seen.lock().unwrap();
        let reasoning = seen[1][0]["content"].as_str().unwrap();
        assert!(reasoning.contains("related-human"));
        assert!(reasoning.contains("(relevance: 1.000)"));
        assert!(!reasoning.contains("exclude-working"));
        assert!(!reasoning.contains("exclude-prior-dream"));
        assert!(!reasoning.contains("exclude-other-cube"));
    }
    #[tokio::test]
    async fn no_model_writes_skipped_diary_without_fabricated_insight_and_decline_writes_nothing() {
        let (_dir, api, identity) = fixture().await;
        let id = add(&api, &identity, "source", "LongTermMemory", vec![]).await;
        let model = Arc::new(Model {
            ids: vec![id.clone()],
            seen: Default::default(),
            empty: true,
        });
        run_pipeline(&api, &identity, std::slice::from_ref(&id), Some(model))
            .await
            .unwrap();
        assert!(
            !api.list_cube_memories(&identity)
                .await
                .unwrap()
                .iter()
                .any(|e| e.metadata["source"] == "dream")
        );
        run_pipeline(&api, &identity, &[id], None).await.unwrap();
        let rows = api.list_cube_memories(&identity).await.unwrap();
        let diary = rows
            .iter()
            .find(|e| e.metadata["memory_type"] == "DreamDiary")
            .unwrap();
        assert_eq!(diary.metadata["status"], "skipped");
        assert_eq!(diary.metadata["dream_entry"], "");
        assert_eq!(diary.metadata["provenance"], "fallback");
        assert_eq!(
            diary.metadata["actions_summary"][0]["rationale"],
            "Fallback: LLM unavailable, placeholder for manual review."
        );
        assert!(!rows.iter().any(|e| e.id.starts_with("dream_mem_")));
    }
    #[test]
    fn prompt_values_are_not_reformatted_and_titles_truncate_unicode() {
        assert_eq!(
            template(
                "{{json}} {source} {other}",
                &[("source", "{other}".into()), ("other", "text".into())]
            ),
            "{json} {other} text"
        );
        assert_eq!(title(&"忆".repeat(31)), format!("{}…", "忆".repeat(30)));
    }

    #[test]
    fn dream_confidence_is_provisional_and_rejects_invalid_values() {
        for value in [
            json!({}),
            json!({"confidence":"certain"}),
            json!({"confidence":2.0}),
            json!({"confidence":-0.1}),
        ] {
            assert_eq!(dream_insight_confidence(&value), 0.5);
        }
        assert_eq!(dream_insight_confidence(&json!({"confidence":0.2})), 0.2);
        assert_eq!(dream_insight_confidence(&json!({"confidence":1.0})), 0.8);
    }

    #[test]
    fn adapted_dream_prompts_preserve_single_pass_python_formatting() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/dream_prompts_reference.json"
        ))
        .unwrap();
        for (name, source) in [
            ("motive", include_str!("dream_prompts/motive_prompt.txt")),
            (
                "reasoning",
                include_str!("dream_prompts/reasoning_prompt.txt"),
            ),
        ] {
            let case = &fixture[name];
            let values: Vec<_> = case["values"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str().unwrap().to_owned()))
                .collect();
            assert_eq!(
                template(source, &values),
                case["expected"].as_str().unwrap(),
                "{name}"
            );
            let windows_template = source.replace("\r\n", "\n").replace('\n', "\r\n");
            assert_eq!(
                template(&windows_template, &values),
                case["expected"].as_str().unwrap(),
                "{name} CRLF"
            );
        }
    }

    struct PausedModel {
        formation_ids: std::sync::Mutex<Option<Vec<String>>>,
        response: String,
        entered: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
        released: std::sync::Mutex<bool>,
        wake: std::sync::Condvar,
    }
    impl MemoryModel for PausedModel {
        fn generate(
            &self,
            messages: &Value,
            _: &poem_memory::memos_openai::Overrides,
        ) -> Result<String, String> {
            if messages[0]["content"]
                .as_str()
                .is_some_and(|s| s.starts_with("You are grouping memories into Contexts"))
            {
                return Ok("{\"contexts\": []}".into());
            }
            if let Some(ids) = self.formation_ids.lock().unwrap().take() {
                return Ok(json!([{"motive_id":"m1","description":"An unresolved connection.","memory_ids":ids}]).to_string());
            }
            if let Some(entered) = self.entered.lock().unwrap().take() {
                let _ = entered.send(());
            }
            let mut released = self.released.lock().unwrap();
            while !*released {
                released = self.wake.wait(released).unwrap();
            }
            Ok(self.response.clone())
        }
        fn generate_stream(
            &self,
            _: &Value,
            _: &poem_memory::memos_openai::Overrides,
            _: &mut dyn FnMut(&str) -> bool,
        ) -> Result<(), String> {
            unreachable!()
        }
    }
    #[tokio::test]
    async fn singleflight_rejects_duplicate_and_retains_signals_added_during_run() {
        let (_dir, api, identity) = fixture().await;
        let id = add(&api, &identity, "initial", "LongTermMemory", vec![]).await;
        let runtime = DreamRuntime::default();
        runtime.record_add(&api, &identity, id).await;
        let (entered, receive) = tokio::sync::oneshot::channel();
        let model = Arc::new(PausedModel {
            formation_ids: std::sync::Mutex::new(None),
            response: "[]".into(),
            entered: std::sync::Mutex::new(Some(entered)),
            released: std::sync::Mutex::new(false),
            wake: Default::default(),
        });
        assert!(
            runtime
                .trigger(api.clone(), identity.clone(), Some(model.clone()))
                .await
                .unwrap()
        );
        receive.await.unwrap();
        assert!(
            !DreamRuntime::default()
                .trigger(api.clone(), identity.clone(), None)
                .await
                .unwrap()
        );
        let new = add(&api, &identity, "arrived-later", "LongTermMemory", vec![]).await;
        runtime.record_add(&api, &identity, new.clone()).await;
        *model.released.lock().unwrap() = true;
        model.wake.notify_all();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                if api
                    .sqlite_store()
                    .dream_signal_snapshot(
                        &identity.access(),
                        identity.user_id.as_deref().unwrap(),
                        &identity.cube_id,
                    )
                    .await
                    .unwrap()
                    .iter()
                    .map(|(_, id)| id)
                    .eq([&new])
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("completed run retains the newly added signal");
    }

    #[tokio::test]
    async fn recovered_staged_plan_commits_without_regenerating_or_acknowledging_new_signals() {
        struct RecoveredHook(std::sync::atomic::AtomicUsize);
        impl crate::DreamPersistenceHook for RecoveredHook {
            fn before_persist(&self, _: &str, _: &mut Vec<Value>) -> Result<(), String> {
                panic!("recovery must not rerun before hooks");
            }
            fn after_persist_delivery(
                &self,
                cube: &str,
                task: &str,
                results: &mut Vec<Value>,
            ) -> Result<(), String> {
                assert_eq!(cube, "c");
                assert_ne!(task, "planned-old");
                assert_eq!(results[0]["from_plan"], true);
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            }
        }
        let (dir, api, identity) = fixture().await;
        let id = add(&api, &identity, "planned-source", "LongTermMemory", vec![]).await;
        let user = identity.user_id.as_deref().unwrap();
        let store = api.sqlite_store();
        store
            .record_dream_signal(&identity.access(), user, &identity.cube_id, &id)
            .await
            .unwrap();
        let snapshot = store
            .claim_dream_run(&identity.access(), user, &identity.cube_id, "planned-old")
            .await
            .unwrap()
            .unwrap();
        let source = store
            .get_memories_by_ids_in_cube(&identity.access(), &identity.cube_id, &[id.clone()])
            .await
            .unwrap()
            .remove(0);
        let mut output = source.clone();
        output.id = unique("recovered-output-");
        output.key = "staged-insight".into();
        output.value = "The exact staged model output".into();
        output.metadata["memory_type"] = "InsightMemory".into();
        let plan = poem_db::memos_dream_plan::DreamCommitPlan {
            through_sequence: snapshot[0].0,
            writes: vec![output.clone()],
            sources: vec![source],
            hook_results: Some(vec![json!({"from_plan":true})]),
        };
        store
            .stage_dream_plan(&identity.access(), &identity.cube_id, "planned-old", &plan)
            .await
            .unwrap();
        drop(api);
        let api = MemoryApi::open(dir.path().join("m.sqlite")).await.unwrap();
        api.sqlite_store()
            .record_dream_signal(&identity.access(), user, &identity.cube_id, &id)
            .await
            .unwrap();
        let model = Arc::new(Model {
            ids: vec![id.clone()],
            seen: Default::default(),
            empty: false,
        });
        let hook = Arc::new(RecoveredHook(Default::default()));
        assert!(
            DreamRuntime::default()
                .with_persistence_hook(hook.clone())
                .trigger_replacing(
                    api.clone(),
                    identity.clone(),
                    Some(model.clone()),
                    Some("planned-old")
                )
                .await
                .unwrap()
        );
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while api
                .sqlite_store()
                .current_dream_run(&identity.access(), user, &identity.cube_id)
                .await
                .unwrap()
                .is_some()
                || hook.0.load(std::sync::atomic::Ordering::SeqCst) == 0
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let saved = api
            .sqlite_store()
            .get_memories_by_ids_in_cube(&identity.access(), &identity.cube_id, &[output.id])
            .await
            .unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].value, "The exact staged model output");
        assert!(model.seen.lock().unwrap().is_empty());
        let pending = api
            .sqlite_store()
            .dream_signal_snapshot(&identity.access(), user, &identity.cube_id)
            .await
            .unwrap();
        assert_eq!(pending.len(), 1);
        assert!(pending[0].0 > snapshot[0].0);
    }

    #[tokio::test]
    async fn interrupted_run_recovers_through_http_with_expected_owner_fencing() {
        let (dir, api, identity) = fixture().await;
        let id = add(&api, &identity, "recover-source", "LongTermMemory", vec![]).await;
        let user = identity.user_id.as_deref().unwrap();
        api.sqlite_store()
            .record_dream_signal(&identity.access(), user, &identity.cube_id, &id)
            .await
            .unwrap();
        api.sqlite_store()
            .claim_dream_run(&identity.access(), user, &identity.cube_id, "interrupted")
            .await
            .unwrap()
            .unwrap();
        drop(api);
        let api = MemoryApi::open(dir.path().join("m.sqlite")).await.unwrap();
        let runtime = DreamRuntime::default();
        let scope = [identity.clone()];
        let status = runtime
            .handle(
                &api,
                None,
                true,
                HttpRequest::json(
                    HttpMethod::Post,
                    "/dream/run",
                    json!({"cube_id":identity.cube_id}),
                ),
                &scope,
            )
            .await
            .unwrap();
        assert_eq!(status["running_task_id"], "interrupted");
        let stale = runtime
            .handle(
                &api,
                None,
                true,
                HttpRequest::json(
                    HttpMethod::Post,
                    "/dream/trigger/cube",
                    json!({"cube_id":identity.cube_id,"recover_task_id":"other"}),
                ),
                &scope,
            )
            .await
            .unwrap();
        assert_eq!(stale["accepted"], false);
        assert!(
            runtime
                .handle(
                    &api,
                    None,
                    true,
                    HttpRequest::json(
                        HttpMethod::Post,
                        "/dream/trigger/cube",
                        json!({"cube_id":identity.cube_id,"recover_task_id":42})
                    ),
                    &scope
                )
                .await
                .is_err()
        );
        let accepted = runtime
            .handle(
                &api,
                None,
                true,
                HttpRequest::json(
                    HttpMethod::Post,
                    "/dream/trigger/cube",
                    json!({"cube_id":identity.cube_id,"recover_task_id":"interrupted"}),
                ),
                &scope,
            )
            .await
            .unwrap();
        assert_eq!(accepted["accepted"], true);
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while api
                .sqlite_store()
                .current_dream_run(&identity.access(), user, &identity.cube_id)
                .await
                .unwrap()
                .is_some()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("recovered run finishes");
        assert!(
            api.sqlite_store()
                .dream_signal_snapshot(&identity.access(), user, &identity.cube_id)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            api.sqlite_store()
                .commit_dream_outputs(
                    &identity.access(),
                    &identity.cube_id,
                    Vec::new(),
                    &[],
                    "interrupted",
                    i64::MAX
                )
                .await
                .is_err()
        );
        let status = api
            .sqlite_store()
            .task_status(
                &identity.access(),
                user,
                "interrupted",
                chrono::Utc::now().timestamp(),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(status["status"], "cancelled");
        let replacement = status["superseded_by"].as_str().unwrap();
        assert_eq!(
            api.sqlite_store()
                .task_status(
                    &identity.access(),
                    user,
                    replacement,
                    chrono::Utc::now().timestamp()
                )
                .await
                .unwrap()
                .unwrap()["status"],
            "completed"
        );
    }

    #[tokio::test]
    async fn empty_signal_run_commits_completion_without_a_separate_ack() {
        let (_dir, api, identity) = fixture().await;
        let user = identity.user_id.as_deref().unwrap();
        let store = api.sqlite_store();
        store
            .claim_dream_run(&identity.access(), user, &identity.cube_id, "empty-run")
            .await
            .unwrap()
            .unwrap();
        run_pipeline_with_context(
            &api,
            &identity,
            &[],
            None,
            None,
            &[],
            Some(("empty-run", 0)),
        )
        .await
        .unwrap();
        assert!(
            store
                .current_dream_run(&identity.access(), user, &identity.cube_id)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .task_status(
                    &identity.access(),
                    user,
                    "empty-run",
                    chrono::Utc::now().timestamp()
                )
                .await
                .unwrap()
                .unwrap()["status"],
            "completed"
        );
    }

    #[tokio::test]
    async fn persistent_signals_survive_runtime_restart_and_old_ack_preserves_readded_memory() {
        let (dir, api, identity) = fixture().await;
        let id = add(&api, &identity, "signal", "LongTermMemory", vec![]).await;
        let runtime = DreamRuntime::default();
        runtime.record_add(&api, &identity, id.clone()).await;
        let user = identity.user_id.as_deref().unwrap();
        let snapshot = api
            .sqlite_store()
            .dream_signal_snapshot(&identity.access(), user, &identity.cube_id)
            .await
            .unwrap();
        assert_eq!(snapshot.len(), 1);
        drop(runtime);
        drop(api);
        let api = MemoryApi::open(dir.path().join("m.sqlite")).await.unwrap();
        let restored = DreamRuntime::default();
        assert!(!restored.should_trigger(&api, &identity).await);
        assert_eq!(
            api.sqlite_store()
                .dream_signal_snapshot(&identity.access(), user, &identity.cube_id)
                .await
                .unwrap(),
            snapshot
        );
        restored.record_add(&api, &identity, id.clone()).await;
        api.sqlite_store()
            .acknowledge_dream_signals(&identity.access(), user, &identity.cube_id, snapshot[0].0)
            .await
            .unwrap();
        let remaining = api
            .sqlite_store()
            .dream_signal_snapshot(&identity.access(), user, &identity.cube_id)
            .await
            .unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].1, id);
        assert!(remaining[0].0 > snapshot[0].0);
        let mut foreign = identity.clone();
        foreign.user_id = Some("foreign".into());
        assert!(
            api.sqlite_store()
                .dream_signal_snapshot(&foreign.access(), "foreign", &identity.cube_id)
                .await
                .is_err()
        );
        api.sqlite_store()
            .acknowledge_dream_signals(&identity.access(), user, &identity.cube_id, remaining[0].0)
            .await
            .unwrap();
        assert!(
            api.sqlite_store()
                .dream_signal_snapshot(&identity.access(), user, &identity.cube_id)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn deleted_prompt_sources_prevent_atomic_insight_and_diary_persistence() {
        for deleted_key in ["primary", "unselected", "related"] {
            let (_dir, api, identity) = fixture().await;
            let primary = add(&api, &identity, "primary", "LongTermMemory", vec![1., 0.]).await;
            // Only the first motive prompt sees this pending source: it is not
            // selected by the model and has no embedding for related recall.
            let unselected = add(&api, &identity, "unselected", "LongTermMemory", vec![]).await;
            add(&api, &identity, "related", "UserMemory", vec![1., 0.]).await;
            let (entered, receive) = tokio::sync::oneshot::channel();
            let model = Arc::new(PausedModel {
                formation_ids: std::sync::Mutex::new(Some(vec![primary.clone()])),
                response: json!({"dream_content":"A valid derived insight","hypothetical_question":"What connects these memories?"}).to_string(),
                entered: std::sync::Mutex::new(Some(entered)),
                released: std::sync::Mutex::new(false),
                wake: Default::default(),
            });
            let task = tokio::spawn({
                let api = api.clone();
                let identity = identity.clone();
                let model = model.clone();
                async move { run_pipeline(&api, &identity, &[primary, unselected], Some(model)).await }
            });
            receive.await.unwrap();
            assert!(
                api.delete(crate::DeleteMemoryRequest {
                    identity: identity.clone(),
                    thread_id: "s".into(),
                    key: deleted_key.into(),
                    reason: "deleted while model runs".into()
                })
                .await
                .unwrap()
            );
            *model.released.lock().unwrap() = true;
            model.wake.notify_all();
            assert!(task.await.unwrap().is_err(), "{deleted_key}");
            let records = api.list_cube_memories(&identity).await.unwrap();
            assert!(
                !records.iter().any(|e| matches!(
                    e.metadata["memory_type"].as_str(),
                    Some("InsightMemory" | "DreamDiary")
                )),
                "{deleted_key}"
            );
        }
    }

    struct ContextModel(std::sync::Mutex<Vec<String>>);
    impl MemoryModel for ContextModel {
        fn generate(
            &self,
            messages: &Value,
            _: &poem_memory::memos_openai::Overrides,
        ) -> Result<String, String> {
            let prompt = messages[0]["content"].as_str().unwrap();
            self.0.lock().unwrap().push(prompt.into());
            if prompt.starts_with("You are grouping memories into Contexts") {
                Ok(json!({"contexts":[{"key":"Pipeline design","ids":["m1","m2"],"confidence":0.9}]}).to_string())
            } else if prompt.starts_with("You are maintaining a Context memory") {
                Ok(json!({"key":"Pipeline design","memory":"The user is implementing a guarded Dream pipeline.","confidence":0.8}).to_string())
            } else {
                Ok("[]".into())
            }
        }
        fn generate_stream(
            &self,
            _: &Value,
            _: &poem_memory::memos_openai::Overrides,
            _: &mut dyn FnMut(&str) -> bool,
        ) -> Result<(), String> {
            unreachable!()
        }
    }
    #[tokio::test]
    async fn context_stage_persists_and_updates_context_and_diary_when_insights_are_declined() {
        let (_dir, api, identity) = fixture().await;
        let ids = vec![
            add(&api, &identity, "design", "LongTermMemory", vec![]).await,
            add(&api, &identity, "implementation", "LongTermMemory", vec![]).await,
        ];
        let model = Arc::new(ContextModel(Default::default()));
        run_pipeline(&api, &identity, &ids, Some(model.clone()))
            .await
            .unwrap();
        let first = api.list_cube_memories(&identity).await.unwrap();
        let context = first
            .iter()
            .find(|e| e.metadata["memory_type"] == "Context")
            .unwrap();
        let original_id = context.id.clone();
        let created = context.metadata["created_at"].clone();
        assert_eq!(
            context.value,
            "The user is implementing a guarded Dream pipeline."
        );
        assert_eq!(
            context.metadata["internal_info"]["dream"]["memory_ids"],
            json!(ids)
        );
        let diary = first
            .iter()
            .find(|e| e.metadata["status"] == "context_only")
            .unwrap();
        assert_eq!(diary.metadata["context_events"][0]["action"], "created");
        assert_eq!(diary.metadata["themes"], json!(["context"]));
        assert_eq!(model.0.lock().unwrap().len(), 3);
        run_pipeline(&api, &identity, &ids, Some(model.clone()))
            .await
            .unwrap();
        let updated = api.list_cube_memories(&identity).await.unwrap();
        let contexts = updated
            .iter()
            .filter(|e| e.metadata["memory_type"] == "Context")
            .collect::<Vec<_>>();
        assert_eq!(contexts.len(), 1);
        assert_eq!(contexts[0].id, original_id);
        assert_eq!(contexts[0].metadata["created_at"], created);
        assert!(
            updated
                .iter()
                .any(|e| e.metadata["status"] == "context_only"
                    && e.metadata["context_events"][0]["action"] == "updated")
        );
        assert!(
            !updated
                .iter()
                .any(|e| e.metadata["memory_type"] == "InsightMemory")
        );
        assert!(model.0.lock().unwrap()[4].contains("Existing context:\nKey: Pipeline design\nMemory: The user is implementing a guarded Dream pipeline."));
    }
}
