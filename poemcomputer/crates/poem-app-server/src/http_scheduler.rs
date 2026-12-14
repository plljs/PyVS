//! HTTP views of the configured durable scheduler. Reads never consume work.
use crate::memory_api::{MemoryApi, MemoryApiError, MemoryIdentity};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(crate) fn is_stream_route(path: &str) -> bool {
    path.split('?').next() == Some("/product/scheduler/wait/stream")
}

/// Connection-owned state: dropping the TCP connection drops all polling work.
pub(crate) struct SchedulerStream {
    request: crate::HttpRequest,
    scope: Vec<MemoryIdentity>,
    user: String,
    started: tokio::time::Instant,
    timeout: std::time::Duration,
    pub(crate) interval: std::time::Duration,
    instance_id: String,
}

fn bounded_duration(
    query: &BTreeMap<String, String>,
    key: &str,
    default: f64,
    min: f64,
    max: f64,
) -> Result<std::time::Duration, MemoryApiError> {
    let seconds = query
        .get(key)
        .map(|v| {
            v.parse::<f64>()
                .map_err(|_| invalid(format!("invalid {key}")))
        })
        .transpose()?
        .unwrap_or(default);
    if !seconds.is_finite() || seconds < min || seconds > max {
        return Err(invalid(format!("{key} outside allowed bounds")));
    }
    Ok(std::time::Duration::from_secs_f64(seconds))
}

impl SchedulerStream {
    pub(crate) async fn prepare(
        api: &MemoryApi,
        context: Option<&poem_cli::CliContext>,
        request: crate::HttpRequest,
        scope: &[MemoryIdentity],
    ) -> Result<(Self, Value), MemoryApiError> {
        if request.method != crate::HttpMethod::Get {
            return Err(invalid("scheduler stream requires GET"));
        }
        let mut query = parameters(&request.path)?;
        let timeout = bounded_duration(&query, "timeout_seconds", 120., 0., 3600.)?;
        let interval = bounded_duration(&query, "poll_interval", 0.5, 0.01, 60.)?;
        let user = query
            .get("user_name")
            .filter(|s| !s.is_empty())
            .cloned()
            .ok_or_else(|| invalid("user_name query parameter is required"))?;
        query.insert("timeout_seconds".into(), "0".into());
        // Round-trip only validated percent-encoded parameters into the shared
        // wait handler; it performs the same principal and live ACL checks.
        let encode = |s: &str| {
            s.bytes()
                .map(|b| {
                    if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                        (b as char).to_string()
                    } else {
                        format!("%{b:02X}")
                    }
                })
                .collect::<String>()
        };
        let query = query
            .iter()
            .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        let mut stream = Self {
            request: crate::HttpRequest {
                method: crate::HttpMethod::Post,
                path: format!("/product/scheduler/wait?{query}"),
                body: request.body,
            },
            scope: scope.to_vec(),
            user,
            started: tokio::time::Instant::now(),
            timeout,
            interval,
            instance_id: format!("sqlite:{}", std::process::id()),
        };
        // Validate runtime/auth/ACL and fetch real state before committing SSE headers.
        let event = stream.next(api, context).await?;
        Ok((stream, event))
    }
    pub(crate) async fn next(
        &mut self,
        api: &MemoryApi,
        context: Option<&poem_cli::CliContext>,
    ) -> Result<Value, MemoryApiError> {
        let result = handle(api, context, &self.request, &self.scope).await?;
        let count = result["data"]["running_tasks"]
            .as_u64()
            .ok_or_else(|| MemoryApiError::Database("invalid scheduler wait result".into()))?;
        let elapsed = self.started.elapsed();
        if elapsed >= self.timeout {
            Ok(json!({"user_name":self.user,"active_tasks":count,
                "elapsed_seconds":(elapsed.as_secs_f64()*1000.).round()/1000.,
                "status":"timeout","timed_out":true,"instance_id":self.instance_id}))
        } else {
            Ok(json!({"user_name":self.user,"active_tasks":count,
                "elapsed_seconds":(elapsed.as_secs_f64()*1000.).round()/1000.,
                "status":if count>0 {"running"} else {"idle"},"instance_id":self.instance_id}))
        }
    }
    pub(crate) fn sleep_duration(&self) -> std::time::Duration {
        self.interval
            .min(self.timeout.saturating_sub(self.started.elapsed()))
    }
    pub(crate) fn error(&self, error: MemoryApiError) -> Value {
        json!({"status":"error","detail":"stream_failed","exception":error.to_string(),"user_name":self.user})
    }
}

pub(crate) fn is_route(path: &str) -> bool {
    matches!(
        path.split('?').next().unwrap_or(path),
        "/product/scheduler/allstatus"
            | "/product/scheduler/status"
            | "/product/scheduler/task_queue_status"
            | "/product/scheduler/wait"
    )
}

fn invalid(message: impl Into<String>) -> MemoryApiError {
    MemoryApiError::Validation(message.into())
}

fn decode(text: &str) -> Result<String, MemoryApiError> {
    let mut result = Vec::new();
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let a = bytes.next().and_then(|v| (v as char).to_digit(16));
            let b = bytes.next().and_then(|v| (v as char).to_digit(16));
            result.push(
                (a.ok_or_else(|| invalid("invalid query encoding"))? * 16
                    + b.ok_or_else(|| invalid("invalid query encoding"))?) as u8,
            );
        } else {
            result.push(if byte == b'+' { b' ' } else { byte });
        }
    }
    String::from_utf8(result).map_err(|_| invalid("query must be UTF-8"))
}

pub(crate) fn parameters(path: &str) -> Result<BTreeMap<String, String>, MemoryApiError> {
    let mut result = BTreeMap::new();
    if let Some((_, query)) = path.split_once('?') {
        for pair in query.split('&').filter(|s| !s.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            if result.insert(decode(key)?, decode(value)?).is_some() {
                return Err(invalid("duplicate scheduler parameter"));
            }
        }
    }
    Ok(result)
}

fn summary(snapshot: &Value) -> Value {
    let mut counts = json!({"waiting":0,"in_progress":0,"completed":0,
        "pending":0,"failed":0,"cancelled":0,"total":0});
    for task in snapshot["tasks"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
    {
        if let Some(status) = task["status"].as_str() {
            if let Some(count) = counts.get_mut(status) {
                *count = json!(count.as_u64().unwrap_or(0) + 1);
            }
            counts["total"] = json!(counts["total"].as_u64().unwrap() + 1);
        }
    }
    counts["pending"] = counts["waiting"].clone();
    counts
}

fn active(snapshot: &Value) -> usize {
    if let Some(streams) = snapshot["streams"].as_array() {
        let remaining = streams.iter().fold(0u64, |total, stream| {
            ["pending", "undelivered", "delayed_retries"]
                .into_iter()
                .fold(total, |sum, key| {
                    sum.saturating_add(stream[key].as_u64().unwrap_or(0))
                })
        });
        return usize::try_from(remaining).unwrap_or(usize::MAX);
    }
    let mut ids = std::collections::BTreeSet::new();
    for (id, task) in snapshot["tasks"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.iter())
    {
        if !matches!(
            task["status"].as_str(),
            Some("completed" | "failed" | "cancelled")
        ) {
            ids.insert(id.as_str());
        }
    }
    for task in snapshot["queue"].as_array().into_iter().flatten() {
        if let Some(id) = task["task_id"].as_str() {
            ids.insert(id);
        }
    }
    ids.len()
}

pub(crate) async fn handle(
    api: &MemoryApi,
    context: Option<&poem_cli::CliContext>,
    request: &crate::http_memory_api::HttpRequest,
    scope: &[MemoryIdentity],
) -> Result<Value, MemoryApiError> {
    let context = context.ok_or_else(|| {
        MemoryApiError::Unsupported("scheduler runtime context is not configured".into())
    })?;
    let workspace = poem_cli::memory::memory_workspace_id(&context.workspace_root);
    let query = parameters(&request.path)?;
    let route = request.path.split('?').next().unwrap();
    let expected_method = if route.ends_with("/wait") {
        crate::HttpMethod::Post
    } else {
        crate::HttpMethod::Get
    };
    if request.method != expected_method {
        return Err(invalid("invalid scheduler HTTP method"));
    }
    let mut scopes = scope.to_vec();
    // Body identities are available to framework-neutral callers; the TCP
    // transport supplies principal identities independently of request fields.
    if scopes.is_empty() {
        if let Some(body) = request.body.clone() {
            let mut body = body;
            crate::http_memory_api::normalize_compat_body(&mut body)?;
            if let Some(value) = body.get("identity") {
                scopes.push(
                    serde_json::from_value(value.clone()).map_err(|e| invalid(e.to_string()))?,
                );
            }
        }
    }
    if scopes.is_empty() {
        return Err(MemoryApiError::Forbidden(
            "authenticated scheduler scope is required".into(),
        ));
    }
    let identity = &scopes[0];
    identity.validate()?;
    let user = identity
        .user_id
        .as_deref()
        .ok_or_else(|| MemoryApiError::Forbidden("scheduler requires a user identity".into()))?;
    if identity.workspace_id != workspace
        || scopes.iter().any(|i| {
            i.workspace_id != workspace
                || i.user_id != identity.user_id
                || i.agent_id != identity.agent_id
        })
    {
        return Err(MemoryApiError::Forbidden(
            "scheduler workspace or actor mismatch".into(),
        ));
    }
    for key in ["user_id", "user_name"] {
        if query.get(key).is_some_and(|value| value != user) {
            return Err(MemoryApiError::Forbidden(
                "scheduler user is outside authenticated scope".into(),
            ));
        }
    }
    if route != "/product/scheduler/allstatus"
        && !query.contains_key(if route.ends_with("/wait") {
            "user_name"
        } else {
            "user_id"
        })
    {
        return Err(invalid("scheduler user query parameter is required"));
    }
    let mut cubes = scopes.iter().map(|i| i.cube_id.clone()).collect::<Vec<_>>();
    cubes.sort();
    cubes.dedup();
    if let Some(cube) = query.get("mem_cube_id") {
        if !cubes.contains(cube) {
            return Err(MemoryApiError::Forbidden(
                "scheduler cube is outside authenticated scope".into(),
            ));
        }
        cubes = vec![cube.clone()];
    }
    let snapshot = || async {
        let sqlite = api
            .sqlite_store()
            .scheduler_scope_snapshot(
                &identity.access(),
                user,
                &cubes,
                chrono::Utc::now().timestamp(),
            )
            .await
            .map_err(|error| match &error {
                poem_db::DatabaseError::InvalidInput(message)
                    if message.contains("access denied") =>
                {
                    MemoryApiError::Forbidden(message.clone())
                }
                _ => MemoryApiError::from(error),
            })?;
        let mut execution = context.clone();
        execution.config.insert("userId".into(), user.into());
        execution.agent_worker_name = identity.agent_id.clone();
        let session = poem_protocol::SessionId::new(
            identity
                .session_id
                .as_deref()
                .unwrap_or("http-scheduler-status"),
        )
        .map_err(|error| invalid(error.to_string()))?;
        let selected = cubes.clone();
        let state = tokio::task::spawn_blocking(move || -> Result<Option<Value>, MemoryApiError> {
            // Inspect configuration only: requesting a snapshot does not start
            // a worker or initialize a consumer group.
            let settings = execution.runtime_config.project.legacy_extra.get("memoryScheduler")
                .filter(|value| !value.is_null())
                .map(poem_config::memory_scheduler::MemorySchedulerSettings::parse)
                .transpose().map_err(MemoryApiError::Validation)?;
            let redis = settings.as_ref().and_then(|settings| settings.transport.as_ref())
                .map(|raw| poem_config::memos_scheduler_config::SchedulerConfigFactory::parse(
                    raw, &execution.workspace_root, &std::env::vars().collect()))
                .transpose().map_err(MemoryApiError::Validation)?
                .is_some_and(|config| config.config.use_redis_queue);
            if !redis { return Ok(None); }
            let mut tasks = serde_json::Map::new();
            let mut queue = Vec::new();
            let mut streams = Vec::new();
            for cube in selected {
                let scheduler = poem_cli::memos_scheduler_api::SchedulerApi::for_cube(execution.clone(), session.clone(), cube)
                    .map_err(|error| MemoryApiError::Upstream(error.to_string()))?;
                let snapshot = scheduler.snapshot().map_err(|error| MemoryApiError::Upstream(error.to_string()))?;
                for (id, task) in snapshot["tasks"].as_object().ok_or_else(|| invalid("invalid Redis task snapshot"))? {
                    if tasks.insert(id.clone(), task.clone()).is_some() {
                        return Err(invalid("task ID exists in multiple Cubes; specify mem_cube_id"));
                    }
                }
                queue.extend(snapshot["queue"].as_array().ok_or_else(|| invalid("invalid Redis queue snapshot"))?.iter().cloned());
                streams.extend(snapshot["streams"].as_array().ok_or_else(|| invalid("invalid Redis stream snapshot"))?.iter().cloned());
            }
            Ok(Some(json!({"tasks":tasks,"queue":queue,"streams":streams,"backend":"redis","queue_source":"stream_group_and_retries"})))
        }).await??;
        // Recheck the HTTP database ACL after the remote snapshot as well.
        for cube in &cubes {
            api.sqlite_store()
                .authorize_scheduler_scope(&identity.access(), user, cube)
                .await?;
        }
        Ok::<Value, MemoryApiError>(state.unwrap_or(sqlite))
    };
    let mut state = snapshot().await?;
    match route {
        "/product/scheduler/status" => {
            let mut items = Vec::new();
            if let Some(id) = query.get("task_id") {
                let tasks = state["tasks"].as_object().unwrap();
                let related = tasks
                    .values()
                    .filter(|t| t["business_task_id"].as_str() == Some(id))
                    .collect::<Vec<_>>();
                let status = if !related.is_empty() {
                    if related.iter().any(|t| t["status"] == "failed") {
                        "failed"
                    } else if related
                        .iter()
                        .any(|t| matches!(t["status"].as_str(), Some("waiting" | "in_progress")))
                    {
                        "in_progress"
                    } else if related.iter().all(|t| t["status"] == "completed") {
                        "completed"
                    } else if related
                        .iter()
                        .all(|t| matches!(t["status"].as_str(), Some("completed" | "cancelled")))
                    {
                        "cancelled"
                    } else {
                        "unknown"
                    }
                } else if let Some(task) = tasks.get(id) {
                    task["status"]
                        .as_str()
                        .ok_or_else(|| invalid("invalid persisted task status"))?
                } else {
                    return Ok(
                        json!({"code":404,"message":format!("Task {id} not found for user {user}"),"data":null}),
                    );
                };
                items.push(json!({"task_id":id,"status":status}));
            } else {
                for (id, task) in state["tasks"].as_object().unwrap() {
                    items.push(json!({"task_id":id,"status":task["status"]}));
                }
            }
            Ok(json!({"code":200,"message":"Memory get status successfully","data":items}))
        }
        "/product/scheduler/allstatus" => {
            let all = summary(&state);
            let mut scheduler = all.clone();
            let queue = state["queue"].as_array().unwrap();
            let running = queue.iter().filter(|t| t["in_progress"] == true).count();
            scheduler["waiting"] = json!(queue.len() - running);
            scheduler["in_progress"] = json!(running);
            scheduler["pending"] = json!(running);
            // Failed tasks with scheduled retries can appear in both tracker
            // and queue. Count their identities once in the overall total.
            let mut ids = state["tasks"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>();
            ids.extend(
                queue
                    .iter()
                    .filter_map(|task| task["task_id"].as_str())
                    .map(str::to_owned),
            );
            scheduler["total"] = json!(ids.len());
            if let Some(streams) = state["streams"].as_array() {
                let sum = |key: &str| {
                    streams
                        .iter()
                        .filter_map(|stream| stream[key].as_u64())
                        .sum::<u64>()
                };
                let pending = sum("pending");
                let waiting = sum("undelivered");
                let retries = sum("delayed_retries");
                scheduler["pending"] = json!(pending);
                scheduler["in_progress"] = json!(pending);
                scheduler["waiting"] = json!(waiting);
                scheduler["delayed_retries"] = json!(retries);
                scheduler["due_retries"] = json!(sum("due_retries"));
                scheduler["remaining"] = json!(pending + waiting + retries);
            }
            Ok(
                json!({"code":200,"message":"Scheduler status summary retrieved successfully","data":{"scheduler_summary":scheduler,"all_tasks_summary":all}}),
            )
        }
        "/product/scheduler/task_queue_status" => {
            let mut groups = BTreeMap::<String, (usize, usize)>::new();
            if let Some(streams) = state["streams"].as_array() {
                for stream in streams {
                    let key = stream["stream_key"]
                        .as_str()
                        .ok_or_else(|| invalid("Redis stream key missing"))?;
                    let pending = stream["pending"]
                        .as_u64()
                        .ok_or_else(|| invalid("Redis pending count missing"))?;
                    let unread = stream["undelivered"]
                        .as_u64()
                        .ok_or_else(|| invalid("Redis unread count missing"))?;
                    let delayed = stream["delayed_retries"]
                        .as_u64()
                        .ok_or_else(|| invalid("Redis retry count missing"))?;
                    let remaining = pending
                        .checked_add(unread)
                        .and_then(|n| n.checked_add(delayed))
                        .ok_or_else(|| invalid("Redis queue count overflow"))?;
                    groups.insert(
                        key.into(),
                        (
                            usize::try_from(pending)
                                .map_err(|_| invalid("pending count overflow"))?,
                            usize::try_from(remaining)
                                .map_err(|_| invalid("remaining count overflow"))?,
                        ),
                    );
                }
            } else {
                for task in state["queue"].as_array().unwrap() {
                    let key = if let Some(stream) = task["stream_key"].as_str() {
                        stream.to_owned()
                    } else {
                        format!(
                            "scheduler:sqlite:{}:{}:{}",
                            user,
                            task["cube_id"].as_str().unwrap_or(""),
                            task["payload"]["label"].as_str().unwrap_or("")
                        )
                    };
                    let counts = groups.entry(key).or_default();
                    counts.1 += 1;
                    if task["in_progress"] == true {
                        counts.0 += 1;
                    }
                }
            }
            let keys = groups.keys().cloned().collect::<Vec<_>>();
            let pending = groups.values().map(|v| v.0).sum::<usize>();
            let remaining = groups.values().map(|v| v.1).sum::<usize>();
            Ok(
                json!({"code":200,"message":"Scheduler task queue status retrieved successfully","data":{
                "user_id":user,"user_name":null,"mem_cube_id":if cubes.len()==1 {Some(&cubes[0])}else{None},
                "stream_keys":keys,"users_count":usize::from(!groups.is_empty()),
                "pending_tasks_count":pending,"remaining_tasks_count":remaining,
                "pending_tasks_detail":groups.iter().map(|(k,v)| format!("{k}:{}",v.0)).collect::<Vec<_>>(),
                "remaining_tasks_detail":groups.iter().map(|(k,v)| format!("{k}:{}",v.1)).collect::<Vec<_>>()}}),
            )
        }
        "/product/scheduler/wait" => {
            let duration = |key: &str,
                            default: f64,
                            min: f64,
                            max: f64|
             -> Result<std::time::Duration, MemoryApiError> {
                let seconds = query
                    .get(key)
                    .map(|v| {
                        v.parse::<f64>()
                            .map_err(|_| invalid(format!("invalid {key}")))
                    })
                    .transpose()?
                    .unwrap_or(default);
                if !seconds.is_finite() || seconds < min || seconds > max {
                    return Err(invalid(format!("{key} outside allowed bounds")));
                }
                Ok(std::time::Duration::from_secs_f64(seconds))
            };
            let timeout = duration("timeout_seconds", 120., 0., 3600.)?;
            let poll = duration("poll_interval", 0.5, 0.01, 60.)?;
            let start = tokio::time::Instant::now();
            loop {
                let running = active(&state);
                let elapsed = start.elapsed();
                if running == 0 || elapsed >= timeout {
                    return Ok(
                        json!({"message":if running==0 {"idle"} else {"timeout"},"data":{
                        "running_tasks":running,"waited_seconds":(elapsed.as_secs_f64()*1000.).round()/1000.,
                        "timed_out":running!=0,"user_name":user}}),
                    );
                }
                tokio::time::sleep(poll.min(timeout.saturating_sub(elapsed))).await;
                state = snapshot().await?;
            }
        }
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CreateCubeRequest, HttpMethod, HttpRequest, MemOsHttpAdapter};

    #[tokio::test]
    async fn scheduler_snapshot_and_wait_recheck_revoked_cube_access() {
        let dir = tempfile::tempdir().unwrap();
        let context = crate::memos_generation::context_for_workspace(dir.path()).unwrap();
        let api = MemoryApi::open(dir.path().join("memory.sqlite"))
            .await
            .unwrap();
        let root = MemoryIdentity {
            workspace_id: poem_cli::memory::memory_workspace_id(dir.path()),
            cube_id: "cube".into(),
            user_id: Some("root".into()),
            agent_id: None,
            session_id: None,
        };
        api.create_cube(CreateCubeRequest {
            identity: root.clone(),
            name: None,
            path: None,
        })
        .await
        .unwrap();
        let store = api.sqlite_store();
        store
            .create_memos_user(
                &root.access(),
                "alice",
                "Alice",
                poem_db::memos_users::UserRole::User,
            )
            .await
            .unwrap();
        store
            .grant_memos_cube(&root.access(), "cube", "alice")
            .await
            .unwrap();
        let mut alice = root.clone();
        alice.user_id = Some("alice".into());
        store
            .enqueue_scheduler_task(
                &alice.access(),
                &json!({"user_id":"alice","mem_cube_id":"cube",
            "item_id":"alice-task","label":"add","content":"work"}),
            )
            .await
            .unwrap();
        let revoke_store = store.clone();
        let revoke_access = root.access();
        let revoke = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            revoke_store
                .revoke_memos_cube(&revoke_access, "cube", "alice")
                .await
                .unwrap();
        });
        let adapter = MemOsHttpAdapter::new(api).with_cube_context(context);
        let wait = adapter
            .handle_with_scope(
                HttpRequest::empty(
                    HttpMethod::Post,
                    "/product/scheduler/wait?user_name=alice&timeout_seconds=2&poll_interval=0.01",
                ),
                &[alice.clone()],
            )
            .await;
        revoke.await.unwrap();
        assert_eq!(wait.status, 403, "{}", wait.body);
        assert!(
            store
                .scheduler_scope_snapshot(
                    &alice.access(),
                    "alice",
                    &["cube".into()],
                    chrono::Utc::now().timestamp()
                )
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn durable_status_queue_wait_and_business_tasks_use_authorized_live_rows() {
        let dir = tempfile::tempdir().unwrap();
        let context = crate::memos_generation::context_for_workspace(dir.path()).unwrap();
        let api = MemoryApi::open(dir.path().join("memory.sqlite"))
            .await
            .unwrap();
        let identity = MemoryIdentity {
            workspace_id: poem_cli::memory::memory_workspace_id(dir.path()),
            cube_id: "cube".into(),
            user_id: Some("root".into()),
            agent_id: None,
            session_id: Some("test".into()),
        };
        api.create_cube(CreateCubeRequest {
            identity: identity.clone(),
            name: None,
            path: None,
        })
        .await
        .unwrap();
        let access = identity.access();
        let store = api.sqlite_store();
        for (id, cube) in [("one", "cube"), ("two", "cube"), ("hidden", "secret")] {
            if cube == "secret" {
                store
                    .create_memos_cube(&access, cube, cube, None)
                    .await
                    .unwrap();
            }
            store
                .enqueue_scheduler_task(
                    &access,
                    &json!({"user_id":"root","mem_cube_id":cube,
                "item_id":id,"label":"add","content":"work","task_id":"business"}),
                )
                .await
                .unwrap();
        }
        let adapter = MemOsHttpAdapter::new(api.clone()).with_cube_context(context);
        let call = |method, path: &str| {
            let adapter = adapter.clone();
            let scope = vec![identity.clone()];
            let path = path.to_owned();
            async move {
                adapter
                    .handle_with_scope(HttpRequest::empty(method, path), &scope)
                    .await
            }
        };
        let status = call(HttpMethod::Get, "/product/scheduler/status?user_id=root").await;
        assert_eq!(status.status, 200, "{}", status.body);
        assert_eq!(status.body["data"].as_array().unwrap().len(), 2);
        assert!(!status.body.to_string().contains("hidden"));
        let missing = call(
            HttpMethod::Get,
            "/product/scheduler/status?user_id=root&task_id=missing",
        )
        .await;
        assert_eq!(missing.status, 404);
        let business = call(
            HttpMethod::Get,
            "/product/scheduler/status?user_id=root&task_id=business",
        )
        .await;
        assert_eq!(business.body["data"][0]["status"], "in_progress");
        let timeout = call(
            HttpMethod::Post,
            "/product/scheduler/wait?user_name=root&timeout_seconds=0",
        )
        .await;
        assert_eq!(timeout.body["data"]["timed_out"], true);
        assert_eq!(timeout.body["data"]["running_tasks"], 2);
        let now = chrono::Utc::now().timestamp();
        let claimed = store
            .claim_scheduler_tasks(&access, "root", "cube", "worker", now, 60, 1)
            .await
            .unwrap();
        let queue = call(
            HttpMethod::Get,
            "/product/scheduler/task_queue_status?user_id=root",
        )
        .await;
        assert_eq!(queue.body["data"]["pending_tasks_count"], 1);
        assert_eq!(queue.body["data"]["remaining_tasks_count"], 2);
        let summary = call(HttpMethod::Get, "/product/scheduler/allstatus").await;
        assert_eq!(summary.body["data"]["scheduler_summary"]["in_progress"], 1);
        assert_eq!(summary.body["data"]["scheduler_summary"]["waiting"], 1);
        let denied = call(HttpMethod::Get, "/product/scheduler/status?user_id=other").await;
        assert_eq!(denied.status, 403);
        let denied = call(
            HttpMethod::Get,
            "/product/scheduler/status?user_id=root&mem_cube_id=secret",
        )
        .await;
        assert_eq!(denied.status, 403);
        let invalid = call(
            HttpMethod::Post,
            "/product/scheduler/wait?user_name=root&poll_interval=0",
        )
        .await;
        assert_eq!(invalid.status, 422);
        let invalid = call(
            HttpMethod::Get,
            "/product/scheduler/status?user_id=root&user_id=root",
        )
        .await;
        assert_eq!(invalid.status, 422);
        let id = claimed[0]["item_id"].as_str().unwrap();
        store
            .acknowledge_scheduler_task(&access, "root", "cube", id, "worker", now)
            .await
            .unwrap();
        store
            .claim_scheduler_tasks(&access, "root", "cube", "worker2", now, 60, 1)
            .await
            .unwrap();
        let other = if id == "one" { "two" } else { "one" };
        let finish_store = store.clone();
        let finish_access = access.clone();
        let finish = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            finish_store
                .acknowledge_scheduler_task(
                    &finish_access,
                    "root",
                    "cube",
                    other,
                    "worker2",
                    chrono::Utc::now().timestamp(),
                )
                .await
                .unwrap();
        });
        let idle = call(
            HttpMethod::Post,
            "/product/scheduler/wait?user_name=root&timeout_seconds=2&poll_interval=0.01",
        )
        .await;
        finish.await.unwrap();
        assert_eq!(idle.body["message"], "idle", "{}", idle.body);
        assert_eq!(idle.body["data"]["timed_out"], false);
        assert_eq!(idle.body["data"]["running_tasks"], 0);
    }
}
