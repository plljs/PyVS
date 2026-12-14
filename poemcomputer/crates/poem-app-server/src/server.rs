//! app-server 主循环。
//!
//! 从 stdin 读取 newline-delimited JSON-RPC 消息，分发到 handler，
//! 通过 stdout 写回响应与 `session/event` 流式通知。查询执行复用
//! `poem_gui_core::QueryProcessor`，即 GUI/TUI 共享的同一核心运行时，
//! 因此 app-server 不引入独立的模型循环或工具注册表。
//!
//! ## 会话模型
//!
//! - `newSession` 通过 `GuiRuntime.session_handler` 创建持久会话，返回其 ID。
//! - `query` 在给定（或临时）会话上运行一轮，流式发出 `session/event`
//!   通知，最终返回 `QueryResult`。
//! - `cancel` 触发 `GuiRuntime.cancel_query()`，协作式取消进行中的查询。
//!
//! ## 并发
//!
//! 每条 `query` 请求在独立 tokio 任务中执行；`OutboundWriter` 串行化所有
//! 出站写入，保证行分隔协议下不同任务的消息不交错。

use std::path::PathBuf;
use std::sync::Arc;

use poem_config::ConfigOverrides;
use poem_db::sqlite_async::SqliteMemoryStore;
use poem_gui_core::cron::{NativeCronQueue, ScheduledInput};
use poem_gui_core::permission::{PermissionDecision, PermissionResolution};
use poem_gui_core::query::QueryOrigin;
use poem_gui_core::query::{QueryProcessor, QueryRequest};
use poem_gui_core::runtime::GuiRuntime;
use poem_i18n::{t, t_with_params};
use poem_protocol::ContentBlock;
use std::collections::{BTreeMap, HashMap};
use tokio::io::{AsyncBufReadExt, AsyncWrite, BufReader};
use tokio::sync::Mutex;

type PendingApprovals =
    Arc<std::sync::Mutex<HashMap<(String, String), std::sync::mpsc::SyncSender<bool>>>>;

const MAX_RPC_LINE_BYTES: usize = 8 * 1024 * 1024;
// Keep partial bytes in the reader, not the next_line future: select! may
// cancel that future when a query finishes while a request is arriving.
struct BoundedRpcLines<R> {
    reader: BufReader<R>,
    pending: Vec<u8>,
}
impl<R: tokio::io::AsyncRead + Unpin> BoundedRpcLines<R> {
    fn new(reader: R) -> Self {
        Self {
            reader: BufReader::new(reader),
            pending: Vec::new(),
        }
    }
    async fn next_line(&mut self) -> std::io::Result<Option<String>> {
        loop {
            let buffer = self.reader.fill_buf().await?;
            if buffer.is_empty() {
                return if self.pending.is_empty() {
                    Ok(None)
                } else {
                    String::from_utf8(std::mem::take(&mut self.pending))
                        .map(Some)
                        .map_err(|error| {
                            std::io::Error::new(std::io::ErrorKind::InvalidData, error)
                        })
                };
            }
            let end = buffer.iter().position(|byte| *byte == b'\n');
            let count = end.map_or(buffer.len(), |index| index + 1);
            if count > MAX_RPC_LINE_BYTES.saturating_sub(self.pending.len()) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "RPC input exceeds 8 MiB",
                ));
            }
            self.pending.extend_from_slice(&buffer[..count]);
            self.reader.consume(count);
            if end.is_some() {
                self.pending.pop();
                if self.pending.last() == Some(&b'\r') {
                    self.pending.pop();
                }
                return String::from_utf8(std::mem::take(&mut self.pending))
                    .map(Some)
                    .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error));
            }
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PermissionReply {
    session_id: String,
    request_id: String,
    allow: bool,
}

struct QueryLifetime {
    runtime: Arc<GuiRuntime>,
    query_id: u64,
    pending: PendingApprovals,
}

struct QueryNotifier(tokio::task::JoinHandle<()>);
impl Drop for QueryNotifier {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Drop for QueryLifetime {
    fn drop(&mut self) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.runtime.end_query_if(self.query_id);
    }
}

use crate::error::AppServerError;
use crate::event_map::query_event_to_payload;
use crate::memory_agent_api::{AgentRequest, ChatRequest as MemoryChatRequest, MemOsAgentAdapter};
use crate::memory_api::{
    AddMemoryRequest, CreateCubeRequest, DeleteMemoryRequest, ExportMemoryRequest, FeedbackRequest,
    ImportMemoryRequest, MemoryApi, MemoryApiError, SearchMemoryRequest, UpdateMemoryRequest,
};
use crate::protocol::{
    CancelParams, IncomingMessage, InitializeResult, NewSessionParams, NewSessionResult,
    QueryParams, QueryResult, RequestId, RpcNotification, RpcRequest, RpcResponse,
    SESSION_EVENT_METHOD, SessionEventParams, error_codes,
};
use crate::transport::OutboundWriter;

/// server 名称常量。
pub const SERVER_NAME: &str = "poem-app-server";
/// server 版本常量。
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// app-server 支持的方法列表（用于 initialize 能力协商）。
pub const SUPPORTED_METHODS: [&str; 16] = [
    "initialize",
    "newSession",
    "query",
    "cancel",
    "permission.respond",
    "memory.add",
    "memory.createCube",
    "memory.update",
    "memory.feedback",
    "memory.search",
    "memory.delete",
    "memory.export",
    "memory.import",
    "memory.chat",
    "memory.agent",
    "shutdown",
];

/// app-server 实例。
///
/// 持有共享 `GuiRuntime`，绑定到给定的入站读取器与出站写入器。
#[derive(Clone)]
pub struct AppServer {
    runtime: Arc<GuiRuntime>,
    memory_path: PathBuf,
    memory_api: Arc<Mutex<Option<MemoryApi>>>,
    pending_approvals: PendingApprovals,
    #[cfg(test)]
    test_wait_for_cancel: bool,
}

struct QueryDispatch {
    request_id: Option<RequestId>,
    workspace: PathBuf,
    origin: QueryOrigin,
    scheduled: Option<ScheduledInput>,
}

impl AppServer {
    /// 使用默认工作目录创建 app-server。
    pub fn new(working_directory: Option<String>) -> Self {
        let directory = working_directory
            .clone()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        Self {
            runtime: Arc::new(GuiRuntime::new(working_directory)),
            memory_path: poem_config::cache_migration::workspace_state_directory(&directory)
                .join("memory.sqlite"),
            memory_api: Arc::new(Mutex::new(None)),
            pending_approvals: Arc::default(),
            #[cfg(test)]
            test_wait_for_cancel: false,
        }
    }

    /// 使用已构造的 runtime 创建 app-server。
    pub fn with_runtime(runtime: Arc<GuiRuntime>) -> Self {
        Self {
            runtime,
            memory_path: poem_config::cache_migration::workspace_state_directory(
                std::path::Path::new("."),
            )
            .join("memory.sqlite"),
            memory_api: Arc::new(Mutex::new(None)),
            pending_approvals: Arc::default(),
            #[cfg(test)]
            test_wait_for_cancel: false,
        }
    }

    /// 运行主循环，直到入站流结束或收到 `shutdown`。
    ///
    /// `reader` 是 newline-delimited JSON 入站流（通常是 stdin）；
    /// `writer` 是出站流（通常是 stdout）。
    pub async fn run<R, W>(&self, reader: R, writer: W) -> Result<(), AppServerError>
    where
        R: tokio::io::AsyncRead + Unpin,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let outbound = OutboundWriter::new(writer);
        let mut lines = BoundedRpcLines::new(reader);
        let mut queries = tokio::task::JoinSet::new();
        let mut query_control: Option<poem_api::ApiCancellationToken> = None;
        let mut cron = NativeCronQueue::default();
        let mut cron_profiles = BTreeMap::<String, (PathBuf, QueryParams)>::new();
        let mut cron_session: Option<String> = None;
        let mut cron_interval = tokio::time::interval(std::time::Duration::from_secs(1));
        cron_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Keep reading while a query waits on model I/O or user approval.
        let result = async {
        loop {
            let line = tokio::select! {
                biased;
                completed = queries.join_next(), if !queries.is_empty() => {
                    completed.expect("query task exists").map_err(|error| AppServerError::QueryFailed {
                        reason: error.to_string(),
                    })??;
                    query_control = None;
                    continue;
                }
                line = lines.next_line() => line.map_err(|error| AppServerError::Io {
                    reason: error.to_string(),
                })?,
                _ = cron_interval.tick(), if queries.is_empty() && !cron_profiles.is_empty() => {
                    let Some(lease) = self.runtime.try_start_query() else { continue; };
                    let lifetime = QueryLifetime {
                        runtime: self.runtime.clone(), query_id: lease.id, pending: self.pending_approvals.clone(),
                    };
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
                    let current = if let Some((session, (root, _))) = cron_session.as_ref().and_then(|id| cron_profiles.get_key_value(id)) {
                        cron.poll(session, root, now).map(|input| input.map(|input| (session.clone(), root.clone(), input)))
                    } else { Ok(None) };
                    let scopes = cron_profiles.iter().map(|(session, (root, _))| (session.clone(), root.clone())).collect::<Vec<_>>();
                    let due = match current {
                        Ok(Some(input)) => Ok(Some(input)),
                        Ok(None) => cron.poll_initialized(&scopes, cron_session.as_deref(), now),
                        Err(error) => Err(error),
                    };
                    let (session, root, input) = match due {
                        Ok(Some(input)) => input,
                        Ok(None) => continue,
                        Err(error) => {
                            outbound.send(&RpcNotification::new("session/scheduledError", serde_json::json!({"error":error}))).await?;
                            continue;
                        }
                    };
                    let mut params = cron_profiles.get(&session).expect("scheduled scope has a native query profile").1.clone();
                    params.prompt = input.prompt.clone();
                    params.images.clear();
                    query_control = Some(lease.token.clone());
                    self.runtime.set_active_query_context(session, String::new());
                    let server = self.clone();
                    let writer = outbound.clone();
                    queries.spawn(async move {
                        let _lifetime = lifetime;
                        server.run_query(QueryDispatch { request_id:None, workspace:root,
                            origin:input.origin, scheduled:Some(input) }, params, &writer, lease).await
                    });
                    continue;
                }
            };
            let Some(line) = line else { break; };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            let incoming: IncomingMessage = match serde_json::from_str(trimmed) {
                Ok(message) => message,
                Err(error) => {
                    // 无法确定 id 时按 JSON-RPC 规范用 null id 返回 parse error。
                    let response = RpcResponse::error(
                        RequestId::Number(0),
                        error_codes::PARSE_ERROR,
                        t_with_params(
                            "appServer.error.parseFailed",
                            &[("error", &error.to_string())],
                        ),
                    );
                    outbound.send(&response).await?;
                    continue;
                }
            };

            match incoming {
                IncomingMessage::Request(request) => {
                    if request.method == "shutdown" {
                        let response = RpcResponse::ok(request.id, serde_json::json!({"ok": true}));
                        outbound.send(&response).await?;
                        break;
                    }
                    if (!queries.is_empty() || self.runtime.is_querying())
                        && !matches!(request.method.as_str(), "initialize" | "cancel" | "permission.respond")
                    {
                        outbound.send(&RpcResponse::error(request.id, -32001,
                            "A query is already running")).await?;
                        continue;
                    }
                    if request.method == "query" {
                        let mut params: QueryParams = match parse_params(request.params.clone()) {
                            Ok(params) => params,
                            Err(_) => {
                                outbound.send(&RpcResponse::error(request.id, error_codes::INVALID_PARAMS,
                                    t("appServer.error.queryInvalidParams"))).await?;
                                continue;
                            }
                        };
                        let Some(lease) = self.runtime.try_start_query() else {
                            outbound.send(&RpcResponse::error(request.id, -32001, "A query is already running")).await?;
                            continue;
                        };
                        let session_id = params.session_id.get_or_insert_with(|| format!("app-{}", uuid::Uuid::new_v4())).clone();
                        let workspace = self.runtime.working_directory();
                        let mut profile = params.clone();
                        profile.prompt.clear();
                        profile.images.clear();
                        cron_profiles.insert(session_id.clone(), (workspace.clone(), profile));
                        cron_session = Some(session_id.clone());
                        self.runtime.set_active_query_context(session_id, String::new());
                        query_control = Some(lease.token.clone());
                        let lifetime = QueryLifetime {
                            runtime: self.runtime.clone(), query_id: lease.id,
                            pending: self.pending_approvals.clone(),
                        };
                        let server = self.clone();
                        let writer = outbound.clone();
                        queries.spawn(async move {
                            let _lifetime = lifetime;
                            server.run_query(QueryDispatch {request_id:Some(request.id), workspace,
                                origin:QueryOrigin::Human, scheduled:None}, params, &writer, lease).await
                        });
                    } else {
                        self.handle_request(request, &outbound).await?;
                    }
                }
                IncomingMessage::Notification(notification) => {
                    self.handle_notification(notification).await;
                }
            }
        }

        Ok(())
        }.await;
        if let Some(control) = query_control {
            control.cancel();
        }
        self.pending_approvals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        // Dropping the query future cancels its notifier and query lifetime guard.
        queries.abort_all();
        while queries.join_next().await.is_some() {}
        result
    }

    /// 分发单个请求。
    async fn handle_request<W>(
        &self,
        request: RpcRequest,
        outbound: &OutboundWriter<W>,
    ) -> Result<(), AppServerError>
    where
        W: AsyncWrite + Unpin + Send + 'static,
    {
        match request.method.as_str() {
            "permission.respond" => {
                let reply = parse_params::<PermissionReply>(request.params);
                let response = match reply {
                    Ok(reply) => {
                        let sender = self
                            .pending_approvals
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&(reply.session_id, reply.request_id));
                        if sender.is_some_and(|sender| sender.send(reply.allow).is_ok()) {
                            RpcResponse::ok(request.id, serde_json::json!({"ok": true}))
                        } else {
                            RpcResponse::error(
                                request.id,
                                error_codes::INVALID_PARAMS,
                                "Unknown or expired permission request",
                            )
                        }
                    }
                    Err(error) => RpcResponse::error(
                        request.id,
                        error_codes::INVALID_PARAMS,
                        error.to_string(),
                    ),
                };
                outbound.send(&response).await?;
            }
            "initialize" => {
                let result = InitializeResult {
                    server_name: SERVER_NAME.to_string(),
                    server_version: SERVER_VERSION.to_string(),
                    protocol_version: crate::protocol::PROTOCOL_VERSION,
                    methods: SUPPORTED_METHODS.iter().map(|m| m.to_string()).collect(),
                    capabilities: [("system_prompt".to_string(), true)].into_iter().collect(),
                };
                let value =
                    serde_json::to_value(result).map_err(|e| AppServerError::Serialize {
                        reason: e.to_string(),
                    })?;
                outbound.send(&RpcResponse::ok(request.id, value)).await?;
            }
            "newSession" => {
                let params: NewSessionParams = parse_params(request.params.clone())?;
                if let Some(directory) = params.working_directory.as_deref() {
                    self.runtime.set_working_directory(directory);
                }
                match self
                    .runtime
                    .session_handler
                    .create_session(None, params.working_directory)
                {
                    Ok(session) => {
                        let result = NewSessionResult {
                            session_id: session.id,
                        };
                        let value = serde_json::to_value(result).map_err(|e| {
                            AppServerError::Serialize {
                                reason: e.to_string(),
                            }
                        })?;
                        outbound.send(&RpcResponse::ok(request.id, value)).await?;
                    }
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::INTERNAL_ERROR,
                                t_with_params(
                                    "appServer.error.createSessionFailed",
                                    &[("error", &error.to_string())],
                                ),
                            ))
                            .await?;
                    }
                }
            }
            "cancel" => {
                let params: CancelParams = match parse_params(request.params.clone()) {
                    Ok(params) => params,
                    Err(_) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::INVALID_PARAMS,
                                t("appServer.error.cancelInvalidParams"),
                            ))
                            .await?;
                        return Ok(());
                    }
                };
                let cancelled = self.runtime.cancel_query_for_session(&params.session_id);
                outbound
                    .send(&RpcResponse::ok(
                        request.id,
                        serde_json::json!({
                            "sessionId": params.session_id,
                            "cancelled": cancelled,
                        }),
                    ))
                    .await?;
            }
            "memory.add" => {
                let params: AddMemoryRequest = match parse_params(request.params.clone()) {
                    Ok(params) => params,
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::INVALID_PARAMS,
                                error.to_string(),
                            ))
                            .await?;
                        return Ok(());
                    }
                };
                match self.add_memory(params).await {
                    Ok(result) => {
                        let value = serde_json::to_value(result).map_err(|error| {
                            AppServerError::Serialize {
                                reason: error.to_string(),
                            }
                        })?;
                        outbound.send(&RpcResponse::ok(request.id, value)).await?;
                    }
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::QUERY_FAILED,
                                error.to_string(),
                            ))
                            .await?
                    }
                }
            }
            "memory.createCube" => {
                let params: CreateCubeRequest = match parse_params(request.params.clone()) {
                    Ok(params) => params,
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::INVALID_PARAMS,
                                error.to_string(),
                            ))
                            .await?;
                        return Ok(());
                    }
                };
                match self.create_cube(params).await {
                    Ok(result) => {
                        let value = serde_json::to_value(result).map_err(|error| {
                            AppServerError::Serialize {
                                reason: error.to_string(),
                            }
                        })?;
                        outbound.send(&RpcResponse::ok(request.id, value)).await?;
                    }
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::QUERY_FAILED,
                                error.to_string(),
                            ))
                            .await?
                    }
                }
            }
            "memory.search" => {
                let params: SearchMemoryRequest = match parse_params(request.params.clone()) {
                    Ok(params) => params,
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::INVALID_PARAMS,
                                error.to_string(),
                            ))
                            .await?;
                        return Ok(());
                    }
                };
                match self.search_memory(params).await {
                    Ok(result) => {
                        let value = serde_json::to_value(result).map_err(|error| {
                            AppServerError::Serialize {
                                reason: error.to_string(),
                            }
                        })?;
                        outbound.send(&RpcResponse::ok(request.id, value)).await?;
                    }
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::QUERY_FAILED,
                                error.to_string(),
                            ))
                            .await?
                    }
                }
            }
            "memory.update" => {
                let params: UpdateMemoryRequest = match parse_params(request.params.clone()) {
                    Ok(params) => params,
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::INVALID_PARAMS,
                                error.to_string(),
                            ))
                            .await?;
                        return Ok(());
                    }
                };
                match self.update_memory(params).await {
                    Ok(result) => {
                        let value = serde_json::to_value(result).map_err(|error| {
                            AppServerError::Serialize {
                                reason: error.to_string(),
                            }
                        })?;
                        outbound.send(&RpcResponse::ok(request.id, value)).await?;
                    }
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::QUERY_FAILED,
                                error.to_string(),
                            ))
                            .await?
                    }
                }
            }
            "memory.feedback" => {
                let params: FeedbackRequest = match parse_params(request.params.clone()) {
                    Ok(params) => params,
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::INVALID_PARAMS,
                                error.to_string(),
                            ))
                            .await?;
                        return Ok(());
                    }
                };
                match self.feedback(params).await {
                    Ok(result) => {
                        let value = serde_json::to_value(result).map_err(|error| {
                            AppServerError::Serialize {
                                reason: error.to_string(),
                            }
                        })?;
                        outbound.send(&RpcResponse::ok(request.id, value)).await?;
                    }
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::QUERY_FAILED,
                                error.to_string(),
                            ))
                            .await?
                    }
                }
            }
            "memory.delete" => {
                let params: DeleteMemoryRequest = match parse_params(request.params.clone()) {
                    Ok(params) => params,
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::INVALID_PARAMS,
                                error.to_string(),
                            ))
                            .await?;
                        return Ok(());
                    }
                };
                match self.delete_memory(params).await {
                    Ok(result) => {
                        outbound
                            .send(&RpcResponse::ok(
                                request.id,
                                serde_json::json!({"deleted": result}),
                            ))
                            .await?
                    }
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::QUERY_FAILED,
                                error.to_string(),
                            ))
                            .await?
                    }
                }
            }
            "memory.chat" => {
                let params: MemoryChatRequest = match parse_params(request.params.clone()) {
                    Ok(params) => params,
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::INVALID_PARAMS,
                                error.to_string(),
                            ))
                            .await?;
                        return Ok(());
                    }
                };
                match self.chat_memory(params).await {
                    Ok(result) => {
                        let value = serde_json::to_value(result).map_err(|error| {
                            AppServerError::Serialize {
                                reason: error.to_string(),
                            }
                        })?;
                        outbound.send(&RpcResponse::ok(request.id, value)).await?;
                    }
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::QUERY_FAILED,
                                error.to_string(),
                            ))
                            .await?
                    }
                }
            }
            "memory.agent" => {
                let params: AgentRequest = match parse_params(request.params.clone()) {
                    Ok(params) => params,
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::INVALID_PARAMS,
                                error.to_string(),
                            ))
                            .await?;
                        return Ok(());
                    }
                };
                match self.run_memory_agent(params).await {
                    Ok(result) => {
                        let value = serde_json::to_value(result).map_err(|error| {
                            AppServerError::Serialize {
                                reason: error.to_string(),
                            }
                        })?;
                        outbound.send(&RpcResponse::ok(request.id, value)).await?;
                    }
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::QUERY_FAILED,
                                error.to_string(),
                            ))
                            .await?
                    }
                }
            }
            "memory.export" => {
                let params: ExportMemoryRequest = match parse_params(request.params.clone()) {
                    Ok(params) => params,
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::INVALID_PARAMS,
                                error.to_string(),
                            ))
                            .await?;
                        return Ok(());
                    }
                };
                match self.export_memory(params).await {
                    Ok(result) => {
                        let value = serde_json::to_value(result).map_err(|error| {
                            AppServerError::Serialize {
                                reason: error.to_string(),
                            }
                        })?;
                        outbound.send(&RpcResponse::ok(request.id, value)).await?;
                    }
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::QUERY_FAILED,
                                error.to_string(),
                            ))
                            .await?
                    }
                }
            }
            "memory.import" => {
                let params: ImportMemoryRequest = match parse_params(request.params.clone()) {
                    Ok(params) => params,
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::INVALID_PARAMS,
                                error.to_string(),
                            ))
                            .await?;
                        return Ok(());
                    }
                };
                match self.import_memory(params).await {
                    Ok(count) => {
                        outbound
                            .send(&RpcResponse::ok(
                                request.id,
                                serde_json::json!({"imported": count}),
                            ))
                            .await?
                    }
                    Err(error) => {
                        outbound
                            .send(&RpcResponse::error(
                                request.id,
                                error_codes::QUERY_FAILED,
                                error.to_string(),
                            ))
                            .await?
                    }
                }
            }
            other => {
                outbound
                    .send(&RpcResponse::error(
                        request.id,
                        error_codes::METHOD_NOT_FOUND,
                        t_with_params("appServer.error.unknownMethod", &[("method", other)]),
                    ))
                    .await?;
            }
        }
        Ok(())
    }

    async fn memory_api(&self) -> Result<MemoryApi, MemoryApiError> {
        let mut slot = self.memory_api.lock().await;
        let mut api = match slot.as_ref() {
            Some(api) => api.clone(),
            None => MemoryApi::open(&self.memory_path).await?,
        };
        if slot.is_none() {
            *slot = Some(api.clone());
        }
        drop(slot);
        let directory = self.runtime.working_directory();
        let retriever = tokio::task::spawn_blocking(move || {
            let context = crate::memos_generation::context_for_workspace(&directory)?;
            crate::memos_generation::configured_retriever(&context)
        })
        .await
        .map_err(|e| MemoryApiError::ServiceUnavailable(e.to_string()))?
        .map_err(MemoryApiError::ServiceUnavailable)?;
        if let Some(retriever) = retriever {
            api = api.with_retriever(retriever);
        }
        Ok(api)
    }

    async fn memory_agent(
        &self,
    ) -> Result<MemOsAgentAdapter, crate::memory_agent_api::MemoryAgentApiError> {
        let store = SqliteMemoryStore::new(self.memory_path.clone())
            .await
            .map_err(|error| {
                crate::memory_agent_api::MemoryAgentApiError::InvalidRequest(error.to_string())
            })?;
        let directory = self.runtime.working_directory();
        let (model, retriever, extractor) = tokio::task::spawn_blocking(move || {
            let context = crate::memos_generation::context_for_workspace(&directory)?;
            Ok::<_, String>((
                crate::memos_generation::configured_model(&context)?,
                crate::memos_generation::configured_retriever(&context)?,
                crate::memos_generation::configured_extractor(&context)?,
            ))
        })
        .await
        .map_err(|e| crate::memory_agent_api::MemoryAgentApiError::InvalidRequest(e.to_string()))?
        .map_err(crate::memory_agent_api::MemoryAgentApiError::InvalidRequest)?;
        let mut adapter = MemOsAgentAdapter::new(Arc::new(store));
        if let Some(model) = model {
            adapter = adapter.with_model(model);
        }
        if let Some(retriever) = retriever {
            adapter = adapter.with_retriever(retriever);
        }
        if let Some(extractor) = extractor {
            adapter = adapter.with_extractor(extractor);
        }
        Ok(adapter)
    }

    async fn chat_memory(
        &self,
        params: MemoryChatRequest,
    ) -> Result<crate::memory_agent_api::ChatResponse, crate::memory_agent_api::MemoryAgentApiError>
    {
        self.memory_agent().await?.chat(params).await
    }

    async fn run_memory_agent(
        &self,
        params: AgentRequest,
    ) -> Result<crate::memory_agent_api::AgentResponse, crate::memory_agent_api::MemoryAgentApiError>
    {
        self.memory_agent().await?.agent(params).await
    }

    async fn add_memory(
        &self,
        params: AddMemoryRequest,
    ) -> Result<crate::memory_api::MemoryResponse, MemoryApiError> {
        self.memory_api().await?.add(params).await
    }

    async fn create_cube(
        &self,
        params: CreateCubeRequest,
    ) -> Result<crate::memory_api::CreateCubeResponse, MemoryApiError> {
        self.memory_api().await?.create_cube(params).await
    }

    async fn search_memory(
        &self,
        params: SearchMemoryRequest,
    ) -> Result<crate::memory_api::SearchMemoryResponse, MemoryApiError> {
        self.memory_api().await?.search(params).await
    }

    async fn delete_memory(&self, params: DeleteMemoryRequest) -> Result<bool, MemoryApiError> {
        self.memory_api().await?.delete(params).await
    }

    async fn update_memory(
        &self,
        params: UpdateMemoryRequest,
    ) -> Result<crate::memory_api::MemoryResponse, MemoryApiError> {
        self.memory_api().await?.update(params).await
    }

    async fn feedback(
        &self,
        params: FeedbackRequest,
    ) -> Result<crate::memory_api::MemoryResponse, MemoryApiError> {
        self.memory_api().await?.feedback(params).await
    }

    async fn export_memory(
        &self,
        params: ExportMemoryRequest,
    ) -> Result<poem_db::MemoryExportBundle, MemoryApiError> {
        self.memory_api().await?.export(params).await
    }

    async fn import_memory(&self, params: ImportMemoryRequest) -> Result<u64, MemoryApiError> {
        self.memory_api().await?.import(params).await
    }

    /// 处理通知（当前仅记录，无副作用返回）。
    async fn handle_notification(&self, notification: RpcNotification) {
        tracing::debug!(method = %notification.method, "{}", t("appServer.notificationReceived"));
    }

    /// 执行一次查询：流式发送 `session/event`，最终返回 `QueryResult`。
    async fn run_query<W>(
        &self,
        dispatch: QueryDispatch,
        params: QueryParams,
        outbound: &OutboundWriter<W>,
        lease: poem_gui_core::runtime::QueryLease,
    ) -> Result<(), AppServerError>
    where
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let session_id = params
            .session_id
            .clone()
            .unwrap_or_else(|| format!("app-{}", uuid::Uuid::new_v4()));

        // 启动 runtime 查询状态，使 cancel 能定位取消令牌。
        self.runtime
            .set_active_query_context(session_id.clone(), String::new());
        #[cfg(test)]
        if self.test_wait_for_cancel {
            outbound
                .send(&RpcNotification::new(
                    "test/queryStarted",
                    serde_json::json!({"sessionId": session_id}),
                ))
                .await?;
            lease.token.cancelled_future().await;
            Self::send_query_outcome(
                outbound,
                dispatch.request_id,
                &session_id,
                Ok(serde_json::json!({"cancelled": true})),
            )
            .await?;
            return Ok(());
        }

        let processor = QueryProcessor::with_workspace_and_overrides(
            self.runtime.clone(),
            dispatch.workspace.clone(),
            ConfigOverrides {
                model: params.model.clone(),
                system_prompt: params.system_prompt.clone(),
                // OpenDesign sends the effective MCP set per query so the
                // app-server remains stateless between daemon runs.  Keep
                // the override strict when supplied: this prevents a
                // project-local config from silently reintroducing servers
                // that the host did not approve for this turn.
                mcp_servers: params.mcp_servers.clone().unwrap_or_default(),
                strict_mcp_config: params.mcp_servers.is_some(),
                ..ConfigOverrides::default()
            },
        );
        let mut history = if dispatch.origin != QueryOrigin::Human {
            match poem_cli::context_state::load_shared_model_history(
                &dispatch.workspace,
                &session_id,
            ) {
                Ok(history) => history.unwrap_or_default(),
                Err(error) => {
                    return Self::send_query_outcome(
                        outbound,
                        dispatch.request_id,
                        &session_id,
                        Err(error.to_string()),
                    )
                    .await;
                }
            }
        } else {
            Vec::new()
        };
        if let Some(system) = dispatch
            .scheduled
            .as_ref()
            .and_then(|input| input.system.as_ref())
        {
            history.push(poem_protocol::Message::text(
                poem_protocol::MessageRole::System,
                system.content.clone(),
            ));
            outbound
                .send(&RpcNotification::new(
                    SESSION_EVENT_METHOD,
                    serde_json::json!({
                        "sessionId":session_id, "eventType":"scheduled_task_fire", "payload":system,
                    }),
                ))
                .await?;
        }
        let query_request = QueryRequest {
            origin: dispatch.origin,
            prompt: params.prompt.clone(),
            user_content: params
                .images
                .into_iter()
                .map(|image| ContentBlock::Image {
                    media_type: image.media_type,
                    data: image.data,
                    detail: None,
                })
                .collect(),
            session_id: Some(session_id.clone()),
            history,
        };

        // 事件回调把 QueryEvent 映射成 session/event 通知。回调在 process_with_callback
        // 的执行线程被同步调用，因此用一个有界 channel 把事件转到当前 async 任务串行写出，
        // 避免在同步回调里直接 await 出站写。
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, serde_json::Value)>();
        let approvals = self.pending_approvals.clone();
        let permission_session_id = session_id.clone();
        let permission_events = tx.clone();
        let cancellation = lease.token.clone();
        let processor = processor.with_permission_callback_and_cancellation(
            Arc::new(move |id, name, input, updates, worker| {
                let request_id = uuid::Uuid::new_v4().to_string();
                let key = (permission_session_id.clone(), request_id.clone());
                let (sender, receiver) = std::sync::mpsc::sync_channel(1);
                approvals
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key.clone(), sender);
                // Publish only after registration, so a fast client cannot race the pending map.
                let _ = permission_events.send((
                    "permission_requested".into(),
                    serde_json::json!({
                        "requestId": request_id, "toolUseId": id, "toolName": name, "input": input,
                        "permissionUpdatesJson": updates, "workerName": worker,
                    }),
                ));
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
                let allow = loop {
                    if cancellation.is_cancelled() || std::time::Instant::now() >= deadline {
                        break false;
                    }
                    match receiver.recv_timeout(std::time::Duration::from_millis(50)) {
                        Ok(allow) => break allow,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break false,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    }
                };
                approvals
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&key);
                PermissionResolution::new(if allow {
                    PermissionDecision::AllowOnce
                } else {
                    PermissionDecision::Deny
                })
            }),
            lease.token,
        );

        // 后台任务负责将 channel 中的事件写为通知。
        let outbound_for_events = outbound.clone();
        let notify_session_id = session_id.clone();
        let mut notifier = QueryNotifier(tokio::spawn(async move {
            while let Some((event_type, payload)) = rx.recv().await {
                let params = SessionEventParams {
                    session_id: notify_session_id.clone(),
                    event_type,
                    payload,
                };
                let value = match serde_json::to_value(params) {
                    Ok(value) => value,
                    Err(_) => continue,
                };
                let notification = RpcNotification::new(SESSION_EVENT_METHOD, value);
                if outbound_for_events.send(&notification).await.is_err() {
                    break;
                }
            }
        }));

        let result = processor
            .process_with_callback(query_request, move |event| {
                if matches!(event, poem_protocol::QueryEvent::PermissionRequested { .. }) {
                    return;
                }
                let (event_type, payload) = query_event_to_payload(event);
                let _ = tx.send((event_type, payload));
                // tx 在闭包结束（查询完成）后被 drop，通知任务随之收到 channel 关闭。
            })
            .await;

        // The permission callback also owns a sender; release it before draining.
        drop(processor);
        // 等待所有已入队事件写出（tx 已在闭包 drop 后关闭）。
        let _ = (&mut notifier.0).await;

        let outcome = match result {
            Ok(response) => {
                let query_result = QueryResult {
                    session_id: session_id.clone(),
                    content: response.content,
                    message_id: response.message_id,
                };
                let value =
                    serde_json::to_value(query_result).map_err(|e| AppServerError::Serialize {
                        reason: e.to_string(),
                    })?;
                Ok(value)
            }
            Err(error) => Err(error),
        };
        Self::send_query_outcome(outbound, dispatch.request_id, &session_id, outcome).await
    }

    async fn send_query_outcome<W>(
        outbound: &OutboundWriter<W>,
        request_id: Option<RequestId>,
        session: &str,
        outcome: Result<serde_json::Value, String>,
    ) -> Result<(), AppServerError>
    where
        W: AsyncWrite + Unpin + Send + 'static,
    {
        match request_id {
            Some(id) => {
                let response = match outcome {
                    Ok(value) => RpcResponse::ok(id, value),
                    Err(error) => RpcResponse::error(
                        id,
                        error_codes::QUERY_FAILED,
                        t_with_params("appServer.error.queryExecutionFailed", &[("error", &error)]),
                    ),
                };
                outbound.send(&response).await
            }
            None => {
                let payload = match outcome {
                    Ok(value) => serde_json::json!({"sessionId":session,"result":value}),
                    Err(error) => {
                        serde_json::json!({"sessionId":session,"error":{"code":error_codes::QUERY_FAILED,"message":error}})
                    }
                };
                outbound
                    .send(&RpcNotification::new("session/scheduledResult", payload))
                    .await
            }
        }
    }
}

/// 解析请求 params 为目标类型；缺省用 `null` 走 `Default`-friendly 反序列化。
fn parse_params<T: serde::de::DeserializeOwned>(
    params: Option<serde_json::Value>,
) -> Result<T, AppServerError> {
    let value = params.unwrap_or(serde_json::Value::Null);
    serde_json::from_value(value).map_err(|e| AppServerError::Serialize {
        reason: e.to_string(),
    })
}

#[cfg(test)]
mod transport_security_tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn scheduled_outcomes_are_scoped_notifications_without_fabricated_rpc_ids() {
        let (writer, reader) = tokio::io::duplex(4096);
        let outbound = OutboundWriter::new(writer);
        AppServer::send_query_outcome(
            &outbound,
            None,
            "scheduled-a",
            Ok(serde_json::json!({"content":"done"})),
        )
        .await
        .unwrap();
        AppServer::send_query_outcome(
            &outbound,
            None,
            "scheduled-b",
            Err("actual model error".into()),
        )
        .await
        .unwrap();
        AppServer::send_query_outcome(
            &outbound,
            Some(RequestId::String("client-17".into())),
            "human-c",
            Ok(serde_json::json!({"content":"reply"})),
        )
        .await
        .unwrap();
        let mut reader = BoundedRpcLines::new(reader);
        let success: serde_json::Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        let failure: serde_json::Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        let requested: serde_json::Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(success["method"], "session/scheduledResult");
        assert_eq!(success["params"]["sessionId"], "scheduled-a");
        assert_eq!(success["params"]["result"]["content"], "done");
        assert!(success.get("id").is_none());
        assert_eq!(failure["params"]["sessionId"], "scheduled-b");
        assert_eq!(failure["params"]["error"]["message"], "actual model error");
        assert!(failure.get("id").is_none());
        assert_eq!(requested["id"], "client-17");
        assert!(requested.get("method").is_none());
    }

    #[tokio::test]
    async fn rpc_line_budget_rejects_before_unbounded_growth() {
        let oversized = vec![b'x'; MAX_RPC_LINE_BYTES + 1];
        let mut reader = BoundedRpcLines::new(oversized.as_slice());
        assert!(
            reader
                .next_line()
                .await
                .unwrap_err()
                .to_string()
                .contains("8 MiB")
        );
        assert!(reader.pending.len() <= MAX_RPC_LINE_BYTES);
        let mut boundary = vec![b'x'; MAX_RPC_LINE_BYTES - 1];
        boundary.push(b'\n');
        let mut reader = BoundedRpcLines::new(boundary.as_slice());
        assert_eq!(
            reader.next_line().await.unwrap().unwrap().len(),
            MAX_RPC_LINE_BYTES - 1
        );
        assert!(reader.next_line().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn rpc_partial_line_survives_cancelled_read_future() {
        let (mut writer, input) = tokio::io::duplex(128);
        let mut reader = BoundedRpcLines::new(input);
        writer.write_all(b"partial").await.unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(5), reader.next_line())
                .await
                .is_err()
        );
        writer.write_all(b"-request\r\n").await.unwrap();
        assert_eq!(
            reader.next_line().await.unwrap().as_deref(),
            Some("partial-request")
        );
    }

    #[tokio::test]
    async fn cancel_and_busy_are_processed_while_query_is_waiting() {
        let root = tempfile::tempdir().unwrap();
        let mut server = AppServer::new(Some(root.path().to_string_lossy().into_owned()));
        server.test_wait_for_cancel = true;
        let runtime = server.runtime.clone();
        let (mut input, reader) = tokio::io::duplex(8192);
        let (writer, output) = tokio::io::duplex(8192);
        let task = tokio::spawn(async move { server.run(reader, writer).await });
        input.write_all(concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"query\",\"params\":{\"session_id\":\"s\",\"prompt\":\"wait\"}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"query\",\"params\":{\"session_id\":\"s\",\"prompt\":\"busy\"}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"cancel\",\"params\":{\"session_id\":\"other\"}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"cancel\",\"params\":{\"session_id\":\"s\"}}\n"
        ).as_bytes()).await.unwrap();
        let mut lines = BufReader::new(output).lines();
        let mut responses = HashMap::new();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while responses.len() < 4 {
                let value: serde_json::Value =
                    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                if let Some(id) = value["id"].as_i64() {
                    responses.insert(id, value);
                }
            }
        })
        .await
        .expect("cancel must not wait for query completion");
        assert_eq!(responses[&2]["error"]["code"], -32001);
        assert_eq!(responses[&3]["result"]["cancelled"], false);
        assert_eq!(responses[&4]["result"]["cancelled"], true);
        input.shutdown().await.unwrap();
        task.await.unwrap().unwrap();
        assert!(!runtime.is_querying());
    }

    #[tokio::test]
    async fn permission_reply_is_session_scoped_and_consumed_once() {
        let root = tempfile::tempdir().unwrap();
        let server = AppServer::new(Some(root.path().to_string_lossy().into_owned()));
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        server
            .pending_approvals
            .lock()
            .unwrap()
            .insert(("s".into(), "call".into()), sender);
        let writer = OutboundWriter::new(tokio::io::sink());
        let request = |session: &str| RpcRequest {
            jsonrpc: "2.0".into(),
            id: RequestId::Number(1),
            method: "permission.respond".into(),
            params: Some(
                serde_json::json!({"sessionId": session, "requestId": "call", "allow": true}),
            ),
        };
        server
            .handle_request(request("wrong"), &writer)
            .await
            .unwrap();
        assert!(receiver.try_recv().is_err());
        server.handle_request(request("s"), &writer).await.unwrap();
        assert!(receiver.try_recv().unwrap());
        assert!(server.pending_approvals.lock().unwrap().is_empty());
        server.handle_request(request("s"), &writer).await.unwrap();
    }

    #[tokio::test]
    async fn disconnect_releases_even_an_unpolled_query_lease() {
        let root = tempfile::tempdir().unwrap();
        let mut server = AppServer::new(Some(root.path().to_string_lossy().into_owned()));
        server.test_wait_for_cancel = true;
        let runtime = server.runtime.clone();
        let input = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"query\",\"params\":{\"session_id\":\"s\",\"prompt\":\"wait\"}}\n";
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            server.run(&input[..], tokio::io::sink()),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(!runtime.is_querying());
    }

    #[tokio::test]
    async fn disconnect_does_not_cancel_a_query_owned_by_another_transport() {
        let root = tempfile::tempdir().unwrap();
        let runtime = Arc::new(GuiRuntime::new(Some(
            root.path().to_string_lossy().into_owned(),
        )));
        let lease = runtime.try_start_query().unwrap();
        let server = AppServer::with_runtime(runtime.clone());
        server.run(&b""[..], tokio::io::sink()).await.unwrap();
        assert!(!lease.token.is_cancelled());
        runtime.end_query_if(lease.id);
    }
}
