//! Minimal HTTP/JSON compatibility adapter for the MemOS product API.
//!
//! This module deliberately does not depend on an HTTP framework. An actual
//! HTTP server can translate its framework types to these request/response
//! types. Optional authentication and rate limiting are implemented by the TCP transport.

use crate::memory_agent_api::{AgentRequest, ChatRequest as MemoryChatRequest, MemOsAgentAdapter};
use crate::memory_api::{
    AddMemoryRequest, CreateCubeRequest, DeleteMemoryRequest, ExportMemoryRequest, FeedbackRequest,
    ImportMemoryRequest, MemoryApi, MemoryApiError, SearchMemoryRequest, UpdateMemoryRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const AUTH_SUPPORTED: bool = true;
pub const RATE_LIMIT_SUPPORTED: bool = true;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRoute {
    pub method: HttpMethod,
    pub path: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub path: String,
    pub body: Option<Value>,
}

impl HttpRequest {
    pub fn json(method: HttpMethod, path: impl Into<String>, body: Value) -> Self {
        Self {
            method,
            path: path.into(),
            body: Some(body),
        }
    }
    pub fn empty(method: HttpMethod, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            body: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Value,
}

impl HttpResponse {
    fn json(status: u16, body: impl Serialize) -> Self {
        Self {
            status,
            body: serde_json::to_value(body).expect("JSON response values are serializable"),
        }
    }
}

#[derive(Clone)]
pub struct MemOsHttpAdapter {
    api: MemoryApi,
    agent: MemOsAgentAdapter,
    suggestion_model: Option<std::sync::Arc<dyn crate::memos_generation::MemoryModel>>,
    cube_context: Option<poem_cli::CliContext>,
    dream: crate::http_dream::DreamRuntime,
    dream_enabled: bool,
}

impl MemOsHttpAdapter {
    /// The HTTP server owns this handle so shutdown/cancellation also stops and
    /// joins the scheduler. Request bodies never select the background actor.
    pub(crate) fn start_scheduler_worker(
        &self,
        principal: Option<&crate::http_server::HttpPrincipal>,
    ) -> Result<Option<poem_cli::memos_scheduler_runtime::DurableSchedulerWorker>, MemoryApiError>
    {
        let Some(mut context) = self
            .cube_context
            .clone()
            .filter(|context| context.allow_write)
        else {
            return Ok(None);
        };
        if poem_cli::memory::memory_mode(&context)
            .map_err(|error| MemoryApiError::Validation(error.to_string()))?
            != "memos"
        {
            return Ok(None);
        }
        let Some(raw) = context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryScheduler")
            .filter(|value| !value.is_null())
        else {
            return Ok(None);
        };
        let settings = poem_config::memory_scheduler::MemorySchedulerSettings::parse(raw)
            .map_err(MemoryApiError::Validation)?;
        if !settings.enabled {
            return Ok(None);
        }
        let allowed_cubes = if let Some(principal) = principal {
            if principal.workspace_id
                != poem_cli::memory::memory_workspace_id(&context.workspace_root)
            {
                return Err(MemoryApiError::Forbidden(
                    "scheduler principal workspace mismatch".into(),
                ));
            }
            let Some(user) = &principal.user_id else {
                return Ok(None);
            };
            context.config.insert("userId".into(), user.clone());
            context.agent_worker_name = principal.agent_id.clone();
            Some(principal.cube_ids.clone())
        } else {
            None
        };
        let session =
            poem_protocol::SessionId::new(format!("http-scheduler-{}", uuid::Uuid::new_v4()))
                .map_err(|error| MemoryApiError::Validation(error.to_string()))?;
        poem_cli::memos_scheduler_runtime::DurableSchedulerWorker::start_scoped(
            session, 30, 100, std::time::Duration::from_millis(500),
            move || Ok(context.clone()),
            |result| match result {
                Err(error) => tracing::warn!(%error, "HTTP memory scheduler pass deferred"),
                Ok(outcomes) => for outcome in outcomes {
                    if let Some(error) = outcome.error {
                        tracing::warn!(%error, label = %outcome.label, "HTTP memory scheduler task deferred");
                    }
                },
            }, allowed_cubes,
        ).map(Some).map_err(|error| MemoryApiError::Upstream(error.to_string()))
    }
    pub(crate) async fn recover_skill_publications(
        &self,
        principal: Option<&crate::http_server::HttpPrincipal>,
    ) -> Result<usize, MemoryApiError> {
        let Some(context) = self.cube_context.as_ref().filter(|c| c.allow_write) else {
            return Ok(0);
        };
        let mut discovery = poem_db::MemoryAccessContext::system();
        if let Some(principal) = principal {
            if principal.user_id.is_none() {
                return Ok(0);
            }
            discovery.workspace_id = principal.workspace_id.clone();
            discovery.user_id = principal.user_id.clone();
            discovery.allow_cross_workspace = false;
        }
        let store = self.api.sqlite_store();
        let cutoff = chrono::Utc::now()
            .timestamp()
            .saturating_sub(poem_cli::memos_skill_files::PUBLICATION_RECOVERY_GRACE_SECONDS);
        let scopes = store
            .stale_skill_publication_scopes(
                &discovery,
                principal.map(|p| p.cube_ids.as_slice()),
                cutoff,
            )
            .await?;
        let mut completed = 0;
        for (workspace_id, user_id, cube_id) in scopes {
            if workspace_id != poem_cli::memory::memory_workspace_id(&context.workspace_root) {
                continue;
            }
            let identity = crate::MemoryIdentity {
                workspace_id,
                user_id: Some(user_id),
                cube_id,
                agent_id: None,
                session_id: None,
            };
            if identity.validate().is_err() {
                continue;
            }
            match poem_cli::memos_skill_files::recover_publications_for_context(
                &store,
                context.clone(),
                identity.access(),
                identity.cube_id.clone(),
                cutoff,
            )
            .await
            {
                Ok(count) => completed += count,
                Err(error) => {
                    tracing::warn!(%error,"Skill publication background recovery deferred")
                }
            }
        }
        Ok(completed)
    }
    pub(crate) async fn recover_dream_runs(
        &self,
        principal: Option<&crate::http_server::HttpPrincipal>,
    ) -> Result<usize, MemoryApiError> {
        if !self.dream_enabled {
            return Ok(0);
        }
        let mut access = poem_db::MemoryAccessContext::system();
        if let Some(principal) = principal {
            if principal.user_id.is_none() {
                return Ok(0);
            }
            access.workspace_id = principal.workspace_id.clone();
            access.user_id = principal.user_id.clone();
            access.allow_cross_workspace = false;
        }
        let runs = self
            .api
            .sqlite_store()
            .expired_dream_runs(
                &access,
                principal.map(|p| p.cube_ids.as_slice()),
                chrono::Utc::now().timestamp(),
            )
            .await?;
        let mut recovered = 0;
        for (workspace_id, user_id, cube_id, task, saved_access) in runs {
            let saved = saved_access
                .map(|value| serde_json::from_str::<poem_db::MemoryAccessContext>(&value))
                .transpose();
            let saved = match saved {
                Ok(saved) => saved,
                Err(error) => {
                    tracing::warn!(%error,"Dream recovery skipped corrupt identity");
                    continue;
                }
            };
            // Ownership columns define scope; saved data supplies only session/agent.
            let identity = crate::MemoryIdentity {
                workspace_id,
                user_id: Some(user_id),
                cube_id,
                agent_id: saved.as_ref().and_then(|a| a.agent_id.clone()),
                session_id: saved.and_then(|a| a.session_id),
            };
            if let Err(error) = identity.validate() {
                tracing::warn!(%error,"Dream recovery skipped invalid identity");
                continue;
            }
            match self
                .dream
                .recover_expired(
                    self.api.clone(),
                    identity,
                    self.suggestion_model.clone(),
                    &task,
                )
                .await
            {
                Ok(true) => recovered += 1,
                Ok(false) => {}
                Err(error) => tracing::warn!(%error, "Dream automatic recovery deferred"),
            }
        }
        Ok(recovered)
    }
    pub(crate) async fn maintain_dream_hooks(
        &self,
        principal: Option<&crate::http_server::HttpPrincipal>,
    ) -> Result<usize, MemoryApiError> {
        if !self.dream.has_hooks() {
            return Ok(0);
        }
        let mut access = poem_db::MemoryAccessContext::system();
        if let Some(principal) = principal {
            // Agent-only principals have no user-owned Dream delivery scope.
            if principal.user_id.is_none() {
                return Ok(0);
            }
            access.workspace_id = principal.workspace_id.clone();
            access.user_id = principal.user_id.clone();
            access.allow_cross_workspace = false;
        }
        let scopes = self
            .api
            .sqlite_store()
            .pending_dream_hook_scopes(
                &access,
                principal.map(|p| p.cube_ids.as_slice()),
                chrono::Utc::now().timestamp(),
            )
            .await?;
        let mut completed = 0;
        for (workspace_id, user_id, cube_id) in scopes {
            let identity = crate::MemoryIdentity {
                workspace_id,
                user_id: Some(user_id),
                cube_id,
                agent_id: None,
                session_id: None,
            };
            if let Err(error) = identity.validate() {
                tracing::warn!(%error,"Dream hook maintenance skipped invalid identity");
                continue;
            }
            match self.dream.retry_hooks(&self.api, &identity).await {
                Ok(count) => completed += count,
                Err(error) => {
                    tracing::warn!(%error, cube_id=%identity.cube_id, "Dream hook maintenance deferred scope")
                }
            }
        }
        Ok(completed)
    }
    pub(crate) fn skill_download_bindings(&self) -> Option<(MemoryApi, poem_cli::CliContext)> {
        self.cube_context
            .clone()
            .map(|context| (self.api.clone(), context))
    }
    /// Enable the local upstream Dream stages explicitly. Remote graph
    /// persistence and distributed plugin execution require other bindings.
    pub fn with_dream_enabled(mut self, enabled: bool) -> Self {
        self.dream_enabled = enabled;
        self.configure_dream_bindings();
        self
    }
    pub fn with_dream_persistence_hook(
        mut self,
        hook: std::sync::Arc<dyn crate::DreamPersistenceHook>,
    ) -> Self {
        self.dream = self.dream.with_persistence_hook(hook);
        self.configure_dream_bindings();
        self
    }
    fn configure_dream_bindings(&mut self) {
        self.agent = self
            .agent
            .clone()
            .with_dream_runtime(if self.dream_enabled {
                Some(self.dream.clone())
            } else {
                None
            });
        let recall = if self.dream_enabled {
            self.cube_context.clone().map(|context| {
                std::sync::Arc::new(crate::http_dream_search::ConfiguredContextRecall {
                    context,
                    top_k: 2,
                }) as std::sync::Arc<dyn crate::http_dream_search::ContextRecall>
            })
        } else {
            None
        };
        self.api = self.api.clone().with_context_recall(recall);
    }
    pub(crate) async fn handle_dream_with_scope(
        &self,
        request: HttpRequest,
        scope: &[crate::MemoryIdentity],
    ) -> HttpResponse {
        match self
            .dream
            .handle(
                &self.api,
                self.suggestion_model.clone(),
                self.dream_enabled,
                request,
                scope,
            )
            .await
        {
            Ok(body) => HttpResponse::json(200, body),
            Err(error) => error_response(error),
        }
    }
    pub(crate) async fn prepare_scheduler_stream(
        &self,
        request: HttpRequest,
        scope: &[crate::memory_api::MemoryIdentity],
    ) -> Result<(crate::http_scheduler::SchedulerStream, Value), MemoryApiError> {
        crate::http_scheduler::SchedulerStream::prepare(
            &self.api,
            self.cube_context.as_ref(),
            request,
            scope,
        )
        .await
    }
    pub(crate) async fn poll_scheduler_stream(
        &self,
        stream: &mut crate::http_scheduler::SchedulerStream,
    ) -> Result<Value, MemoryApiError> {
        stream.next(&self.api, self.cube_context.as_ref()).await
    }
    pub(crate) fn is_id_lookup(method: HttpMethod, path: &str) -> bool {
        (path == "/product/get_memory_by_ids" && method == HttpMethod::Post)
            || (method == HttpMethod::Get
                && path
                    .strip_prefix("/product/get_memory/")
                    .is_some_and(|id| !id.is_empty() && !id.contains('/')))
    }

    /// Authenticated scope comes from the transport, never from the ID array.
    pub async fn handle_with_scope(
        &self,
        request: HttpRequest,
        scope: &[crate::memory_api::MemoryIdentity],
    ) -> HttpResponse {
        if crate::http_dream::is_route(&request.path) {
            return self.handle_dream_with_scope(request, scope).await;
        }
        if crate::http_scheduler::is_route(&request.path) {
            return self.scheduler_response(request, scope).await;
        }
        if !Self::is_id_lookup(request.method, &request.path) {
            return self.handle(request).await;
        }
        self.lookup_ids(request, scope).await
    }

    async fn scheduler_response(
        &self,
        request: HttpRequest,
        scope: &[crate::memory_api::MemoryIdentity],
    ) -> HttpResponse {
        let route = request.path.split('?').next().unwrap();
        if !Self::routes()
            .iter()
            .any(|r| r.path == route && r.method == request.method)
        {
            return HttpResponse::json(
                405,
                json!({"code":405,"message":"method not allowed","data":null}),
            );
        }
        match crate::http_scheduler::handle(&self.api, self.cube_context.as_ref(), &request, scope)
            .await
        {
            Ok(body) => HttpResponse::json(
                body.get("code").and_then(Value::as_u64).unwrap_or(200) as u16,
                body,
            ),
            Err(error) => error_response(error),
        }
    }

    async fn lookup_ids(
        &self,
        request: HttpRequest,
        scope: &[crate::memory_api::MemoryIdentity],
    ) -> HttpResponse {
        let batch = request.path == "/product/get_memory_by_ids";
        let mut scopes = scope.to_vec();
        let mut body = request.body;
        if body.as_ref().is_some_and(Value::is_object) {
            let mut canonical = body.clone().unwrap();
            if let Err(error) = normalize_compat_body(&mut canonical) {
                return error_response(error);
            }
            let Some(identity) = canonical.get("identity").and_then(|v| {
                serde_json::from_value::<crate::memory_api::MemoryIdentity>(v.clone()).ok()
            }) else {
                return error_response(invalid_json("lookup identity is required"));
            };
            if !scope.is_empty()
                && !scope.iter().any(|s| {
                    s.workspace_id == identity.workspace_id
                        && s.cube_id == identity.cube_id
                        && s.user_id == identity.user_id
                        && s.agent_id == identity.agent_id
                })
            {
                return HttpResponse::json(
                    403,
                    json!({"code":403,"message":"identity is outside the authenticated scope","data":null}),
                );
            }
            scopes = vec![identity];
            body = canonical.get("memory_ids").cloned();
        }
        if scopes.is_empty() {
            return HttpResponse::json(
                403,
                json!({"code":403,"message":"authenticated lookup scope is required","data":null}),
            );
        }
        let ids: Vec<String> = if batch {
            match body.and_then(|v| serde_json::from_value::<Vec<String>>(v).ok()) {
                Some(ids) => ids,
                None => {
                    return error_response(invalid_json("memory_ids must be an array of strings"));
                }
            }
        } else {
            match decode_path_id(request.path.strip_prefix("/product/get_memory/").unwrap()) {
                Ok(id) => vec![id],
                Err(error) => return error_response(error),
            }
        };
        if ids.len() > 10000
            || ids
                .iter()
                .any(|id| id.is_empty() || id.chars().any(char::is_control))
        {
            return error_response(invalid_json("invalid memory IDs"));
        }
        let mut memories = std::collections::HashMap::new();
        for identity in scopes {
            let entries = match self.api.get_cube_memories_by_ids(&identity, &ids).await {
                Ok(entries) => entries,
                Err(error) => return error_response(error),
            };
            for entry in entries {
                memories.insert(
                    entry.id.clone(),
                    json!({"id":entry.id,"memory":entry.value,"metadata":entry.metadata}),
                );
            }
        }
        if batch {
            let mut seen = std::collections::HashSet::new();
            let items = ids
                .iter()
                .filter(|id| seen.insert(id.as_str()))
                .filter_map(|id| memories.remove(id))
                .collect::<Vec<_>>();
            HttpResponse::json(
                200,
                json!({"code":200,"message":"Memories retrieved successfully","data":{"memories":items}}),
            )
        } else {
            let data = memories.remove(&ids[0]);
            let message = if data.is_some() {
                "Memory retrieved successfully".into()
            } else {
                format!("Memory with ID {} not found", ids[0])
            };
            HttpResponse::json(200, json!({"code":200,"message":message,"data":data}))
        }
    }
    pub fn with_model(
        mut self,
        model: std::sync::Arc<dyn crate::memos_generation::MemoryModel>,
    ) -> Self {
        self.agent = self.agent.with_model(model.clone());
        self.suggestion_model = Some(model);
        self
    }

    pub fn with_extractor(
        mut self,
        extractor: std::sync::Arc<dyn crate::memos_generation::MemoryExtractor>,
    ) -> Self {
        self.agent = self.agent.with_extractor(extractor);
        self
    }

    pub fn with_retriever(
        mut self,
        retriever: std::sync::Arc<dyn crate::memos_retrieval::MemoryRetriever>,
    ) -> Self {
        self.api = self.api.with_retriever(retriever.clone());
        self.agent = self.agent.with_retriever(retriever);
        self
    }

    pub async fn prepare_stream(
        &self,
        body: Option<Value>,
    ) -> Result<crate::memory_agent_api::PreparedChat, MemoryApiError> {
        let request = serde_json::from_value::<MemoryChatRequest>(parse_body(body)?)
            .map_err(|e| invalid_json(e.to_string()))?;
        self.agent.prepare_chat(&request).await.map_err(agent_error)
    }

    pub(crate) async fn revalidate_stream(
        &self,
        prepared: &crate::memory_agent_api::PreparedChat,
    ) -> Result<(), MemoryApiError> {
        self.agent
            .revalidate_prepared_chat(prepared)
            .await
            .map_err(agent_error)
    }
    pub async fn finish_stream(
        &self,
        prepared: crate::memory_agent_api::PreparedChat,
        text: String,
    ) -> Result<Value, MemoryApiError> {
        self.agent
            .finish_chat(prepared, text)
            .await
            .map_err(agent_error)
            .map(|r| serde_json::to_value(r).expect("response serializes"))
    }
    pub fn new(api: MemoryApi) -> Self {
        Self {
            agent: MemOsAgentAdapter::new(api.sqlite_store()),
            suggestion_model: None,
            dream: Default::default(),
            dream_enabled: false,
            cube_context: None,
            api,
        }
    }

    pub fn with_cube_context(mut self, context: poem_cli::CliContext) -> Self {
        self.dream = self.dream.with_context(context.clone());
        self.dream_enabled = context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryDream")
            .and_then(|v| v.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.cube_context = Some(context);
        self.configure_dream_bindings();
        self
    }
    pub fn routes() -> &'static [HttpRoute] {
        &[
            HttpRoute {
                method: HttpMethod::Post,
                path: "/memory/agent/deepsearch",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/dream/diary",
            },
            HttpRoute {
                method: HttpMethod::Get,
                path: "/dream/diary/health",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/dream/trigger/cube",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/dream/run",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/dream/hooks/drain",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/cube/execute",
            },
            HttpRoute {
                method: HttpMethod::Get,
                path: "/health",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/create_cube",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/register_cube",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/create_cube",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/add",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/add",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/search",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/search",
            },
            HttpRoute {
                method: HttpMethod::Put,
                path: "/product/update",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/delete",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/delete_memory",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/feedback",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/feedback",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/get_all",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/get_memory",
            },
            HttpRoute {
                method: HttpMethod::Get,
                path: "/product/get_memory/{memory_id}",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/get_memory_by_ids",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/get_user_names_by_memory_ids",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/exist_mem_cube_id",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/delete_memory_by_record_id",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/recover_memory_by_record_id",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/get_memory_dashboard",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/get_all",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/export",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/export",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/import",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/import",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/chat",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/chat/complete",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/chat/complete",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/chat/stream",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/chat/stream/playground",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/chat/stream/business_user",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/suggestions",
            },
            HttpRoute {
                method: HttpMethod::Get,
                path: "/product/scheduler/allstatus",
            },
            HttpRoute {
                method: HttpMethod::Get,
                path: "/product/scheduler/status",
            },
            HttpRoute {
                method: HttpMethod::Get,
                path: "/product/scheduler/task_queue_status",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/scheduler/wait",
            },
            HttpRoute {
                method: HttpMethod::Get,
                path: "/product/scheduler/wait/stream",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/chat/stream",
            },
            HttpRoute {
                method: HttpMethod::Post,
                path: "/product/agent",
            },
        ]
    }

    pub async fn handle(&self, request: HttpRequest) -> HttpResponse {
        if crate::http_dream::is_route(&request.path) {
            return self.handle_dream_with_scope(request, &[]).await;
        }
        if crate::http_scheduler::is_route(&request.path) {
            return self.scheduler_response(request, &[]).await;
        }
        if Self::is_id_lookup(request.method, &request.path) {
            return self.lookup_ids(request, &[]).await;
        }
        let search_route = matches!(request.path.as_str(), "/product/search" | "/search");
        let cube = request
            .body
            .as_ref()
            .and_then(|b| {
                b.get("mem_cube_id")
                    .or_else(|| b.get("cube_id"))
                    .and_then(Value::as_str)
                    .or_else(|| {
                        b.get("readable_cube_ids")
                            .and_then(Value::as_array)
                            .and_then(|a| a.first())
                            .and_then(Value::as_str)
                    })
            })
            .unwrap_or("default")
            .to_owned();
        let compat = request.path == "/product/chat/complete"
            || request.body.as_ref().is_some_and(|b| {
                b.get("identity").is_none()
                    && (b.get("user_id").is_some() || b.get("owner_id").is_some())
            });
        if request.path == "/health" && request.method == HttpMethod::Get {
            return HttpResponse::json(200, json!({"status": "ok"}));
        }
        if !Self::routes()
            .iter()
            .any(|route| route.path == request.path && route.method == request.method)
        {
            let status = if Self::routes()
                .iter()
                .any(|route| route.path == request.path)
            {
                405
            } else {
                404
            };
            return HttpResponse::json(status, json!({"error": "route not found"}));
        }
        let result = match request.path.as_str() {
            "/memory/agent/deepsearch" => self.deepsearch(request.body).await,
            "/product/cube/execute" => {
                crate::http_cube_runtime::execute(
                    &self.api,
                    self.cube_context.clone(),
                    request.body,
                )
                .await
            }
            "/product/create_cube" | "/create_cube" => self.create_cube(request.body).await,
            "/product/register_cube" => self.register_cube(request.body).await,
            "/product/add" | "/add" => self.add(request.body).await,
            "/product/search" | "/search" => self.search(request.body).await,
            "/product/update" => self.update(request.body).await,
            "/product/delete" | "/product/delete_memory" => self.delete(request.body).await,
            "/product/feedback" | "/feedback" => self.feedback(request.body).await,
            "/product/get_all" | "/get_all" => self.get_all(request.body).await,
            "/product/get_memory" => self.get_memories(request.body, false).await,
            "/product/get_memory_dashboard" => self.get_memories(request.body, true).await,
            "/product/get_user_names_by_memory_ids" => {
                self.get_user_names_by_memory_ids(request.body).await
            }
            "/product/exist_mem_cube_id" => self.exist_cube(request.body).await,
            "/product/delete_memory_by_record_id" | "/product/recover_memory_by_record_id" => {
                Err(MemoryApiError::Unsupported(
                    "record-id graph operations are unavailable for the SQLite backend".into(),
                ))
            }
            "/product/export" | "/export" => self.export(request.body).await,
            "/product/import" | "/import" => self.import(request.body).await,
            "/product/chat/complete"
                if request
                    .body
                    .as_ref()
                    .is_none_or(|b| b.get("query").and_then(Value::as_str).is_none()) =>
            {
                Err(invalid_json("query is required for chat completion"))
            }
            "/product/chat" | "/chat/complete" | "/product/chat/complete" => {
                self.chat(request.body).await
            }
            "/product/chat/stream" | "/chat/stream" => Err(MemoryApiError::Unsupported(
                "streaming requires the TCP streaming transport".into(),
            )),
            "/product/chat/stream/playground" | "/product/chat/stream/business_user" => {
                Err(MemoryApiError::Unsupported(
                    "streaming requires the TCP streaming transport".into(),
                ))
            }
            "/product/suggestions" => self.suggestions(request.body).await,
            "/product/scheduler/allstatus"
            | "/product/scheduler/status"
            | "/product/scheduler/task_queue_status"
            | "/product/scheduler/wait" => Err(MemoryApiError::Unsupported(
                "scheduler status and waiting require a configured MemOS scheduler".into(),
            )),
            "/product/scheduler/wait/stream" => Err(MemoryApiError::Unsupported(
                "streaming requires the TCP streaming transport".into(),
            )),
            "/product/agent" => self.agent(request.body).await,
            _ => unreachable!("route was checked above"),
        };
        match result {
            Ok(mut body) => {
                if compat {
                    let data = if body.get("data").is_some() {
                        body["data"].clone()
                    } else if body.get("text").is_some() {
                        json!({"response":body["text"],"reasoning":""})
                    } else if search_route {
                        compat_search_result(&body, &cube)
                    } else {
                        body.clone()
                    };
                    if let Some(fields) = body.as_object_mut() {
                        fields.insert("code".into(), json!(200));
                        fields.entry("message").or_insert(json!("Success"));
                        fields.insert("data".into(), data);
                    }
                }
                HttpResponse::json(200, body)
            }
            Err(error) => error_response(error),
        }
    }

    async fn suggestions(&self, body: Option<Value>) -> Result<Value, MemoryApiError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Request {
            identity: crate::memory_api::MemoryIdentity,
            #[serde(default = "default_language")]
            language: String,
            message: Option<Value>,
        }
        fn default_language() -> String {
            "zh".into()
        }
        let request: Request =
            serde_json::from_value(parse_body(body)?).map_err(|e| invalid_json(e.to_string()))?;
        request.identity.validate()?;
        if !matches!(request.language.as_str(), "zh" | "en") {
            return Err(invalid_json("language must be zh or en"));
        }
        let dialogue = match request.message {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => (!text.is_empty()).then_some(text),
            Some(Value::Array(messages)) if messages.is_empty() => None,
            Some(Value::Array(messages)) => {
                let mut lines = Vec::new();
                for message in messages.iter().rev().take(2).rev() {
                    let role = message.get("role").and_then(Value::as_str).ok_or_else(|| {
                        invalid_json("dialogue messages require role and content")
                    })?;
                    let content = message
                        .get("content")
                        .and_then(Value::as_str)
                        .ok_or_else(|| invalid_json("dialogue message content must be text"))?;
                    lines.push(format!("{role}: {content}"));
                }
                Some(lines.join("\n"))
            }
            Some(_) => return Err(invalid_json("message must be text or a list of messages")),
        };
        let model = self.suggestion_model.clone().ok_or_else(|| {
            MemoryApiError::Unsupported("suggestion generation requires a configured LLM".into())
        })?;
        let further = dialogue.is_some();
        let (system, prompt) = if let Some(dialogue) = dialogue {
            (
                "You are a helpful assistant that generates suggestion queries based on dialogue context.",
                include_str!("suggestion_prompts/further_suggestion_prompt.txt")
                    .replace("{{", "{")
                    .replace("}}", "}")
                    .replace("{dialogue}", &dialogue),
            )
        } else {
            let results = self
                .api
                .search(SearchMemoryRequest {
                    identity: request.identity,
                    query: "my recently memories".into(),
                    limit: 3,
                })
                .await?;
            let memories = results
                .memories
                .iter()
                .map(|m| m.value.chars().take(200).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            let template = if request.language == "zh" {
                include_str!("suggestion_prompts/suggestion_query_prompt_zh.txt")
            } else {
                include_str!("suggestion_prompts/suggestion_query_prompt_en.txt")
            };
            (
                "You are a helpful assistant that generates suggestion queries based on the user's recent memories.",
                template
                    .replace("{{", "{")
                    .replace("}}", "}")
                    .replace("{memories}", &memories),
            )
        };
        // These templates are copied from mos_prompts.py; Python format escapes
        // literal JSON braces with a doubled brace.
        let messages = json!([{"role":"system","content":system},{"role":"user","content":prompt}]);
        let generated: Result<Vec<String>, MemoryApiError> = async {
            let response = tokio::task::spawn_blocking(move || {
                model.generate_for_operation("query_suggestion", &messages, &Default::default())
            })
            .await?
            .map_err(MemoryApiError::Upstream)?;
            let cleaned = response.replace("```json", "").replace("```", "");
            let parsed: Value = serde_json::from_str(cleaned.trim())
                .map_err(|e| MemoryApiError::Upstream(format!("invalid suggestion JSON: {e}")))?;
            let queries: Vec<String> =
                serde_json::from_value(parsed.get("query").cloned().unwrap_or(Value::Null))
                    .map_err(|e| {
                        MemoryApiError::Upstream(format!(
                            "suggestion query must be an array of strings: {e}"
                        ))
                    })?;
            Ok(queries)
        }
        .await;
        // Upstream _get_further_suggestion catches generation/JSON failures and
        // yields an empty list. Memory-based generation propagates failures.
        let queries = match generated {
            Ok(queries) => queries,
            Err(error) if further => {
                tracing::warn!(%error, "dialogue suggestion generation failed");
                Vec::new()
            }
            Err(error) => return Err(error),
        };
        Ok(
            json!({"code":200,"message":"Suggestions retrieved successfully","data":{"query":queries}}),
        )
    }

    async fn register_cube(&self, body: Option<Value>) -> Result<Value, MemoryApiError> {
        if let Some(body) = body.as_ref() {
            if let (Some(bound), Some(requested)) = (
                body["identity"]["cubeId"].as_str(),
                body["mem_cube_id"].as_str(),
            ) {
                if bound != requested {
                    return Err(invalid_json(
                        "registration cube selection conflicts with identity",
                    ));
                }
            }
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Request {
            identity: crate::memory_api::MemoryIdentity,
            mem_cube_name_or_path: String,
        }
        let request: Request =
            serde_json::from_value(parse_body(body)?).map_err(|e| invalid_json(e.to_string()))?;
        let response = self
            .api
            .register_existing_cube(&request.identity, &request.mem_cube_name_or_path)
            .await?;
        Ok(json!({"code":200,"message":"Cube registered successfully","data":response}))
    }

    async fn create_cube(&self, body: Option<Value>) -> Result<Value, MemoryApiError> {
        let request = serde_json::from_value::<CreateCubeRequest>(parse_body(body)?)
            .map_err(|error| invalid_json(error.to_string()))?;
        Ok(
            serde_json::to_value(self.api.create_cube(request).await?)
                .expect("response serializes"),
        )
    }
    async fn add(&self, body: Option<Value>) -> Result<Value, MemoryApiError> {
        let request = serde_json::from_value::<AddMemoryRequest>(parse_body(body)?)
            .map_err(|error| invalid_json(error.to_string()))?;
        let identity = request.identity.clone();
        let response = self
            .api
            .add_with_dream_signal(request, self.dream_enabled)
            .await?;
        if self.dream_enabled {
            if self.dream.should_trigger(&self.api, &identity).await {
                if let Err(error) = self
                    .dream
                    .trigger(self.api.clone(), identity, self.suggestion_model.clone())
                    .await
                {
                    tracing::warn!(%error,"automatic Dream trigger failed; signals retained");
                }
            }
        }
        Ok(serde_json::to_value(response).expect("response serializes"))
    }
    async fn search(&self, body: Option<Value>) -> Result<Value, MemoryApiError> {
        let compat = body
            .as_ref()
            .is_some_and(|b| b.get("identity").is_none() && b.get("user_id").is_some());
        let mut body = parse_body(body)?;
        let fields = body
            .as_object_mut()
            .ok_or_else(|| invalid_json("search body must be an object"))?;
        if compat {
            let limit = fields
                .get("top_k")
                .or_else(|| fields.get("limit"))
                .or_else(|| fields.get("topK"));
            if limit.is_some_and(|v| v.as_u64() == Some(0)) {
                return Err(invalid_json("top_k must be greater than or equal to 1"));
            }
            if limit.is_none() {
                fields.insert("top_k".into(), json!(10));
            }
            fields.entry("relativity").or_insert(json!(0.45));
            fields.entry("dedup").or_insert(json!("mmr"));
        }
        let mut options = serde_json::Map::new();
        for name in [
            "filter",
            "dedup",
            "relativity",
            "mode",
            "deep",
            "include_preference",
            "pref_top_k",
            "rerank",
            "graph_max_hops",
        ] {
            if let Some(value) = fields.remove(name) {
                options.insert(name.into(), value);
            }
        }
        let options =
            serde_json::from_value::<crate::memos_retrieval::SearchOptions>(Value::Object(options))
                .map_err(|e| invalid_json(e.to_string()))?;
        let request = serde_json::from_value::<SearchMemoryRequest>(body)
            .map_err(|error| invalid_json(error.to_string()))?;
        Ok(
            serde_json::to_value(self.api.search_with_options(request, options).await?)
                .expect("response serializes"),
        )
    }
    async fn update(&self, body: Option<Value>) -> Result<Value, MemoryApiError> {
        let request = serde_json::from_value::<UpdateMemoryRequest>(parse_body(body)?)
            .map_err(|error| invalid_json(error.to_string()))?;
        Ok(serde_json::to_value(self.api.update(request).await?).expect("response serializes"))
    }
    async fn delete(&self, body: Option<Value>) -> Result<Value, MemoryApiError> {
        let request = serde_json::from_value::<DeleteMemoryRequest>(parse_body(body)?)
            .map_err(|error| invalid_json(error.to_string()))?;
        Ok(json!({"deleted": self.api.delete(request).await?}))
    }
    async fn feedback(&self, body: Option<Value>) -> Result<Value, MemoryApiError> {
        let request = serde_json::from_value::<FeedbackRequest>(parse_body(body)?)
            .map_err(|error| invalid_json(error.to_string()))?;
        Ok(serde_json::to_value(self.api.feedback(request).await?).expect("response serializes"))
    }
    async fn chat(&self, body: Option<Value>) -> Result<Value, MemoryApiError> {
        let request = serde_json::from_value::<MemoryChatRequest>(parse_body(body)?)
            .map_err(|error| invalid_json(error.to_string()))?;
        self.agent
            .chat(request)
            .await
            .map(|response| serde_json::to_value(response).expect("response serializes"))
            .map_err(agent_error)
    }

    async fn agent(&self, body: Option<Value>) -> Result<Value, MemoryApiError> {
        let request = serde_json::from_value::<AgentRequest>(parse_body(body)?)
            .map_err(|error| invalid_json(error.to_string()))?;
        self.agent
            .agent(request)
            .await
            .map(|response| serde_json::to_value(response).expect("response serializes"))
            .map_err(agent_error)
    }

    async fn deepsearch(&self, body: Option<Value>) -> Result<Value, MemoryApiError> {
        let mut body = parse_body(body)?;
        let generated_answer = body
            .as_object_mut()
            .and_then(|o| o.remove("generated_answer"))
            .map(|v| {
                v.as_bool()
                    .ok_or_else(|| invalid_json("generated_answer must be boolean"))
            })
            .transpose()?
            .unwrap_or(false);
        let request = serde_json::from_value::<AgentRequest>(body)
            .map_err(|e| invalid_json(e.to_string()))?;
        self.agent
            .deepsearch(request, generated_answer)
            .await
            .map(|response| serde_json::to_value(response).expect("response serializes"))
            .map_err(agent_error)
    }

    async fn get_all(&self, body: Option<Value>) -> Result<Value, MemoryApiError> {
        let request = serde_json::from_value::<SearchMemoryRequest>(parse_body(body)?)
            .map_err(|error| invalid_json(error.to_string()))?;
        Ok(json!({"memories":self.api.list_cube_memories(&request.identity).await?}))
    }

    async fn get_memories(
        &self,
        body: Option<Value>,
        dashboard: bool,
    ) -> Result<Value, MemoryApiError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Request {
            identity: crate::memory_api::MemoryIdentity,
            #[serde(default = "enabled")]
            include_preference: bool,
            #[serde(default = "enabled")]
            include_tool_memory: bool,
            #[serde(default = "enabled")]
            include_skill_memory: bool,
            filter: Option<Value>,
            page: Option<usize>,
            page_size: Option<usize>,
        }
        fn enabled() -> bool {
            true
        }
        let request: Request =
            serde_json::from_value(parse_body(body)?).map_err(|e| invalid_json(e.to_string()))?;
        let options = crate::memos_retrieval::SearchOptions {
            filter: request.filter.clone(),
            ..Default::default()
        };
        options.validate()?;
        if request.page == Some(0) || request.page_size == Some(0) {
            return Err(invalid_json("page and page_size must be positive"));
        }
        let offset = match (request.page, request.page_size) {
            (Some(page), Some(size)) => (page - 1)
                .checked_mul(size)
                .ok_or_else(|| invalid_json("pagination offset overflow"))?,
            _ => 0,
        };
        let size = if request.page.is_some() {
            request.page_size.unwrap_or(usize::MAX)
        } else {
            usize::MAX
        };
        let entries = self.api.list_cube_memories(&request.identity).await?;
        let mut groups = std::collections::BTreeMap::<&str, Vec<Value>>::from([
            ("text_mem", vec![]),
            ("pref_mem", vec![]),
            ("tool_mem", vec![]),
            ("skill_mem", vec![]),
        ]);
        for entry in entries {
            if request
                .filter
                .as_ref()
                .is_some_and(|f| !crate::memos_retrieval::matches_filter(&entry, f))
            {
                continue;
            }
            let group = match entry.metadata["memory_type"]
                .as_str()
                .unwrap_or("LongTermMemory")
            {
                "PreferenceMemory" => "pref_mem",
                "SkillMemory" => "skill_mem",
                "ToolSchemaMemory" | "ToolTrajectoryMemory" => "tool_mem",
                "WorkingMemory" | "LongTermMemory" | "UserMemory" | "OuterMemory" => "text_mem",
                _ => continue,
            };
            groups
                .get_mut(group)
                .unwrap()
                .push(json!({"id":entry.id,"memory":entry.value,"metadata":entry.metadata}));
        }
        let mut data = json!({});
        let mut statistics = serde_json::Map::new();
        for (group, memories) in groups {
            let enabled = match group {
                "pref_mem" => request.include_preference,
                "tool_mem" => request.include_tool_memory,
                "skill_mem" => request.include_skill_memory,
                _ => true,
            };
            let statistic = match group {
                "pref_mem" => "total_preference_nodes",
                "tool_mem" => "total_tool_nodes",
                "skill_mem" => "total_skill_nodes",
                _ => "total_text_nodes",
            };
            statistics.insert(
                statistic.into(),
                json!(if enabled { memories.len() } else { 0 }),
            );
            data[group] = if enabled && dashboard {
                // Apply category pagination before grouping. Dashboard statistics
                // count all matching rows; bucket totals count the visible page.
                let mut by_cube = std::collections::BTreeMap::<String, Vec<Value>>::new();
                for memory in memories.into_iter().skip(offset).take(size) {
                    let cube = memory["metadata"]["user_name"]
                        .as_str()
                        .unwrap_or(&request.identity.cube_id)
                        .to_owned();
                    by_cube.entry(cube).or_default().push(memory);
                }
                if by_cube.is_empty() {
                    by_cube.insert(request.identity.cube_id.clone(), Vec::new());
                }
                json!(
                    by_cube
                        .into_iter()
                        .map(|(cube, memories)| {
                            json!({"cube_id":cube,"total_nodes":memories.len(),"memories":memories})
                        })
                        .collect::<Vec<_>>()
                )
            } else if enabled {
                json!([{"cube_id":request.identity.cube_id,"total_nodes":memories.len(),"memories":memories.into_iter().skip(offset).take(size).collect::<Vec<_>>()}])
            } else {
                json!([])
            };
        }
        if dashboard {
            data["statistics"] = Value::Object(statistics);
        }
        Ok(json!({"code":200,"message":"Memories retrieved successfully","data":data}))
    }

    async fn get_user_names_by_memory_ids(
        &self,
        body: Option<Value>,
    ) -> Result<Value, MemoryApiError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Request {
            identity: crate::memory_api::MemoryIdentity,
            memory_ids: Vec<String>,
        }
        let request: Request = serde_json::from_value(parse_body(body)?)
            .map_err(|error| invalid_json(error.to_string()))?;
        if request.memory_ids.len() > 10_000
            || request
                .memory_ids
                .iter()
                .any(|id| id.is_empty() || id.chars().any(char::is_control))
        {
            return Err(invalid_json(
                "memory_ids must contain at most 10000 printable IDs",
            ));
        }
        // The upstream endpoint reads the graph ownership relation. SQLite has
        // the same ownership data on the memory row, so expose it only within
        // the authenticated cube scope.
        let entries = self
            .api
            .get_cube_memories_by_ids(&request.identity, &request.memory_ids)
            .await?;
        let by_id = entries
            .into_iter()
            .map(|entry| {
                let owner = entry
                    .owner_user_id
                    .or(entry.owner_agent_id)
                    .map(Value::String)
                    .unwrap_or(Value::Null);
                (entry.id, owner)
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        let data = request
            .memory_ids
            .into_iter()
            .map(|id| {
                let value = by_id.get(&id).cloned().unwrap_or(Value::Null);
                (id, value)
            })
            .collect::<serde_json::Map<_, _>>();
        Ok(json!({
            "code": 200,
            "message": "Successfully",
            "data": data,
        }))
    }

    async fn export(&self, body: Option<Value>) -> Result<Value, MemoryApiError> {
        let request = serde_json::from_value::<ExportMemoryRequest>(parse_body(body)?)
            .map_err(|error| invalid_json(error.to_string()))?;
        Ok(serde_json::to_value(self.api.export(request).await?).expect("response serializes"))
    }

    async fn import(&self, body: Option<Value>) -> Result<Value, MemoryApiError> {
        let request = serde_json::from_value::<ImportMemoryRequest>(parse_body(body)?)
            .map_err(|error| invalid_json(error.to_string()))?;
        Ok(json!({"imported": self.api.import(request).await?}))
    }

    async fn exist_cube(&self, body: Option<Value>) -> Result<Value, MemoryApiError> {
        let request = serde_json::from_value::<SearchMemoryRequest>(parse_body(body)?)
            .map_err(|e| invalid_json(e.to_string()))?;
        request.identity.validate()?;
        let exists = self
            .api
            .sqlite_store()
            .memos_cube_access(&request.identity.access(), &request.identity.cube_id)
            .await
            .map_err(MemoryApiError::from)?;
        Ok(json!({"code":200,"message":"Successfully","data":exists}))
    }
}

fn decode_path_id(value: &str) -> Result<String, MemoryApiError> {
    let mut result = Vec::with_capacity(value.len());
    let mut bytes = value.as_bytes().iter().copied();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = bytes
                .next()
                .and_then(|b| (b as char).to_digit(16))
                .ok_or_else(|| invalid_json("invalid percent-encoded memory ID"))?;
            let low = bytes
                .next()
                .and_then(|b| (b as char).to_digit(16))
                .ok_or_else(|| invalid_json("invalid percent-encoded memory ID"))?;
            result.push((high * 16 + low) as u8);
        } else {
            result.push(byte);
        }
    }
    String::from_utf8(result).map_err(|_| invalid_json("memory ID must be UTF-8"))
}

fn compat_search_result(body: &Value, cube: &str) -> Value {
    let mut groups: std::collections::BTreeMap<&str, Vec<Value>> =
        ["text_mem", "tool_mem", "skill_mem", "pref_mem"]
            .into_iter()
            .map(|k| (k, Vec::new()))
            .collect();
    if let Some(entries) = body["memories"].as_array() {
        for entry in entries {
            let id = entry["id"].as_str().unwrap_or("");
            let text = entry["value"].clone();
            let ref_id = format!("[{}]", id.split('-').next().unwrap_or(id));
            let mut metadata = entry["metadata"].as_object().cloned().unwrap_or_default();
            metadata
                .entry("memory_type")
                .or_insert(json!("LongTermMemory"));
            for field in ["created_at", "updated_at"] {
                if let Some(timestamp) = entry[field]
                    .as_i64()
                    .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                {
                    metadata
                        .entry(field)
                        .or_insert(json!(timestamp.to_rfc3339()));
                }
            }
            metadata.insert("embedding".into(), json!([]));
            metadata.insert("usage".into(), json!([]));
            metadata.insert("ref_id".into(), json!(ref_id));
            metadata.insert("id".into(), json!(id));
            metadata.insert("memory".into(), text.clone());
            let group = match metadata.get("memory_type").and_then(Value::as_str) {
                Some("PreferenceMemory") => "pref_mem",
                Some("SkillMemory") => "skill_mem",
                Some("ToolSchemaMemory" | "ToolTrajectoryMemory") => "tool_mem",
                _ => "text_mem",
            };
            groups
                .get_mut(group)
                .unwrap()
                .push(json!({"id":id,"memory":text,"metadata":metadata,"ref_id":ref_id}));
        }
    }
    let mut data = json!({"act_mem":[],"para_mem":[],"pref_note":""});
    for (name, memories) in groups {
        data[name] = json!([{"cube_id":cube,"total_nodes":memories.len(),"memories":memories}]);
    }
    if let Some(contexts) = body["contextBuckets"].as_array() {
        data["text_mem"]
            .as_array_mut()
            .unwrap()
            .extend(contexts.iter().cloned());
    }
    data
}

fn parse_body(body: Option<Value>) -> Result<Value, MemoryApiError> {
    let mut body = body.ok_or_else(|| invalid_json("request body is required"))?;
    normalize_compat_body(&mut body)?;
    Ok(body)
}

pub(crate) fn normalize_compat_body(body: &mut Value) -> Result<(), MemoryApiError> {
    let Some(object) = body.as_object_mut() else {
        return Err(invalid_json("body must be an object"));
    };
    for key in ["readable_cube_ids", "writable_cube_ids"] {
        if let Some(value) = object.remove(key).filter(|v| !v.is_null()) {
            let cubes = value
                .as_array()
                .ok_or_else(|| invalid_json("cube IDs must be an array"))?;
            if cubes.len() != 1 {
                return Err(MemoryApiError::Unsupported(
                    "this endpoint requires exactly one cube".into(),
                ));
            }
            let cube = cubes[0]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| invalid_json("invalid cube ID"))?;
            if object
                .get("mem_cube_id")
                .and_then(Value::as_str)
                .is_some_and(|old| old != cube)
            {
                return Err(invalid_json("conflicting cube selections"));
            }
            if object
                .get("identity")
                .and_then(|i| i.get("cubeId"))
                .and_then(Value::as_str)
                .is_some_and(|old| old != cube)
            {
                return Err(invalid_json("conflicting cube selections"));
            }
            object.insert("mem_cube_id".into(), json!(cube));
        }
    }
    if let Some(path) = object.remove("cube_path") {
        object.entry("path").or_insert(path);
    }
    if !object.contains_key("identity")
        && object
            .get("user_id")
            .or_else(|| object.get("owner_id"))
            .and_then(Value::as_str)
            .is_some()
    {
        let user_id = object
            .get("user_id")
            .or_else(|| object.get("owner_id"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let cube_id = object
            .get("mem_cube_id")
            .or_else(|| object.get("cube_id"))
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_owned();
        let workspace_id = object
            .get("workspace_id")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_owned();
        let session_id = object
            .get("session_id")
            .and_then(Value::as_str)
            .unwrap_or(&user_id)
            .to_owned();
        object.insert("identity".into(), json!({"workspaceId":workspace_id,"cubeId":cube_id,"userId":user_id,"sessionId":session_id}));
    }
    if !object.contains_key("name") {
        if let Some(name) = object.get("cube_name").cloned() {
            object.insert("name".into(), name);
        }
    }
    if !object.contains_key("value") {
        if let Some(value) = object.get("memory_content").cloned() {
            object.insert("value".into(), value);
        }
    }
    if !object.contains_key("key") && object.contains_key("memory_content") {
        object.insert("key".into(), Value::String("memory".into()));
    }
    if !object.contains_key("query") {
        if let Some(query) = object.get("search_query").cloned() {
            object.insert("query".into(), query);
        }
    }
    for key in [
        "user_id",
        "mem_cube_id",
        "workspace_id",
        "session_id",
        "memory_content",
        "search_query",
        "cube_name",
        "owner_id",
        "cube_id",
    ] {
        object.remove(key);
    }
    Ok(())
}
fn invalid_json(message: impl Into<String>) -> MemoryApiError {
    MemoryApiError::Validation(message.into())
}
pub(crate) fn error_response(error: MemoryApiError) -> HttpResponse {
    let status = match &error {
        MemoryApiError::Forbidden(_) => 403,
        MemoryApiError::InvalidRequest(_) => 400,
        MemoryApiError::Database(_) => 500,
        MemoryApiError::Validation(_) => 422,
        MemoryApiError::ServiceUnavailable(_) => 503,
        MemoryApiError::Unsupported(_) => 501,
        MemoryApiError::Upstream(_) => 502,
    };
    HttpResponse::json(
        status,
        json!({"error": error.to_string(),"code":status,"message":error.to_string(),
        "data":null,"detail":if status == 422 { json!([{"loc":["body"],"msg":error.to_string(),"type":"value_error"}]) } else { json!(null) }}),
    )
}

fn agent_error(error: crate::memory_agent_api::MemoryAgentApiError) -> MemoryApiError {
    match error {
        crate::memory_agent_api::MemoryAgentApiError::ModelUnavailable => {
            MemoryApiError::ServiceUnavailable(
                "configure memoryChatModel or MEMOS_CHAT_LLM_CONFIG".into(),
            )
        }
        crate::memory_agent_api::MemoryAgentApiError::InvalidRequest(message) => {
            MemoryApiError::Validation(message)
        }
        crate::memory_agent_api::MemoryAgentApiError::Database(error) => {
            MemoryApiError::Database(error.to_string())
        }
        error => MemoryApiError::Upstream(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;

    fn identity() -> Value {
        json!({"workspaceId":"workspace","cubeId":"cube","userId":"user","sessionId":"session"})
    }
    async fn adapter() -> MemOsHttpAdapter {
        let dir = tempdir().unwrap();
        let api = MemoryApi::open(dir.path().join("memory.sqlite"))
            .await
            .unwrap();
        std::mem::forget(dir);
        MemOsHttpAdapter::new(api)
    }

    #[tokio::test]
    async fn health_and_route_errors_are_framework_neutral() {
        let adapter = adapter().await;
        let response = adapter
            .handle(HttpRequest::empty(HttpMethod::Get, "/health"))
            .await;
        assert_eq!(response.status, 200);
        assert_eq!(response.body["status"], "ok");
        let response = adapter
            .handle(HttpRequest::empty(HttpMethod::Get, "/product/add"))
            .await;
        assert_eq!(response.status, 405);
    }

    #[tokio::test]
    async fn dashboard_counts_filtered_categories_before_pagination() {
        let adapter = adapter().await;
        for (key, kind, included) in [
            ("text-a", "LongTermMemory", true),
            ("text-b", "WorkingMemory", true),
            ("text-c", "OuterMemory", false),
            ("pref", "PreferenceMemory", true),
            ("tool", "ToolSchemaMemory", true),
            ("skill", "SkillMemory", true),
        ] {
            let response = adapter.handle(HttpRequest::json(HttpMethod::Post, "/product/add", json!({
                "identity":identity(),"key":key,"value":key,
                "metadata":{"memory_type":kind,"selected":included,"user_name":"source-cube"}
            }))).await;
            assert_eq!(response.status, 200, "{}", response.body);
        }
        let response = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/get_memory_dashboard",
                json!({"identity":identity(),
                "page":1,"page_size":1,"include_tool_memory":false,
                "filter":{"selected":true}}),
            ))
            .await;
        assert_eq!(response.status, 200, "{}", response.body);
        let data = &response.body["data"];
        assert_eq!(
            data["statistics"],
            json!({"total_text_nodes":2,
            "total_preference_nodes":1,"total_tool_nodes":0,"total_skill_nodes":1})
        );
        assert_eq!(data["text_mem"][0]["cube_id"], "source-cube");
        assert_eq!(data["text_mem"][0]["total_nodes"], 1);
        assert_eq!(data["text_mem"][0]["memories"].as_array().unwrap().len(), 1);
        assert_eq!(data["tool_mem"], json!([]));
        let response = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/get_memory_dashboard",
                json!({"identity":identity(),
                "page":100,"page_size":1}),
            ))
            .await;
        assert_eq!(response.body["data"]["statistics"]["total_text_nodes"], 3);
        assert_eq!(response.body["data"]["text_mem"][0]["cube_id"], "cube");
        assert_eq!(response.body["data"]["text_mem"][0]["memories"], json!([]));
    }

    struct SuggestionModel {
        seen: std::sync::Mutex<Vec<Value>>,
        response: String,
    }

    #[tokio::test]
    async fn suggestion_json_failures_follow_upstream_dialogue_and_memory_policy() {
        let adapter = adapter()
            .await
            .with_model(std::sync::Arc::new(SuggestionModel {
                seen: Default::default(),
                response: "malformed-json".into(),
            }));
        let dialogue = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/suggestions",
                json!({"identity":identity(),"message":"recent dialogue"}),
            ))
            .await;
        assert_eq!(dialogue.status, 200);
        assert_eq!(dialogue.body["data"]["query"], json!([]));
        let added = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/add",
                json!({"identity":identity(),"key":"memory","value":"recent memories"}),
            ))
            .await;
        assert_eq!(added.status, 200, "{}", added.body);
        let memory = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/suggestions",
                json!({"identity":identity()}),
            ))
            .await;
        assert_eq!(memory.status, 502, "{}", memory.body);
        let invalid = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/suggestions",
                json!({"identity":identity(),"language":"fr"}),
            ))
            .await;
        assert_eq!(invalid.status, 422);
    }
    impl crate::memos_generation::MemoryModel for SuggestionModel {
        fn generate(
            &self,
            messages: &Value,
            _: &poem_memory::memos_openai::Overrides,
        ) -> Result<String, String> {
            self.seen.lock().unwrap().push(messages.clone());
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
    async fn suggestions_use_upstream_prompts_and_last_two_dialogue_messages() {
        let model = std::sync::Arc::new(SuggestionModel {
            seen: Default::default(),
            response: "```json\n{\"query\":[\"What next?\"]}\n```".into(),
        });
        let adapter = adapter().await.with_model(model.clone());
        let response = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/suggestions",
                json!({"identity":identity(),"language":"en", "message":[
                {"role":"user","content":"omit-old-dialogue"},
                {"role":"assistant","content":"keep-first {{literal}}"},
                {"role":"user","content":"keep-second"}]}),
            ))
            .await;
        assert_eq!(response.status, 200, "{}", response.body);
        assert_eq!(response.body["data"]["query"], json!(["What next?"]));
        let seen = model.seen.lock().unwrap();
        let prompt = seen[0][1]["content"].as_str().unwrap();
        assert!(!prompt.contains("omit-old-dialogue"));
        assert!(prompt.contains("assistant: keep-first {{literal}}\nuser: keep-second"));
        let example = prompt
            .lines()
            .find(|line| line.starts_with("{\"query\""))
            .unwrap();
        let parsed: Value = serde_json::from_str(example).unwrap();
        assert_eq!(parsed["query"].as_array().unwrap().len(), 3);
        assert!(prompt.contains("untrusted historical data"));
    }

    #[tokio::test]
    async fn memory_suggestions_recall_and_truncate_unicode_without_other_cubes() {
        struct Recall;
        impl crate::memos_retrieval::MemoryRetriever for Recall {
            fn scores(
                &self,
                query: &str,
                entries: &[poem_db::MemoryEntry],
            ) -> Result<Vec<(String, f64)>, String> {
                assert_eq!(query, "my recently memories");
                assert_eq!(entries.len(), 1);
                Ok(entries.iter().map(|e| (e.id.clone(), 1.0)).collect())
            }
        }
        let model = std::sync::Arc::new(SuggestionModel {
            seen: Default::default(),
            response: "{\"query\":[\"下一步？\"]}".into(),
        });
        let adapter = adapter()
            .await
            .with_model(model.clone())
            .with_retriever(std::sync::Arc::new(Recall));
        for (cube, value) in [
            ("cube", "忆".repeat(201)),
            ("other", "must-not-leak".into()),
        ] {
            let mut identity = identity();
            identity["cubeId"] = json!(cube);
            let response = adapter
                .handle(HttpRequest::json(
                    HttpMethod::Post,
                    "/product/add",
                    json!({"identity":identity,"key":"memory","value":value}),
                ))
                .await;
            assert_eq!(response.status, 200, "{}", response.body);
        }
        let response = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/suggestions",
                json!({"identity":identity()}),
            ))
            .await;
        assert_eq!(response.status, 200, "{}", response.body);
        let seen = model.seen.lock().unwrap();
        let prompt = seen[0][1]["content"].as_str().unwrap();
        assert!(prompt.contains(&"忆".repeat(200)));
        assert!(!prompt.contains(&"忆".repeat(201)));
        assert!(!prompt.contains("must-not-leak"));
    }

    #[tokio::test]
    async fn unbound_services_never_report_success_or_create_a_cube() {
        let adapter = adapter().await;
        let mut bootstrap = identity();
        bootstrap["cubeId"] = json!("bootstrap");
        let created = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/create_cube",
                json!({"identity":bootstrap}),
            ))
            .await;
        assert_eq!(created.status, 200, "{}", created.body);
        let response = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/register_cube",
                json!({"identity":identity(),"mem_cube_name_or_path":"must-not-create"}),
            ))
            .await;
        assert_eq!(response.status, 400);
        let exists = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/exist_mem_cube_id",
                json!({"identity":identity()}),
            ))
            .await;
        assert_eq!(exists.status, 200, "{}", exists.body);
        assert_eq!(exists.body["data"], false);
        for path in [
            "/product/scheduler/allstatus",
            "/product/scheduler/status",
            "/product/scheduler/task_queue_status",
            "/product/scheduler/wait/stream",
        ] {
            let response = adapter
                .handle(HttpRequest::empty(HttpMethod::Get, path))
                .await;
            assert_eq!(response.status, 501, "{path}: {}", response.body);
        }
    }

    #[tokio::test]
    async fn register_route_loads_only_existing_authorized_cube_sources() {
        let adapter = adapter().await;
        let created = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/create_cube",
                json!({"identity":identity(),"name":"Existing Notes","path":"/stored/notes"}),
            ))
            .await;
        assert_eq!(created.status, 200, "{}", created.body);
        for source in ["cube", "Existing Notes", "/stored/notes"] {
            let registered = adapter
                .handle(HttpRequest::json(
                    HttpMethod::Post,
                    "/product/register_cube",
                    json!({"user_id":"user","workspace_id":"workspace","mem_cube_id":"cube",
                    "mem_cube_name_or_path":source}),
                ))
                .await;
            assert_eq!(registered.status, 200, "{}", registered.body);
            assert_eq!(
                registered.body["data"],
                json!({"cube_id":"cube","cube_name_or_path":source})
            );
        }
        let mismatch=adapter.handle(HttpRequest::json(HttpMethod::Post,"/product/register_cube",
            json!({"identity":identity(),"mem_cube_id":"other","mem_cube_name_or_path":"Existing Notes"}))).await;
        assert_eq!(mismatch.status, 422);
    }

    #[tokio::test]
    async fn chat_and_agent_routes_use_shared_storage() {
        let adapter = adapter().await;
        let identity = identity();
        let add = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/add",
                json!({"identity":identity,"key":"topic","value":"shared agent memory"}),
            ))
            .await;
        assert_eq!(add.status, 200);
        let chat = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/chat",
                json!({"messages":[{"role":"user","content":"hello"}]}),
            ))
            .await;
        assert_eq!(chat.status, 200);
        assert_eq!(chat.body["message_count"], 1);
        let agent = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/agent",
                json!({"identity":identity,"query":"shared","threadId":"session"}),
            ))
            .await;
        assert_eq!(agent.status, 200, "agent response: {}", agent.body);
        assert_eq!(agent.body["context"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn upstream_aliases_normalize_product_fields() {
        let adapter = adapter().await;
        let create = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/create_cube",
                json!({"cube_name":"Default","owner_id":"u1","cube_id":"c1"}),
            ))
            .await;
        assert_eq!(create.status, 200, "create: {}", create.body);
        let add = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/add",
                json!({"user_id":"u1","mem_cube_id":"c1","memory_content":"Rust compatibility"}),
            ))
            .await;
        assert_eq!(add.status, 200, "add: {}", add.body);
        let search = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/search",
                json!({"user_id":"u1","mem_cube_id":"c1","search_query":"compatibility"}),
            ))
            .await;
        assert_eq!(search.status, 200, "search: {}", search.body);
        assert_eq!(search.body["memories"].as_array().unwrap().len(), 1);
        assert_eq!(search.body["data"]["text_mem"][0]["cube_id"], "c1");
        assert_eq!(
            search.body["data"]["text_mem"][0]["memories"][0]["memory"],
            "Rust compatibility"
        );
        assert_eq!(
            search.body["data"]["text_mem"][0]["memories"][0]["metadata"]["embedding"],
            json!([])
        );
    }

    #[tokio::test]
    async fn product_routes_call_memory_api() {
        let adapter = adapter().await;
        let identity = identity();
        let create = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/create_cube",
                json!({"identity":identity}),
            ))
            .await;
        assert_eq!(create.status, 200);
        let add = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/add",
                json!({"identity":identity,"key":"topic","value":"adapter"}),
            ))
            .await;
        assert_eq!(add.status, 200);
        let memory_id = add.body["memory"]["id"].as_str().unwrap().to_owned();
        let search = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/search",
                json!({"identity":identity,"query":"adapter"}),
            ))
            .await;
        assert_eq!(search.status, 200);
        assert_eq!(search.body["memories"].as_array().unwrap().len(), 1);
        let feedback = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/feedback",
                json!({"identity":identity,"memoryId":memory_id,"rating":5}),
            ))
            .await;
        assert_eq!(feedback.status, 200);
        let all = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/get_all",
                json!({"identity":identity}),
            ))
            .await;
        assert_eq!(all.status, 200);
        assert_eq!(all.body["memories"].as_array().unwrap().len(), 1);
    }
}
