use crate::{
    AuthDecision, AuthPolicy, InitializeRequest, InitializeResponse, McpError,
    McpJsonRpcWireNotification, McpJsonRpcWireRequest, McpJsonRpcWireResponse,
    McpMetadataChangeObserver, McpPermissionGate, McpPrompt, McpResource, McpTool, McpToolInfo,
    PromptArgument, ResourceContent, ResourceTemplate, ToolAnnotations, ToolCallResult,
    ToolResultContent, ToolTier, TransportConfig, TransportConnection,
};
use poem_api::reliability::{
    CircuitBreaker, CircuitBreakerConfig, CircuitError, ClassifyError, ErrorClass, RetryPolicy,
};
use poem_i18n::{t, t_with_params};
use poem_protocol::{OutboundAuditChannel, OutboundAuditEvent, record_outbound_audit};
use poem_sandbox::NetworkGuard;
use poem_telemetry::runtime_metrics;
use reqwest::Client;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use tracing::Instrument;

const MCP_BLOCKING_PROVIDER_CONCURRENCY: usize = 32;

pub const SUPPORTED_PROTOCOLS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];
fn configured_protocol(value: Option<&str>) -> Result<&'static str, McpError> {
    let requested = value.unwrap_or("2025-06-18");
    SUPPORTED_PROTOCOLS
        .iter()
        .copied()
        .find(|version| *version == requested)
        .ok_or_else(|| McpError::InvalidInput {
            reason: format!(
                "Unsupported MCP protocol override: {requested}; supported: {}",
                SUPPORTED_PROTOCOLS.join(", ")
            ),
        })
}
fn mcp_protocol_version() -> &'static str {
    configured_protocol(std::env::var("POEMAI_MCP_PROTOCOL_VERSION").ok().as_deref())
        .unwrap_or("2025-06-18")
}

fn mcp_blocking_provider_semaphore() -> Arc<Semaphore> {
    static SEMAPHORE: OnceLock<Arc<Semaphore>> = OnceLock::new();
    Arc::clone(
        SEMAPHORE.get_or_init(|| Arc::new(Semaphore::new(MCP_BLOCKING_PROVIDER_CONCURRENCY))),
    )
}

fn call_tool_result_with_control_blocking<P: McpProvider + ?Sized>(
    provider: Arc<P>,
    name: String,
    input_json: String,
    control: McpRequestControl,
) -> Pin<Box<dyn Future<Output = Result<ToolCallResult, McpError>> + Send + 'static>> {
    Box::pin(async move {
        control.check()?;
        let wait_started = Instant::now();
        let cancellation = control.cancellation_token();
        let semaphore = mcp_blocking_provider_semaphore();
        let acquire = semaphore.acquire_owned();
        let permit = match control.remaining() {
            Some(remaining) => tokio::select! {
                _ = cancellation.cancelled() => {
                    runtime_metrics().record_mcp_blocking_admission_cancelled(
                        wait_started.elapsed().as_secs_f64(),
                    );
                    return Err(McpError::Cancelled);
                },
                result = tokio::time::timeout(remaining, acquire) => {
                    match result {
                        Ok(Ok(permit)) => permit,
                        Ok(Err(_)) => {
                            runtime_metrics().record_mcp_blocking_admission_error(
                                wait_started.elapsed().as_secs_f64(),
                            );
                            return Err(McpError::NotConnected);
                        }
                        Err(_) => {
                            runtime_metrics().record_mcp_blocking_admission_timed_out(
                                wait_started.elapsed().as_secs_f64(),
                            );
                            return Err(McpError::TimedOut);
                        }
                    }
                }
            },
            None => tokio::select! {
                _ = cancellation.cancelled() => {
                    runtime_metrics().record_mcp_blocking_admission_cancelled(
                        wait_started.elapsed().as_secs_f64(),
                    );
                    return Err(McpError::Cancelled);
                },
                result = acquire => match result {
                    Ok(permit) => permit,
                    Err(_) => {
                        runtime_metrics().record_mcp_blocking_admission_error(
                            wait_started.elapsed().as_secs_f64(),
                        );
                        return Err(McpError::NotConnected);
                    }
                },
            },
        };
        runtime_metrics().record_mcp_blocking_admission_ok(wait_started.elapsed().as_secs_f64());
        tracing::debug!(
            wait_ms = wait_started.elapsed().as_millis() as u64,
            concurrency_limit = MCP_BLOCKING_PROVIDER_CONCURRENCY,
            "MCP blocking provider admission acquired"
        );
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let _active = runtime_metrics().mcp_blocking_provider_guard();
            provider.call_tool_result_with_control(&name, &input_json, &control)
        })
        .await
        .map_err(|error| McpError::Io {
            context: "MCP blocking provider task failed".to_string(),
            description: error.to_string(),
        })?
    })
}

impl ClassifyError for McpError {
    fn error_class(&self) -> ErrorClass {
        match self {
            McpError::Io { .. } | McpError::NotConnected | McpError::SessionExpired { .. } => {
                ErrorClass::Transient
            }
            McpError::TimedOut => ErrorClass::Timeout,
            McpError::Cancelled => ErrorClass::Cancelled,
            McpError::OutcomeUnknown { .. }
            | McpError::InvalidInput { .. }
            | McpError::Unauthorized
            | McpError::Parse { .. } => ErrorClass::Permanent,
        }
    }
}

fn validate_tool_input(tool: &McpTool, input_json: &str) -> Result<Value, McpError> {
    let input = serde_json::from_str::<Value>(input_json).map_err(|error| McpError::Parse {
        reason: t_with_params(
            "mcp.registry.parseToolParamsFailed",
            &[("tool", &tool.name), ("error", &error.to_string())],
        ),
    })?;
    let schema =
        serde_json::from_str::<Value>(&tool.input_schema).map_err(|error| McpError::Parse {
            reason: format!(
                "MCP tool '{}' inputSchema is invalid JSON: {error}",
                tool.name
            ),
        })?;
    if poem_protocol::validate_json_schema(&input, &schema).is_ok() {
        return Ok(input);
    }
    let wrapper_is_explicit = schema.get("type").and_then(Value::as_str) == Some("object")
        && schema
            .get("required")
            .and_then(Value::as_array)
            .is_some_and(|required| required.len() == 1 && required[0].as_str() == Some("params"))
        && input
            .as_object()
            .is_some_and(|object| !object.contains_key("params"));
    if wrapper_is_explicit {
        let wrapped = serde_json::json!({ "params": input });
        poem_protocol::validate_json_schema(&wrapped, &schema).map_err(|violations| {
            McpError::InvalidInput {
                reason: format!(
                    "MCP tool '{}' input schema validation failed: {}",
                    tool.name,
                    violations
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            }
        })?;
        return Ok(wrapped);
    }
    let violations = poem_protocol::validate_json_schema(&input, &schema)
        .expect_err("schema validation unexpectedly succeeded");
    Err(McpError::InvalidInput {
        reason: format!(
            "MCP tool '{}' input schema validation failed: {}",
            tool.name,
            violations
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        ),
    })
}

/// 权限检查结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionCheck {
    /// 工具被允许。
    Allowed { reason: String },
    /// 工具被拒绝。
    Denied { reason: String },
    /// 权限未知。
    Unknown,
}

/// 服务器健康状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthStatus {
    /// 服务器健康。
    Healthy,
    /// 服务器降级。
    Degraded { reason: String },
    /// 服务器不健康。
    Unhealthy { reason: String },
    /// 健康状态未知。
    Unknown,
}

/// 已连接 MCP provider 的稳定租约身份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpConnectionIdentity {
    /// 配置中的服务器名称。
    pub server_name: String,
    /// 不包含明文 credential 的连接配置指纹。
    pub fingerprint: String,
    /// 每次重新连接都会递增的代次。
    pub generation: u64,
}

#[derive(Debug, Clone, Default)]
pub struct McpCancellationToken {
    inner: tokio_util::sync::CancellationToken,
}

impl McpCancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.inner.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }

    pub async fn cancelled(&self) {
        self.inner.cancelled().await;
    }
}

#[derive(Debug, Clone, Default)]
pub struct McpRequestControl {
    cancellation: McpCancellationToken,
    deadline: Option<Instant>,
    trace_context: Option<poem_telemetry::trace_context::TraceContext>,
    context_id: Option<String>,
}

impl McpRequestControl {
    pub fn new(cancellation: McpCancellationToken) -> Self {
        Self {
            cancellation,
            deadline: None,
            trace_context: None,
            context_id: None,
        }
    }

    pub fn with_timeout(cancellation: McpCancellationToken, timeout: Duration) -> Self {
        Self {
            cancellation,
            deadline: Some(Instant::now() + timeout),
            trace_context: None,
            context_id: None,
        }
    }

    pub fn with_trace_context(
        mut self,
        trace_context: poem_telemetry::trace_context::TraceContext,
    ) -> Self {
        self.trace_context = Some(trace_context);
        self
    }

    pub fn trace_context(&self) -> Option<&poem_telemetry::trace_context::TraceContext> {
        self.trace_context.as_ref()
    }

    pub fn with_context_id(mut self, context_id: impl Into<String>) -> Self {
        self.context_id = Some(context_id.into());
        self
    }

    pub fn context_id(&self) -> Option<&str> {
        self.context_id.as_deref()
    }

    pub fn cancellation_token(&self) -> McpCancellationToken {
        self.cancellation.clone()
    }

    pub fn remaining(&self) -> Option<Duration> {
        self.deadline
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
    }

    pub fn check(&self) -> Result<(), McpError> {
        if self.cancellation.is_cancelled() {
            return Err(McpError::Cancelled);
        }
        if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Err(McpError::TimedOut);
        }
        Ok(())
    }
}

fn params_with_trace_context(mut params: Value, control: &McpRequestControl) -> Value {
    if control.trace_context().is_none() && control.context_id().is_none() {
        return params;
    }
    let Some(params_object) = params.as_object_mut() else {
        return params;
    };
    let metadata = params_object
        .entry("_meta")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    let Some(metadata_object) = metadata.as_object_mut() else {
        return params;
    };
    if let Some(trace_context) = control.trace_context() {
        metadata_object.insert(
            "traceparent".to_string(),
            Value::String(trace_context.to_traceparent()),
        );
        let tracestate = trace_context.to_tracestate();
        if !tracestate.is_empty() {
            metadata_object.insert("tracestate".to_string(), Value::String(tracestate));
        }
    }
    if let Some(context_id) = control.context_id() {
        metadata_object.insert(
            "contextId".to_string(),
            Value::String(context_id.to_string()),
        );
    }
    params
}
/// MCP Provider trait。
///
/// 该 trait 抽象 MCP 注册表的核心操作，支持 fixture（测试）和真实 MCP 服务器两种后端。
/// Names already observed under this provider's current identity. Reading this
/// catalog must never connect, refresh metadata, perform transport I/O or read a
/// resource. Empty/unknown catalogs require explicit server routing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct McpRoutingCatalog {
    pub tools: Vec<String>,
    pub prompts: Vec<String>,
    pub resources: Vec<String>,
}
pub trait McpProvider: Send + Sync + 'static {
    /// Local cached-content authority. Must not start a server or issue a remote RPC.
    /// None means this adapter cannot authorize later use of cached executable prompts.
    fn cached_content_authority(&self) -> Result<Option<String>, McpError> {
        Ok(None)
    }
    fn routing_catalog(&self) -> McpRoutingCatalog {
        McpRoutingCatalog::default()
    }
    /// Allow lazy adapters to initialize with the caller's cancellation/deadline.
    fn ensure_ready_with_control(&self, control: &McpRequestControl) -> Result<(), McpError> {
        control.check()
    }
    /// 调用 MCP 工具。
    ///
    /// `name` 是工具名称；`input_json` 是输入 JSON；返回值是稳定文本结果。
    fn call_tool(&self, name: &str, input_json: &str) -> Result<String, McpError>;

    fn call_tool_with_control(
        &self,
        name: &str,
        input_json: &str,
        control: &McpRequestControl,
    ) -> Result<String, McpError> {
        let mut mcp_metric_guard = runtime_metrics().mcp_guard();
        if let Err(error) = control.check() {
            match error {
                McpError::Cancelled => mcp_metric_guard.mark_cancelled(),
                McpError::TimedOut => mcp_metric_guard.mark_timed_out(),
                _ => mcp_metric_guard.mark_error(),
            }
            return Err(error);
        }
        let result = self.call_tool(name, input_json);
        if let Err(error) = control.check() {
            match error {
                McpError::Cancelled => mcp_metric_guard.mark_cancelled(),
                McpError::TimedOut => mcp_metric_guard.mark_timed_out(),
                _ => mcp_metric_guard.mark_error(),
            }
            return Err(error);
        }
        match result {
            Ok(result) => {
                mcp_metric_guard.mark_ok();
                Ok(result)
            }
            Err(error) => Err(error),
        }
    }

    /// 调用 MCP 工具并保留协议级结构化结果。
    ///
    /// 默认实现兼容只提供旧文本 API 的 fixture/provider；真实 provider 覆盖该方法，
    /// 以保留 `tools/call` 响应中的 `_meta` 与 `isError`。
    fn call_tool_result_with_control(
        &self,
        name: &str,
        input_json: &str,
        control: &McpRequestControl,
    ) -> Result<ToolCallResult, McpError> {
        self.call_tool_with_control(name, input_json, control)
            .map(ToolCallResult::text)
    }

    fn call_tool_result_with_control_async(
        self: Arc<Self>,
        name: String,
        input_json: String,
        control: McpRequestControl,
    ) -> Pin<Box<dyn Future<Output = Result<ToolCallResult, McpError>> + Send + 'static>> {
        call_tool_result_with_control_blocking(self, name, input_json, control)
    }

    // Default providers check before/after; real transports override for in-flight cancellation.
    fn list_resources_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<McpResource>, McpError> {
        control.check()?;
        let result = self.list_resources();
        control.check()?;
        result
    }
    fn list_resource_templates_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<ResourceTemplate>, McpError> {
        control.check()?;
        let result = self.list_resource_templates();
        control.check()?;
        result
    }
    fn list_prompts_metadata_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<McpPrompt>, McpError> {
        control.check()?;
        let result = self.list_prompts_metadata();
        control.check()?;
        result
    }
    fn read_resource_contents_with_control(
        &self,
        uri: &str,
        control: &McpRequestControl,
    ) -> Result<Vec<ResourceContent>, McpError> {
        control.check()?;
        let result = self.read_resource_contents(uri);
        control.check()?;
        result
    }
    fn get_prompt_with_arguments_with_control(
        &self,
        name: &str,
        arguments: &HashMap<String, String>,
        control: &McpRequestControl,
    ) -> Result<String, McpError> {
        control.check()?;
        let result = self.get_prompt_with_arguments(name, arguments);
        control.check()?;
        result
    }
    /// 读取 MCP 资源。
    ///
    /// `uri` 是资源 URI；返回值是资源文本内容。
    fn read_resource(&self, uri: &str) -> Result<String, McpError>;

    /// 列出 MCP 资源元数据。
    ///
    /// 默认 fail-closed；真实 provider 和 fixture provider 应覆盖该方法。
    fn list_resources(&self) -> Result<Vec<McpResource>, McpError> {
        Err(McpError::InvalidInput {
            reason: t("mcp.providerMissingResourceListCapability").to_string(),
        })
    }

    /// 列出 MCP 资源模板元数据。
    ///
    /// 默认 fail-closed；真实 provider 和 fixture provider 应覆盖该方法。
    fn list_resource_templates(&self) -> Result<Vec<ResourceTemplate>, McpError> {
        Err(McpError::InvalidInput {
            reason: t("mcp.providerMissingResourceTemplateListCapability").to_string(),
        })
    }

    /// 列出 MCP 工具元数据。
    ///
    /// 默认 fail-closed；真实 provider 和 fixture provider 应覆盖该方法。该方法只返回
    /// 服务端声明的 schema 元数据，不执行工具，也不伪造能力。
    fn list_tools_metadata(&self) -> Result<Vec<McpTool>, McpError> {
        Err(McpError::InvalidInput {
            reason: t("mcp.providerMissingToolListCapability").to_string(),
        })
    }
    /// Default providers check boundaries; cooperative providers override to cancel I/O.
    fn list_tools_metadata_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<McpTool>, McpError> {
        control.check()?;
        let tools = self.list_tools_metadata()?;
        control.check()?;
        Ok(tools)
    }

    /// 列出 MCP prompt 元数据。
    ///
    /// 默认 fail-closed；真实 provider 和 fixture provider 应覆盖该方法。调用方可用该
    /// 信息暴露动态 prompt 工具，但实际内容仍需通过 `prompts/get` 获取。
    fn list_prompts_metadata(&self) -> Result<Vec<McpPrompt>, McpError> {
        Err(McpError::InvalidInput {
            reason: t("mcp.providerMissingPromptListCapability").to_string(),
        })
    }

    /// 返回从 initialize 响应中获取的服务端指令。
    ///
    /// 不暴露 initialize 元数据的 provider 返回 `None`；调用方
    /// 不得伪造指令。
    fn server_instructions(&self) -> Option<String> {
        None
    }

    /// 向 MCP 服务器发送单向 JSON-RPC 通知。
    fn send_notification(&self, _method: &str, _params: Value) -> Result<(), McpError> {
        Err(McpError::InvalidInput {
            reason: "MCP provider does not support outbound notifications".to_string(),
        })
    }

    fn send_notification_with_control(
        &self,
        method: &str,
        params: Value,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        control.check()?;
        let result = self.send_notification(method, params);
        control.check()?;
        result
    }

    /// 返回从 initialize 中声明的服务端实验性能力。
    fn experimental_capability(&self, _name: &str) -> Option<Value> {
        None
    }

    /// 读取 MCP 资源完整内容。
    ///
    /// 默认从文本读取结果构造 text content，保持旧 trait 实现可用。
    fn read_resource_contents(&self, uri: &str) -> Result<Vec<ResourceContent>, McpError> {
        let text = self.read_resource(uri)?;
        Ok(vec![ResourceContent {
            uri: uri.to_string(),
            mime_type: Some("text/plain".to_string()),
            text: Some(text),
            blob: None,
        }])
    }

    /// 获取 MCP prompt。
    ///
    /// `name` 是 prompt 名称；返回值是 prompt 模板文本。
    fn get_prompt(&self, name: &str) -> Result<String, McpError>;

    /// 获取带参数的 MCP prompt。
    ///
    /// TS 原版 slash command 会把 `prompts/list` 中声明的参数按名称传入 `prompts/get`。
    /// 默认实现保持旧 trait 兼容；真实 provider 和 fixture provider 覆盖该方法。
    fn get_prompt_with_arguments(
        &self,
        name: &str,
        _arguments: &HashMap<String, String>,
    ) -> Result<String, McpError> {
        self.get_prompt(name)
    }

    /// Full MCP prompts/get result, preserving message roles and content blocks.
    fn get_prompt_result_with_control(
        &self,
        _name: &str,
        _arguments: &HashMap<String, String>,
        control: &McpRequestControl,
    ) -> Result<Value, McpError> {
        control.check()?;
        Err(McpError::InvalidInput {
            reason: "MCP provider does not support structured prompt results".into(),
        })
    }

    // ═══════════════════════════════════════════════════════════════════════
    // 新增 v2.0 方法（可选，有默认实现）
    // ═══════════════════════════════════════════════════════════════════════

    /// 获取详细工具信息（双身份）。
    ///
    /// 返回包含原始名称和显示名称的工具信息。
    fn get_tool_info(&self, name: &str) -> Option<McpToolInfo> {
        // 默认：从基础工具转换
        self.list_tools_metadata()
            .ok()?
            .iter()
            .find(|t| t.name == name)
            .map(|t| McpToolInfo::from_basic_tool("unknown", t.clone()))
    }

    /// 检查工具权限（不执行）。
    ///
    /// 用于权限预检查。
    fn check_permission(&self, _tool_name: &str) -> PermissionCheck {
        // 默认：权限未知
        PermissionCheck::Unknown
    }

    /// 获取服务器能力。
    fn get_capabilities(&self) -> Option<crate::ServerCapabilities> {
        None
    }

    /// 健康检查。
    fn health_check(&self) -> Result<HealthStatus, McpError> {
        Ok(HealthStatus::Unknown)
    }

    /// 预热连接（异步准备）。
    fn prewarm(&self) -> Result<(), McpError> {
        Ok(())
    }

    /// 优雅关闭。
    fn shutdown(&self) -> Result<(), McpError> {
        Ok(())
    }

    /// 服务器名称。
    fn server_name(&self) -> Option<&str> {
        None
    }

    /// 返回当前 provider lease 的稳定连接身份。
    fn connection_identity(&self) -> Option<McpConnectionIdentity> {
        None
    }
}

/// Fixture MCP Provider。
///
/// 该 provider 包装 McpRegistry，用于离线测试和本地 fixture。
#[derive(Debug, Clone)]
pub struct FixtureMcpProvider {
    /// MCP 注册表。
    pub registry: McpRegistry,
}

/// 未配置 MCP Provider。
///
/// 生产默认路径使用该 provider fail-closed，避免把 fixture MCP 能力误报为真实服务器。
#[derive(Debug, Clone)]
pub struct UnconfiguredMcpProvider;

impl Default for UnconfiguredMcpProvider {
    fn default() -> Self {
        Self
    }
}

impl McpProvider for UnconfiguredMcpProvider {
    /// 调用 MCP 工具时返回未配置错误。
    fn call_tool(&self, name: &str, _input_json: &str) -> Result<String, McpError> {
        Err(McpError::InvalidInput {
            reason: t_with_params("mcp.toolNeedsRealProvider", &[("name", name)]),
        })
    }

    /// 读取 MCP 资源时返回未配置错误。
    fn read_resource(&self, uri: &str) -> Result<String, McpError> {
        Err(McpError::InvalidInput {
            reason: t_with_params("mcp.resourceNeedsRealProvider", &[("uri", uri)]),
        })
    }

    /// 列出 MCP 资源时返回未配置错误。
    fn list_resources(&self) -> Result<Vec<McpResource>, McpError> {
        Err(McpError::InvalidInput {
            reason: t("mcp.resourceListNeedsRealProvider"),
        })
    }

    /// 列出 MCP 资源模板时返回未配置错误。
    fn list_resource_templates(&self) -> Result<Vec<ResourceTemplate>, McpError> {
        Err(McpError::InvalidInput {
            reason: t("mcp.resourceTemplateListNeedsRealProvider"),
        })
    }

    /// 列出 MCP 工具元数据时返回未配置错误。
    fn list_tools_metadata(&self) -> Result<Vec<McpTool>, McpError> {
        Err(McpError::InvalidInput {
            reason: t("mcp.toolListNeedsRealProvider"),
        })
    }

    /// 列出 MCP prompt 元数据时返回未配置错误。
    fn list_prompts_metadata(&self) -> Result<Vec<McpPrompt>, McpError> {
        Err(McpError::InvalidInput {
            reason: t("mcp.promptListNeedsRealProvider"),
        })
    }

    /// 获取 MCP prompt 时返回未配置错误。
    fn get_prompt(&self, name: &str) -> Result<String, McpError> {
        Err(McpError::InvalidInput {
            reason: t_with_params("mcp.promptNeedsRealProvider", &[("name", name)]),
        })
    }
}

impl FixtureMcpProvider {
    /// 创建 Fixture MCP Provider。
    ///
    /// `registry` 是 MCP 注册表；返回值是 fixture provider。
    pub fn new(registry: McpRegistry) -> Self {
        Self { registry }
    }
}

impl McpProvider for FixtureMcpProvider {
    fn routing_catalog(&self) -> McpRoutingCatalog {
        McpRoutingCatalog {
            tools: self.registry.tools.iter().map(|v| v.name.clone()).collect(),
            prompts: self
                .registry
                .prompts
                .iter()
                .map(|v| v.name.clone())
                .collect(),
            resources: self
                .registry
                .resources
                .iter()
                .map(|v| v.uri.clone())
                .collect(),
        }
    }

    /// 调用 MCP 工具（委托给 registry）。
    fn call_tool(&self, name: &str, input_json: &str) -> Result<String, McpError> {
        self.registry.call_tool(name, input_json)
    }

    /// 读取 MCP 资源（委托给 registry）。
    fn read_resource(&self, uri: &str) -> Result<String, McpError> {
        self.registry.read_resource(uri)
    }

    /// 列出 MCP 资源（委托给 registry）。
    fn list_resources(&self) -> Result<Vec<McpResource>, McpError> {
        Ok(self.registry.resources.clone())
    }

    /// 列出 MCP 资源模板（委托给 registry）。
    fn list_resource_templates(&self) -> Result<Vec<ResourceTemplate>, McpError> {
        Ok(self.registry.resource_templates.clone())
    }

    /// 列出 MCP 工具元数据（委托给 registry）。
    fn list_tools_metadata(&self) -> Result<Vec<McpTool>, McpError> {
        Ok(self.registry.tools.clone())
    }

    /// 列出 MCP prompt 元数据（委托给 registry）。
    fn list_prompts_metadata(&self) -> Result<Vec<McpPrompt>, McpError> {
        Ok(self.registry.prompts.clone())
    }

    /// 读取 MCP 资源完整内容（委托给 registry）。
    fn read_resource_contents(&self, uri: &str) -> Result<Vec<ResourceContent>, McpError> {
        self.registry
            .resources
            .iter()
            .find(|resource| resource.uri == uri)
            .map(|resource| vec![resource.to_content()])
            .ok_or_else(|| McpError::InvalidInput {
                reason: t_with_params("mcp.resourceNotFound", &[("uri", uri)]),
            })
    }

    /// 获取 MCP prompt（委托给 registry）。
    fn get_prompt(&self, name: &str) -> Result<String, McpError> {
        self.registry.get_prompt(name)
    }

    /// 获取带参数 MCP prompt（委托给 registry 模板渲染）。
    fn get_prompt_with_arguments(
        &self,
        name: &str,
        arguments: &HashMap<String, String>,
    ) -> Result<String, McpError> {
        self.registry.get_prompt_with_arguments(name, arguments)
    }

    // ── 新增 v2.0 方法 ────────────────────────────────

    fn get_tool_info(&self, name: &str) -> Option<McpToolInfo> {
        self.registry
            .tools
            .iter()
            .find(|t| t.name == name)
            .map(|t| McpToolInfo::from_basic_tool("fixture", t.clone()))
    }

    fn check_permission(&self, tool_name: &str) -> PermissionCheck {
        match self
            .registry
            .permission_gate
            .require_tool_allowed(tool_name)
        {
            Ok(()) => PermissionCheck::Allowed {
                reason: t_with_params("mcp.toolInAllowList", &[("tool", tool_name)]),
            },
            Err(_) => PermissionCheck::Denied {
                reason: t_with_params("mcp.toolRejectedByPermissionGate", &[("tool", tool_name)]),
            },
        }
    }

    fn health_check(&self) -> Result<HealthStatus, McpError> {
        Ok(HealthStatus::Healthy)
    }

    fn server_name(&self) -> Option<&str> {
        Some("fixture")
    }
}

/// Runtime policy checked before local server launch and every RPC.
pub trait StdioExecutionGuard: Send + Sync + std::fmt::Debug {
    /// 纯检查：不得有任何交互（后台监视线程也会调用）。
    fn check(&self) -> Result<(), McpError>;
    /// 启动/调用前的检查：允许守卫在此向用户请求授权（例如弹窗）。默认等同于 `check`。
    fn check_or_prompt(&self) -> Result<(), McpError> {
        self.check()
    }
}

/// 真实 MCP Provider。
///
/// 该 provider 通过 transport 层连接真实 MCP 服务器。
/// 支持 stdio、SSE 和 HTTP 传输方式。
#[derive(Debug)]
pub struct RealMcpProvider {
    /// 服务器端点 URL 或命令。
    pub endpoint: String,
    /// stdio 传输参数。
    pub args: Vec<String>,
    /// stdio 传输环境变量。
    pub env: HashMap<String, String>,
    /// stdio 子进程工作目录。
    pub working_directory: Option<String>,
    /// 传输类型。
    pub transport_type: TransportType,
    /// 远程 HTTP/SSE 请求头。
    pub headers: HashMap<String, String>,
    /// 远程 MCP 连接使用的网络沙箱门控。
    pub network_guard: Option<NetworkGuard>,
    pub stdio_execution_guard: Option<Arc<dyn StdioExecutionGuard>>,
    /// Observer propagated into every transport connection so server-authored
    /// list-changed notifications invalidate controller metadata caches.
    pub metadata_change_observer: Option<McpMetadataChangeObserver>,
    /// Observer for arbitrary server-authored notifications.
    pub notification_observer: Option<crate::McpNotificationObserver>,
    /// Frontend-owned runtime for server-to-client elicitation requests.
    pub elicitation_runtime: Option<crate::SharedMcpElicitationRuntime>,
    /// Stable configured server name exposed to elicitation UI and hooks.
    pub elicitation_server_name: Option<String>,
    /// 连接状态。
    connected: bool,
    /// 已缓存的工具列表。
    cached_tools: Vec<McpTool>,
    /// 已缓存的资源列表。
    cached_resources: Vec<McpResource>,
    /// 已缓存的资源模板列表。
    cached_resource_templates: Vec<ResourceTemplate>,
    /// 已缓存的 prompt 列表。
    cached_prompts: Vec<McpPrompt>,
    /// 已缓存的 initialize 结果。
    cached_init_result: Option<serde_json::Value>,
    negotiated_protocol: Mutex<Option<String>>,
    /// Transport request/connect timeout used by startup and active calls.
    timeout: Duration,
    /// 已建立的 transport 连接。
    ///
    /// McpProvider trait 使用 `&self` 调用；这里通过 mutex 保护真实 stdio 子进程连接，
    /// 避免每次工具调用都重启 MCP server。
    connection: Arc<Mutex<Option<TransportConnection>>>,
    async_http_client: Client,
    async_request_id: AtomicU64,
    /// Streamable HTTP session expiry recovery is single-flight per provider.
    http_reinitialize_lock: tokio::sync::Mutex<()>,
    sync_reconnect_lock: std::sync::RwLock<()>,
    sync_reconnect_epoch: AtomicU64,
    retry_policy: RetryPolicy,
    circuit_breaker: CircuitBreaker,
}

/// 传输类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportType {
    /// 标准输入输出（本地进程）。
    Stdio,
    /// Server-Sent Events（HTTP 长连接）。
    Sse,
    /// HTTP Streamable（HTTP 请求/响应）。
    Http,
}

impl RealMcpProvider {
    /// 创建真实 MCP Provider。
    ///
    /// `endpoint` 是 MCP 服务器端点 URL 或命令；`transport_type` 是传输类型。
    pub fn new(endpoint: impl Into<String>, transport_type: TransportType) -> Self {
        Self {
            endpoint: endpoint.into(),
            args: Vec::new(),
            env: HashMap::new(),
            working_directory: None,
            transport_type,
            headers: HashMap::new(),
            network_guard: None,
            stdio_execution_guard: None,
            metadata_change_observer: None,
            notification_observer: None,
            elicitation_runtime: None,
            elicitation_server_name: None,
            connected: false,
            cached_tools: Vec::new(),
            cached_resources: Vec::new(),
            cached_resource_templates: Vec::new(),
            cached_prompts: Vec::new(),
            cached_init_result: None,
            negotiated_protocol: Mutex::new(None),
            timeout: Duration::from_secs(30),
            connection: Arc::new(Mutex::new(None)),
            // MCP HTTP endpoints may be local loopback services (including
            // Agent test fixtures and desktop bridges). Do not let inherited
            // system proxy variables route those requests through an HTTP
            // gateway, which turns a healthy local server into a misleading
            // 502 response. Remote endpoints still use the configured
            // NetworkGuard and explicit request headers below.
            async_http_client: crate::transport_network::checked_http_builder(
                Client::builder().no_proxy(),
                None,
            )
            .build()
            .expect("MCP HTTP client construction must succeed"),
            async_request_id: AtomicU64::new(1),
            http_reinitialize_lock: tokio::sync::Mutex::new(()),
            sync_reconnect_lock: std::sync::RwLock::new(()),
            sync_reconnect_epoch: AtomicU64::new(0),
            retry_policy: RetryPolicy::default(),
            circuit_breaker: CircuitBreaker::new(CircuitBreakerConfig::default())
                .expect("default MCP circuit breaker config must be valid"),
        }
    }

    fn request_headers(&self) -> HashMap<String, String> {
        let mut headers = self.headers.clone();
        headers.retain(|key, _| !key.eq_ignore_ascii_case("MCP-Protocol-Version"));
        let version = self
            .negotiated_protocol
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_else(|| mcp_protocol_version().into());
        headers.insert("MCP-Protocol-Version".into(), version);
        headers
    }
    fn accept_protocol(&self, result: &Value) -> Result<(), McpError> {
        let version = result
            .get("protocolVersion")
            .and_then(Value::as_str)
            .ok_or_else(|| McpError::InvalidInput {
                reason: "MCP initialize response is missing protocolVersion".into(),
            })?;
        if !SUPPORTED_PROTOCOLS.contains(&version) {
            return Err(McpError::InvalidInput {
                reason: format!(
                    "Unsupported negotiated MCP protocol: {version}; supported: {}",
                    SUPPORTED_PROTOCOLS.join(", ")
                ),
            });
        }
        *self
            .negotiated_protocol
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(version.into());
        if let Some(connection) = self
            .connection
            .lock()
            .map_err(|_| McpError::NotConnected)?
            .as_mut()
        {
            connection.set_protocol_version(version);
        }
        Ok(())
    }
    fn lock_sync_reconnect(
        &self,
        control: &McpRequestControl,
    ) -> Result<std::sync::RwLockWriteGuard<'_, ()>, McpError> {
        loop {
            control.check()?;
            match self.sync_reconnect_lock.try_write() {
                Ok(guard) => return Ok(guard),
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(std::sync::TryLockError::Poisoned(_)) => return Err(McpError::NotConnected),
            }
        }
    }
    fn lock_sync_request(
        &self,
        control: &McpRequestControl,
    ) -> Result<std::sync::RwLockReadGuard<'_, ()>, McpError> {
        loop {
            control.check()?;
            match self.sync_reconnect_lock.try_read() {
                Ok(guard) => return Ok(guard),
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(std::sync::TryLockError::Poisoned(_)) => return Err(McpError::NotConnected),
            }
        }
    }
    fn clear_reconnect_transport(&self) {
        *self
            .negotiated_protocol
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(mut connection) = self
            .connection
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = connection.close();
        }
    }
    fn initialize_reconnected_transport(
        &self,
        context: &str,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        let result = (|| {
            control.check()?;
            let response=self.send_wire_request_with_control("initialize",json!({
                "protocolVersion":mcp_protocol_version(),"capabilities":self.client_capabilities(),
                "clientInfo":{"name":"PoemAI Rust","version":env!("CARGO_PKG_VERSION")}
            }),control)?;
            self.accept_reconnect_response(response, context)?;
            control.check()?;
            self.send_initialized_notification(control)?;
            Ok(())
        })();
        if result.is_err() {
            self.clear_reconnect_transport();
        }
        result
    }
    fn accept_reconnect_response(
        &self,
        response: McpJsonRpcWireResponse,
        context: &str,
    ) -> Result<(), McpError> {
        let result = Self::response_result(response, context)
            .and_then(|initialized| self.accept_protocol(&initialized));
        if result.is_err() {
            self.clear_reconnect_transport();
        }
        result
    }
    /// 创建 stdio 传输的 MCP Provider。
    pub fn stdio(command: impl Into<String>) -> Self {
        Self::new(command, TransportType::Stdio)
    }

    /// 创建带参数的 stdio 传输 MCP Provider。
    pub fn stdio_with_args(command: impl Into<String>, args: Vec<String>) -> Self {
        let mut provider = Self::stdio(command);
        provider.args = args;
        provider
    }

    /// 创建带参数和环境变量的 stdio 传输 MCP Provider。
    pub fn stdio_with_args_and_env(
        command: impl Into<String>,
        args: Vec<String>,
        env: HashMap<String, String>,
    ) -> Self {
        let mut provider = Self::stdio_with_args(command, args);
        provider.env = env;
        provider
    }

    pub fn with_working_directory(mut self, directory: impl Into<String>) -> Self {
        self.working_directory = Some(directory.into());
        self
    }

    /// 创建 SSE 传输的 MCP Provider。
    pub fn sse(url: impl Into<String>) -> Self {
        Self::new(url, TransportType::Sse)
    }

    /// 创建 HTTP 传输的 MCP Provider。
    pub fn http(url: impl Into<String>) -> Self {
        Self::new(url, TransportType::Http)
    }

    /// 设置远程 HTTP/SSE 请求头。
    pub fn with_headers(mut self, headers: HashMap<String, String>) -> Self {
        self.headers = headers;
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout.max(Duration::from_millis(1));
        self
    }
    /// 设置远程 MCP 连接使用的网络沙箱门控。
    pub fn with_network_guard(mut self, network_guard: NetworkGuard) -> Self {
        self.async_http_client = crate::transport_network::checked_http_builder(
            Client::builder().no_proxy(),
            Some(&network_guard),
        )
        .build()
        .expect("MCP HTTP client construction must succeed");
        self.network_guard = Some(network_guard);
        self
    }

    pub fn with_metadata_change_observer(mut self, observer: McpMetadataChangeObserver) -> Self {
        self.metadata_change_observer = Some(observer);
        self
    }

    pub fn set_metadata_change_observer(&mut self, observer: McpMetadataChangeObserver) {
        self.metadata_change_observer = Some(observer);
    }

    pub fn with_notification_observer(mut self, observer: crate::McpNotificationObserver) -> Self {
        self.notification_observer = Some(observer);
        self
    }

    pub fn set_notification_observer(&mut self, observer: crate::McpNotificationObserver) {
        self.notification_observer = Some(observer);
    }

    /// Attach the frontend elicitation runtime used during all subsequent requests.
    pub fn with_elicitation_runtime(
        mut self,
        server_name: impl Into<String>,
        runtime: crate::SharedMcpElicitationRuntime,
    ) -> Self {
        self.elicitation_server_name = Some(server_name.into());
        self.elicitation_runtime = Some(runtime);
        self
    }

    fn client_capabilities(&self) -> Value {
        if self.elicitation_runtime.is_some() {
            json!({ "elicitation": {} })
        } else {
            json!({})
        }
    }

    fn with_transport_observers(&self, mut config: TransportConfig) -> TransportConfig {
        if let Some(observer) = self.metadata_change_observer.clone() {
            config = config.with_metadata_change_callback(observer);
        }
        if let Some(observer) = self.notification_observer.clone() {
            config = config.with_notification_callback(observer);
        }
        config
    }

    fn remote_transport_config(&self) -> TransportConfig {
        let config = match self.transport_type {
            TransportType::Sse => {
                TransportConfig::sse(self.endpoint.clone()).with_timeout(self.timeout)
            }
            TransportType::Http => {
                TransportConfig::streamable_http(self.endpoint.clone()).with_timeout(self.timeout)
            }
            TransportType::Stdio => {
                tracing::warn!(
                    "MCPConfig.remote_transport_config: Stdio transport has no remote config; returning Sse fallback with endpoint={}",
                    self.endpoint
                );
                TransportConfig::sse(self.endpoint.clone()).with_timeout(self.timeout)
            }
        };
        let config = self
            .request_headers()
            .iter()
            .fold(config, |config, (key, value)| {
                config.with_header(key.clone(), value.clone())
            });
        let config = match self.network_guard.clone() {
            Some(network_guard) => config.with_network_guard(network_guard),
            None => config,
        };
        self.with_transport_observers(config)
    }

    /// 连接到 MCP 服务器。
    ///
    /// 发送 initialize 请求并缓存服务器 capabilities。
    pub fn with_stdio_execution_guard(mut self, guard: Arc<dyn StdioExecutionGuard>) -> Self {
        self.stdio_execution_guard = Some(guard.clone());
        if self.transport_type == TransportType::Stdio {
            let weak_connection = Arc::downgrade(&self.connection);
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(500));
                    let Some(connection) = weak_connection.upgrade() else {
                        break;
                    };
                    let active = connection
                        .try_lock()
                        .map(|slot| slot.is_some())
                        .unwrap_or(false);
                    if active && guard.check().is_err() {
                        if let Ok(mut slot) = connection.try_lock() {
                            if let Some(mut connection) = slot.take() {
                                let _ = connection.close();
                            }
                        }
                    }
                }
            });
        }
        self
    }

    fn check_stdio_execution(&self) -> Result<(), McpError> {
        if self.transport_type == TransportType::Stdio {
            if let Some(guard) = &self.stdio_execution_guard {
                if let Err(error) = guard.check_or_prompt() {
                    if let Ok(mut slot) = self.connection.lock() {
                        if let Some(mut connection) = slot.take() {
                            let _ = connection.close();
                        }
                    }
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    pub fn connect(&mut self) -> Result<(), McpError> {
        configured_protocol(std::env::var("POEMAI_MCP_PROTOCOL_VERSION").ok().as_deref())?;
        self.check_stdio_execution()?;
        // 根据传输类型建立连接
        match self.transport_type {
            TransportType::Stdio => {
                // stdio 传输：验证命令可执行
                if self.endpoint.is_empty() {
                    return Err(McpError::InvalidInput {
                        reason: t("mcp.stdioCommandEmpty").to_string(),
                    });
                }
                let config = self.env.iter().fold(
                    TransportConfig::stdio(self.endpoint.clone())
                        .with_args(self.args.clone())
                        .with_timeout(self.timeout),
                    |config, (key, value)| config.with_env(key, value),
                );
                let config = if let Some(directory) = self.working_directory.as_deref() {
                    config.with_working_directory(directory)
                } else {
                    config
                };
                let mut connection =
                    TransportConnection::new(self.with_transport_observers(config));
                connection.connect()?;
                *self.connection.lock().map_err(|_| McpError::InvalidInput {
                    reason: t("mcp.stdioConnectionLockCorrupted").to_string(),
                })? = Some(connection);
            }
            TransportType::Sse | TransportType::Http => {
                if !self.endpoint.starts_with("http://") && !self.endpoint.starts_with("https://") {
                    return Err(McpError::InvalidInput {
                        reason: t_with_params(
                            "mcp.registry.invalidServerUrl",
                            &[("url", &self.endpoint)],
                        ),
                    });
                }
                let mut connection = TransportConnection::new(self.remote_transport_config());
                connection.connect()?;
                *self.connection.lock().map_err(|_| McpError::InvalidInput {
                    reason: t("mcp.remoteConnectionLockCorrupted").to_string(),
                })? = Some(connection);
            }
        }
        self.connected = true;
        if let Err(error) = self.initialize_and_cache_remote_capabilities() {
            self.disconnect();
            return Err(error);
        }
        Ok(())
    }

    pub fn connect_with_control(&mut self, control: &McpRequestControl) -> Result<(), McpError> {
        configured_protocol(std::env::var("POEMAI_MCP_PROTOCOL_VERSION").ok().as_deref())?;
        self.check_stdio_execution()?;
        control.check()?;
        match self.transport_type {
            TransportType::Stdio => {
                if self.endpoint.is_empty() {
                    return Err(McpError::InvalidInput {
                        reason: t("mcp.stdioCommandEmpty").to_string(),
                    });
                }
                let config = self.env.iter().fold(
                    TransportConfig::stdio(self.endpoint.clone())
                        .with_args(self.args.clone())
                        .with_timeout(self.timeout),
                    |config, (key, value)| config.with_env(key, value),
                );
                let config = if let Some(directory) = self.working_directory.as_deref() {
                    config.with_working_directory(directory)
                } else {
                    config
                };
                let mut connection =
                    TransportConnection::new(self.with_transport_observers(config));
                connection.connect()?;
                *self.connection.lock().map_err(|_| McpError::InvalidInput {
                    reason: t("mcp.stdioConnectionLockCorrupted").to_string(),
                })? = Some(connection);
            }
            TransportType::Sse | TransportType::Http => {
                if !self.endpoint.starts_with("http://") && !self.endpoint.starts_with("https://") {
                    return Err(McpError::InvalidInput {
                        reason: t_with_params(
                            "mcp.registry.invalidServerUrl",
                            &[("url", &self.endpoint)],
                        ),
                    });
                }
                if let Some(network_guard) = self.network_guard.as_ref() {
                    network_guard
                        .check_url(&self.endpoint)
                        .map_err(|error| McpError::Io {
                            context: t("mcp.connectingHttpSse").to_string(),
                            description: t_with_params(
                                "mcp.registry.sandboxDenied",
                                &[("error", &error.to_string())],
                            ),
                        })?;
                }
                let mut connection = TransportConnection::new(self.remote_transport_config());
                connection.connect()?;
                *self.connection.lock().map_err(|_| McpError::InvalidInput {
                    reason: t("mcp.remoteConnectionLockCorrupted").to_string(),
                })? = Some(connection);
            }
        }
        self.connected = true;
        if let Err(error) = self.initialize_and_cache_remote_capabilities_with_control(control) {
            self.disconnect();
            return Err(error);
        }
        control.check()
    }

    pub async fn connect_sse_with_control_async(
        &mut self,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        configured_protocol(std::env::var("POEMAI_MCP_PROTOCOL_VERSION").ok().as_deref())?;
        if self.transport_type != TransportType::Sse {
            return Err(McpError::InvalidInput {
                reason: "async SSE connect requires SSE transport".to_string(),
            });
        }
        if !self.endpoint.starts_with("http://") && !self.endpoint.starts_with("https://") {
            return Err(McpError::InvalidInput {
                reason: t_with_params("mcp.registry.invalidServerUrl", &[("url", &self.endpoint)]),
            });
        }
        self.check_async_remote_url(&t("mcp.connectingSse"))?;
        control.check()?;
        let connection = Self::run_with_control(
            control,
            TransportConnection::connect_sse_on_current_runtime(self.remote_transport_config()),
        )
        .await?;
        *self.connection.lock().map_err(|_| McpError::InvalidInput {
            reason: t("mcp.sseConnectionLockCorrupted").to_string(),
        })? = Some(connection);
        self.connected = true;
        if let Err(error) = self
            .initialize_and_cache_sse_capabilities_async(control)
            .await
        {
            self.disconnect();
            return Err(error);
        }
        Ok(())
    }
    /// 断开连接。
    pub fn disconnect(&mut self) {
        self.connected = false;
        if let Ok(mut connection) = self.connection.lock()
            && let Some(mut connection) = connection.take()
        {
            let _ = connection.close();
        }
        self.cached_tools.clear();
        self.cached_resources.clear();
        self.cached_resource_templates.clear();
        self.cached_prompts.clear();
        self.cached_init_result = None;
    }

    /// 是否已连接。
    pub fn is_connected(&self) -> bool {
        self.connected
            && self
                .connection
                .lock()
                .map(|connection| {
                    connection
                        .as_ref()
                        .map(TransportConnection::is_connected)
                        .unwrap_or(false)
                })
                .unwrap_or(false)
    }

    /// 缓存工具列表。
    pub fn set_cached_tools(&mut self, tools: Vec<McpTool>) {
        self.cached_tools = tools;
    }

    /// 缓存资源列表。
    pub fn set_cached_resources(&mut self, resources: Vec<McpResource>) {
        self.cached_resources = resources;
    }

    /// 缓存资源模板列表。
    pub fn set_cached_resource_templates(&mut self, templates: Vec<ResourceTemplate>) {
        self.cached_resource_templates = templates;
    }

    /// 缓存 prompt 列表。
    pub fn set_cached_prompts(&mut self, prompts: Vec<McpPrompt>) {
        self.cached_prompts = prompts;
    }

    /// 检查连接状态，未连接时返回错误。
    fn require_connected(&self) -> Result<(), McpError> {
        self.check_stdio_execution()?;
        if !self.is_connected() {
            return Err(McpError::InvalidInput {
                reason: t("mcp.providerNotConnected").to_string(),
            });
        }
        Ok(())
    }

    fn require_connected_with_control(&self, control: &McpRequestControl) -> Result<(), McpError> {
        self.check_stdio_execution()?;
        loop {
            control.check()?;
            match self.connection.try_lock() {
                Ok(connection) => {
                    return if self.connected
                        && connection
                            .as_ref()
                            .is_some_and(TransportConnection::is_connected)
                    {
                        Ok(())
                    } else {
                        Err(McpError::InvalidInput {
                            reason: t("mcp.providerNotConnected").to_string(),
                        })
                    };
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    return Err(McpError::InvalidInput {
                        reason: t("mcp.transportConnectionLockCorrupted").to_string(),
                    });
                }
            }
        }
    }

    /// 解析工具参数 JSON。
    fn parse_tool_arguments(input_json: &str) -> Result<Value, McpError> {
        serde_json::from_str::<Value>(input_json).map_err(|error| McpError::Parse {
            reason: t_with_params(
                "mcp.registry.parseToolParamsFailedSimple",
                &[("error", &error.to_string())],
            ),
        })
    }

    fn check_async_remote_url(&self, context: &str) -> Result<(), McpError> {
        if !self.endpoint.starts_with("http://") && !self.endpoint.starts_with("https://") {
            return Err(McpError::InvalidInput {
                reason: t_with_params("mcp.registry.invalidServerUrl", &[("url", &self.endpoint)]),
            });
        }
        if let Some(network_guard) = self.network_guard.as_ref() {
            network_guard
                .check_url(&self.endpoint)
                .map_err(|error| McpError::Io {
                    context: t_with_params("mcp.contextRejectedBySandbox", &[("context", context)]),
                    description: error.to_string(),
                })?;
        }
        Ok(())
    }

    async fn run_with_control<T, F>(control: &McpRequestControl, future: F) -> Result<T, McpError>
    where
        F: Future<Output = Result<T, McpError>>,
    {
        control.check()?;
        let cancellation = control.cancellation_token();
        match control.remaining() {
            Some(remaining) => tokio::select! {
                _ = cancellation.cancelled() => Err(McpError::Cancelled),
                result = tokio::time::timeout(remaining, future) => {
                    result.map_err(|_| McpError::TimedOut)?
                }
            },
            None => tokio::select! {
                _ = cancellation.cancelled() => Err(McpError::Cancelled),
                result = future => result,
            },
        }
    }

    async fn sleep_with_control(
        control: &McpRequestControl,
        delay: Duration,
    ) -> Result<(), McpError> {
        Self::run_with_control(control, async move {
            tokio::time::sleep(delay).await;
            Ok(())
        })
        .await
    }

    async fn send_async_http_wire_request(
        &self,
        method: &str,
        params: Value,
        control: &McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        self.check_async_remote_url(&t_with_params(
            "mcp.registry.sendMethodRequest",
            &[("method", method)],
        ))?;
        control.check()?;
        let request_id = self.async_request_id.fetch_add(1, Ordering::SeqCst);
        let params = params_with_trace_context(params, control);
        let wire_request = McpJsonRpcWireRequest::new(request_id.to_string(), method, Some(params));
        let target_id = wire_request.id.as_stable_string();
        let message_json =
            serde_json::to_string(&wire_request).map_err(|error| McpError::Parse {
                reason: t_with_params(
                    "mcp.registry.serializeRequestFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
        let session_state = {
            let guard = self.connection.lock().map_err(|_| McpError::InvalidInput {
                reason: "MCP HTTP connection lock poisoned".to_string(),
            })?;
            guard
                .as_ref()
                .ok_or(McpError::NotConnected)?
                .http_session_state()
        };
        let session_id = if method == "initialize" {
            None
        } else {
            session_state
                .lock()
                .map_err(|_| McpError::InvalidInput {
                    reason: "MCP HTTP session lock poisoned".to_string(),
                })?
                .clone()
        };
        let mut request = self
            .async_http_client
            .post(&self.endpoint)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        for (key, value) in &self.request_headers() {
            request = request.header(key, value);
        }
        if let Some(session_id) = &session_id {
            request = request.header(crate::transport::MCP_SESSION_ID_HEADER, session_id);
        }
        let response = Self::run_with_control(control, async move {
            request
                .body(message_json)
                .send()
                .await
                .map_err(|error| McpError::Io {
                    context: t("mcp.sendHttpRequestFailed").to_string(),
                    description: error.to_string(),
                })
        })
        .await?;
        let status = response.status();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let response_session_id = response
            .headers()
            .get(crate::transport::MCP_SESSION_ID_HEADER)
            .map(|value| {
                value
                    .to_str()
                    .map(str::to_owned)
                    .map_err(|error| McpError::Parse {
                        reason: t_with_params(
                            "mcp.registry.parseSessionIdFailed",
                            &[("error", &error.to_string())],
                        ),
                    })
            })
            .transpose()?;
        if status.is_success()
            && let Some(response_session_id) = response_session_id
        {
            *session_state.lock().map_err(|_| McpError::InvalidInput {
                reason: "MCP HTTP session lock poisoned".to_string(),
            })? = Some(response_session_id);
        }
        let body = Self::run_with_control(control, async move {
            response.text().await.map_err(|error| McpError::Io {
                context: t("mcp.readHttpResponseFailed").to_string(),
                description: error.to_string(),
            })
        })
        .await?;
        if !status.is_success() {
            if status == reqwest::StatusCode::NOT_FOUND
                && let Some(message) = crate::transport::session_expired_message(&body)
            {
                let mut current_session =
                    session_state.lock().map_err(|_| McpError::InvalidInput {
                        reason: "MCP HTTP session lock poisoned".to_string(),
                    })?;
                if *current_session == session_id {
                    *current_session = None;
                }
                return Err(McpError::SessionExpired { message });
            }
            return Err(McpError::Io {
                context: t("mcp.httpRequestReturnedError").to_string(),
                description: format!("HTTP {status}: {body}"),
            });
        }
        if crate::transport::is_sse_event_stream_response(&content_type, &body) {
            return crate::transport::parse_sse_jsonrpc_response_body(&body, &target_id, "HTTP");
        }
        serde_json::from_str(&body).map_err(|error| McpError::Parse {
            reason: t_with_params(
                "mcp.registry.parseResponseFailed",
                &[("error", &error.to_string())],
            ),
        })
    }

    async fn send_async_http_notification(
        &self,
        method: &str,
        params: Value,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        self.check_async_remote_url(&t_with_params(
            "mcp.registry.sendMethodRequest",
            &[("method", method)],
        ))?;
        control.check()?;
        let notification = McpJsonRpcWireNotification::new(
            method,
            Some(params_with_trace_context(params, control)),
        );
        let message_json =
            serde_json::to_string(&notification).map_err(|error| McpError::Parse {
                reason: t_with_params(
                    "mcp.registry.serializeRequestFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
        let session_state = {
            let guard = self.connection.lock().map_err(|_| McpError::InvalidInput {
                reason: "MCP HTTP connection lock poisoned".to_string(),
            })?;
            guard
                .as_ref()
                .ok_or(McpError::NotConnected)?
                .http_session_state()
        };
        let session_id = session_state
            .lock()
            .map_err(|_| McpError::InvalidInput {
                reason: "MCP HTTP session lock poisoned".to_string(),
            })?
            .clone();
        let mut request = self
            .async_http_client
            .post(&self.endpoint)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        for (key, value) in &self.request_headers() {
            request = request.header(key, value);
        }
        if let Some(session_id) = session_id {
            request = request.header(crate::transport::MCP_SESSION_ID_HEADER, session_id);
        }
        let response = Self::run_with_control(control, async move {
            request
                .body(message_json)
                .send()
                .await
                .map_err(|error| McpError::Io {
                    context: t("mcp.sendHttpRequestFailed").to_string(),
                    description: error.to_string(),
                })
        })
        .await?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(McpError::Io {
                context: t("mcp.httpRequestReturnedError").to_string(),
                description: format!("HTTP {}", response.status()),
            })
        }
    }

    async fn send_async_sse_wire_request(
        &self,
        method: &str,
        params: Value,
        control: &McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        control.check()?;
        let request_id = self.async_request_id.fetch_add(1, Ordering::SeqCst);
        let request = McpJsonRpcWireRequest::new(
            request_id.to_string(),
            method,
            Some(params_with_trace_context(params, control)),
        );
        let future = {
            let guard = self.connection.lock().map_err(|_| McpError::InvalidInput {
                reason: t("mcp.sseConnectionLockCorrupted").to_string(),
            })?;
            let connection = guard.as_ref().ok_or(McpError::NotConnected)?;
            connection.prepare_async_sse_wire_request(request, control.clone())?
        };
        future.await
    }

    async fn send_async_sse_notification(
        &self,
        method: &str,
        params: Value,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        let notification = McpJsonRpcWireNotification::new(
            method,
            Some(params_with_trace_context(params, control)),
        );
        let future = {
            let guard = self.connection.lock().map_err(|_| McpError::InvalidInput {
                reason: t("mcp.sseConnectionLockCorrupted").to_string(),
            })?;
            guard
                .as_ref()
                .ok_or(McpError::NotConnected)?
                .prepare_async_sse_notification(notification, control.clone())?
        };
        future.await
    }

    async fn reinitialize_async_http_session(
        &self,
        expired_session_id: Option<&str>,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        control.check()?;
        let cancellation = control.cancellation_token();
        let _reinitialize_guard = tokio::select! {
            guard = self.http_reinitialize_lock.lock() => guard,
            _ = cancellation.cancelled() => return Err(McpError::Cancelled),
        };
        control.check()?;
        let session_state = {
            let guard = self.connection.lock().map_err(|_| McpError::InvalidInput {
                reason: "MCP HTTP connection lock poisoned".to_string(),
            })?;
            guard
                .as_ref()
                .ok_or(McpError::NotConnected)?
                .http_session_state()
        };
        {
            let mut current_session = session_state.lock().map_err(|_| McpError::InvalidInput {
                reason: "MCP HTTP session lock poisoned".to_string(),
            })?;
            if current_session.is_some() && current_session.as_deref() != expired_session_id {
                return Ok(());
            }
            *current_session = None;
        }
        let response = self
            .send_async_http_wire_request(
                "initialize",
                json!({
                    "protocolVersion": mcp_protocol_version(),
                    "capabilities": self.client_capabilities(),
                    "clientInfo": {
                        "name": "PoemAI Rust",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
                control,
            )
            .await?;
        let initialized = Self::response_result(response, "MCP initialize")?;
        self.accept_protocol(&initialized)?;
        self.send_async_http_notification("notifications/initialized", json!({}), control)
            .await?;
        control.check()
    }

    async fn reconnect_async_sse_session(
        &self,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        if self.transport_type != TransportType::Sse {
            return Err(McpError::NotConnected);
        }
        self.check_async_remote_url(&t("mcp.reconnectingSse"))?;
        let config = self.remote_transport_config();
        let connection = Self::run_with_control(
            control,
            TransportConnection::connect_sse_on_current_runtime(config),
        )
        .await?;
        let old_connection = {
            let mut guard = self.connection.lock().map_err(|_| McpError::InvalidInput {
                reason: t("mcp.sseConnectionLockCorrupted").to_string(),
            })?;
            guard.replace(connection)
        };
        if let Some(mut old_connection) = old_connection {
            tokio::task::spawn_blocking(move || old_connection.close())
                .await
                .map_err(|error| McpError::Io {
                    context: t("mcp.closeOldSseConnectionFailed").to_string(),
                    description: error.to_string(),
                })??;
        }
        let response = self
            .send_async_sse_wire_request(
                "initialize",
                json!({
                    "protocolVersion": mcp_protocol_version(),
                    "capabilities": self.client_capabilities(),
                    "clientInfo": {
                        "name": "PoemAI Rust",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
                control,
            )
            .await?;
        let initialized = Self::response_result(response, "MCP initialize")?;
        self.accept_protocol(&initialized)?;
        self.send_async_sse_notification("notifications/initialized", json!({}), control)
            .await?;
        control.check()
    }

    async fn send_async_http_with_single_reconnect(
        &self,
        method: &str,
        params: Value,
        control: &McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let attempted_session_id = {
            let session_state = {
                let guard = self.connection.lock().map_err(|_| McpError::InvalidInput {
                    reason: "MCP HTTP connection lock poisoned".to_string(),
                })?;
                guard
                    .as_ref()
                    .ok_or(McpError::NotConnected)?
                    .http_session_state()
            };
            let session_id = session_state
                .lock()
                .map_err(|_| McpError::InvalidInput {
                    reason: "MCP HTTP session lock poisoned".to_string(),
                })?
                .clone();
            session_id
        };
        match self
            .send_async_http_wire_request(method, params.clone(), control)
            .await
        {
            Err(McpError::SessionExpired { .. }) => {
                self.reinitialize_async_http_session(attempted_session_id.as_deref(), control)
                    .await?;
                self.send_async_http_wire_request(method, params, control)
                    .await
            }
            Ok(response)
                if method != "tools/call"
                    && response_is_http_connection_closed_session_expiry(&response) =>
            {
                self.reinitialize_async_http_session(attempted_session_id.as_deref(), control)
                    .await?;
                self.send_async_http_wire_request(method, params, control)
                    .await
            }
            other => other,
        }
    }

    async fn send_async_sse_with_single_reconnect(
        &self,
        method: &str,
        params: Value,
        control: &McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        if method == "tools/call" {
            control.check()?;
            return Self::tool_outcome(
                method,
                self.send_async_sse_wire_request(method, params, control)
                    .await,
            );
        }
        match self
            .send_async_sse_wire_request(method, params.clone(), control)
            .await
        {
            Err(McpError::Io { .. })
            | Err(McpError::NotConnected)
            | Err(McpError::SessionExpired { .. }) => {
                self.reconnect_async_sse_session(control).await?;
                self.send_async_sse_wire_request(method, params, control)
                    .await
            }
            other => other,
        }
    }

    async fn send_async_http_with_reliability(
        &self,
        method: &str,
        params: Value,
        control: &McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        if !self.circuit_breaker.allow_call() {
            let result = Err(McpError::NotConnected);
            self.record_async_http_audit(method, &result);
            return result;
        }
        let mut attempt = 1;
        let result = loop {
            control.check()?;
            match self
                .send_async_http_with_single_reconnect(method, params.clone(), control)
                .await
            {
                Ok(response) => break Ok(response),
                Err(error)
                    if method != "tools/call"
                        && attempt < self.retry_policy.max_attempts
                        && error.error_class().is_retryable() =>
                {
                    let entropy = self.async_request_id.load(Ordering::Relaxed)
                        ^ u64::from(attempt).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                    let delay = error
                        .retry_after()
                        .unwrap_or_else(|| self.retry_policy.delay_for(attempt, entropy));
                    Self::sleep_with_control(control, delay).await?;
                    attempt += 1;
                }
                Err(error) => break Err(error),
            }
        };
        if result.is_ok() {
            self.circuit_breaker.record_success();
        } else {
            self.circuit_breaker.record_failure();
        }
        let result = Self::tool_outcome(method, result);
        self.record_async_http_audit(method, &result);
        result
    }

    async fn send_async_sse_with_reliability(
        &self,
        method: &str,
        params: Value,
        control: &McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        if !self.circuit_breaker.allow_call() {
            let result = Err(McpError::NotConnected);
            self.record_async_remote_audit(method, "sse", &result);
            return result;
        }
        let mut attempt = 1;
        let result = loop {
            let operation = self
                .send_async_sse_with_single_reconnect(method, params.clone(), control)
                .await;
            match operation {
                Ok(response) => break Ok(response),
                Err(error)
                    if method != "tools/call"
                        && attempt < self.retry_policy.max_attempts
                        && error.error_class().is_retryable() =>
                {
                    let entropy = self.async_request_id.load(Ordering::Relaxed)
                        ^ u64::from(attempt).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                    let delay = error
                        .retry_after()
                        .unwrap_or_else(|| self.retry_policy.delay_for(attempt, entropy));
                    if let Err(control_error) = Self::sleep_with_control(control, delay).await {
                        break Err(control_error);
                    }
                    attempt += 1;
                }
                Err(error) => break Err(error),
            }
        };
        if result.is_ok() {
            self.circuit_breaker.record_success();
        } else {
            self.circuit_breaker.record_failure();
        }
        self.record_async_remote_audit(method, "sse", &result);
        result
    }

    fn record_async_http_audit<T>(&self, method: &str, result: &Result<T, McpError>) {
        self.record_async_remote_audit(method, "http", result);
    }

    fn record_async_remote_audit<T>(
        &self,
        method: &str,
        transport: &str,
        result: &Result<T, McpError>,
    ) {
        record_outbound_audit(
            OutboundAuditEvent::new(
                OutboundAuditChannel::Mcp,
                method,
                self.endpoint.clone(),
                if result.is_ok() { "success" } else { "error" },
            )
            .with_transport(transport),
        );
    }

    async fn call_tool_result_http_async(
        &self,
        name: &str,
        input_json: &str,
        control: &McpRequestControl,
    ) -> Result<ToolCallResult, McpError> {
        let mut mcp_metric_guard = runtime_metrics().mcp_guard();
        self.require_connected()?;
        if let Err(error) = control.check() {
            if matches!(error, McpError::Cancelled | McpError::TimedOut) {
                self.close_stdio_connection_after_interruption();
            }
            return Err(error);
        }
        if !self.cached_tools.is_empty() && !self.cached_tools.iter().any(|tool| tool.name == name)
        {
            return Err(McpError::InvalidInput {
                reason: t_with_params("mcp.toolNotFound", &[("name", name)]),
            });
        }
        let arguments = if let Some(tool) = self.cached_tools.iter().find(|tool| tool.name == name)
        {
            validate_tool_input(tool, input_json)?
        } else {
            Self::parse_tool_arguments(input_json)?
        };
        let response = match self
            .send_async_http_with_reliability(
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
                control,
            )
            .await
        {
            Ok(response) => response,
            Err(McpError::Cancelled) => {
                mcp_metric_guard.mark_cancelled();
                return Err(McpError::Cancelled);
            }
            Err(McpError::TimedOut) => {
                mcp_metric_guard.mark_timed_out();
                return Err(McpError::TimedOut);
            }
            Err(error) => return Err(error),
        };
        let result = Self::response_result(response, &t("mcp.contextToolCall"))?;
        control.check()?;
        mcp_metric_guard.mark_ok();
        validate_tool_output(
            self.cached_tools.iter().find(|tool| tool.name == name),
            parse_tool_call_result(&result)?,
        )
    }

    async fn call_tool_result_sse_async(
        &self,
        name: &str,
        input_json: &str,
        control: &McpRequestControl,
    ) -> Result<ToolCallResult, McpError> {
        let mut mcp_metric_guard = runtime_metrics().mcp_guard();
        self.require_connected()?;
        control.check()?;
        if !self.cached_tools.is_empty() && !self.cached_tools.iter().any(|tool| tool.name == name)
        {
            return Err(McpError::InvalidInput {
                reason: t_with_params("mcp.toolNotFound", &[("name", name)]),
            });
        }
        let arguments = if let Some(tool) = self.cached_tools.iter().find(|tool| tool.name == name)
        {
            validate_tool_input(tool, input_json)?
        } else {
            Self::parse_tool_arguments(input_json)?
        };
        let response = match self
            .send_async_sse_with_reliability(
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
                control,
            )
            .await
        {
            Ok(response) => response,
            Err(McpError::Cancelled) => {
                mcp_metric_guard.mark_cancelled();
                return Err(McpError::Cancelled);
            }
            Err(McpError::TimedOut) => {
                mcp_metric_guard.mark_timed_out();
                return Err(McpError::TimedOut);
            }
            Err(error) => return Err(error),
        };
        let result = Self::response_result(response, &t("mcp.contextToolCall"))?;
        control.check()?;
        mcp_metric_guard.mark_ok();
        validate_tool_output(
            self.cached_tools.iter().find(|tool| tool.name == name),
            parse_tool_call_result(&result)?,
        )
    }

    /// 通过已连接的 transport 发送标准 JSON-RPC 请求。
    fn send_wire_request(
        &self,
        method: &str,
        params: Value,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let _request_guard = if method != "initialize" {
            Some(self.lock_sync_request(&McpRequestControl::default())?)
        } else {
            None
        };
        self.check_stdio_execution()?;
        let mut guard = self.connection.lock().map_err(|_| McpError::InvalidInput {
            reason: t("mcp.transportConnectionLockCorrupted").to_string(),
        })?;
        let connection = guard.as_mut().ok_or(McpError::NotConnected)?;
        let request_id = connection.next_request_id().to_string();
        let request = McpJsonRpcWireRequest::new(request_id, method, Some(params));
        let result = if let (Some(runtime), Some(server_name)) = (
            self.elicitation_runtime.as_ref(),
            self.elicitation_server_name.as_deref(),
        ) {
            let control =
                McpRequestControl::with_timeout(McpCancellationToken::new(), self.timeout);
            connection.send_jsonrpc_request_with_elicitation_runtime_and_control(
                server_name,
                request,
                runtime,
                &control,
            )
        } else {
            connection.send_wire_request(request)
        };
        if matches!(result, Err(McpError::SessionExpired { .. }))
            && let Some(mut connection) = guard.take()
        {
            let _ = connection.close();
        }
        result
    }

    fn send_wire_request_with_control(
        &self,
        method: &str,
        params: Value,
        control: &McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let _request_guard = if method != "initialize" {
            Some(self.lock_sync_request(control)?)
        } else {
            None
        };
        self.check_stdio_execution()?;
        control.check()?;
        let mut guard = loop {
            control.check()?;
            match self.connection.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    return Err(McpError::InvalidInput {
                        reason: t("mcp.transportConnectionLockCorrupted").to_string(),
                    });
                }
            }
        };
        control.check()?;
        let connection = guard.as_mut().ok_or(McpError::NotConnected)?;
        let request_id = connection.next_request_id().to_string();
        let params = params_with_trace_context(params, control);
        let request = McpJsonRpcWireRequest::new(request_id, method, Some(params));
        let result = if let (Some(runtime), Some(server_name)) = (
            self.elicitation_runtime.as_ref(),
            self.elicitation_server_name.as_deref(),
        ) {
            connection.send_jsonrpc_request_with_elicitation_runtime_and_control(
                server_name,
                request,
                runtime,
                control,
            )
        } else {
            connection.send_wire_request_with_control(request, control)
        };
        if self.transport_type == TransportType::Stdio
            && matches!(result, Err(McpError::Cancelled | McpError::TimedOut))
        {
            // Only this request can own this transport while its mutex is held.
            if let Some(mut interrupted) = guard.take() {
                let _ = interrupted.close();
            }
        }
        if matches!(result, Err(McpError::SessionExpired { .. }))
            && let Some(mut connection) = guard.take()
        {
            let _ = connection.close();
        }
        result
    }
    /// HTTP session 过期后重建 transport 并重新 initialize。
    ///
    /// 旧 TS 在 Streamable HTTP 工具调用遇到 404/-32001 时会清理连接缓存，
    /// 下一次 `ensureConnectedClient` 创建新 session。Rust provider 没有外层 SDK
    /// cache，因此在工具调用恢复路径内建立新 HTTP transport，并发送 initialize
    /// 获取服务端新 session。已有工具/资源/prompt 缓存保留为上一轮 capabilities 快照；
    /// 远端最终仍会校验实际请求。
    fn reconnect_http_session_after_expiry(&self) -> Result<(), McpError> {
        self.reconnect_http_session_after_expiry_with_control(&McpRequestControl::with_timeout(
            McpCancellationToken::new(),
            self.timeout,
        ))
    }
    fn reconnect_http_session_after_expiry_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        self.reconnect_http_session_after_expiry_at_epoch(control, None)
    }
    fn reconnect_http_session_after_expiry_at_epoch(
        &self,
        control: &McpRequestControl,
        expected_epoch: Option<u64>,
    ) -> Result<(), McpError> {
        control.check()?;
        let _reconnect_guard = self.lock_sync_reconnect(control)?;
        if expected_epoch
            .is_some_and(|epoch| epoch != self.sync_reconnect_epoch.load(Ordering::Acquire))
        {
            return Ok(());
        }
        if self.transport_type != TransportType::Http {
            return Err(McpError::NotConnected);
        }
        if !self.endpoint.starts_with("http://") && !self.endpoint.starts_with("https://") {
            return Err(McpError::InvalidInput {
                reason: t_with_params("mcp.registry.invalidServerUrl", &[("url", &self.endpoint)]),
            });
        }

        let mut connection = TransportConnection::new(
            self.remote_transport_config().with_timeout(
                control
                    .remaining()
                    .unwrap_or(self.timeout)
                    .min(self.timeout),
            ),
        );
        connection.connect()?;
        if let Err(error) = control.check() {
            let _ = connection.close();
            return Err(error);
        }
        {
            let mut guard = loop {
                control.check()?;
                match self.connection.try_lock() {
                    Ok(guard) => break guard,
                    Err(std::sync::TryLockError::WouldBlock) => {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(std::sync::TryLockError::Poisoned(_)) => {
                        return Err(McpError::NotConnected);
                    }
                }
            };
            if let Some(mut old_connection) = guard.replace(connection) {
                let _ = old_connection.close();
            }
        }

        self.initialize_reconnected_transport("MCP initialize", control)?;
        self.sync_reconnect_epoch.fetch_add(1, Ordering::Release);
        Ok(())
    }

    /// SSE 断线后重建 transport 并重新 initialize。
    ///
    /// SSE 持久读线程检测到 stream 断开时会发送 Disconnected 事件，
    /// 后续请求会遇到 NotConnected 或 IO 错误。此方法创建新的 SSE 连接，
    /// 重新启动持久读线程，并发送 initialize 恢复会话。
    fn reconnect_sse_after_disconnect(&self) -> Result<(), McpError> {
        self.reconnect_sse_after_disconnect_with_control(&McpRequestControl::with_timeout(
            McpCancellationToken::new(),
            self.timeout,
        ))
    }
    fn reconnect_sse_after_disconnect_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        self.reconnect_sse_after_disconnect_at_epoch(control, None)
    }
    fn reconnect_sse_after_disconnect_at_epoch(
        &self,
        control: &McpRequestControl,
        expected_epoch: Option<u64>,
    ) -> Result<(), McpError> {
        control.check()?;
        let _reconnect_guard = self.lock_sync_reconnect(control)?;
        if expected_epoch
            .is_some_and(|epoch| epoch != self.sync_reconnect_epoch.load(Ordering::Acquire))
        {
            return Ok(());
        }
        if self.transport_type != TransportType::Sse {
            return Err(McpError::NotConnected);
        }
        if !self.endpoint.starts_with("http://") && !self.endpoint.starts_with("https://") {
            return Err(McpError::InvalidInput {
                reason: t_with_params("mcp.registry.invalidSseUrl", &[("url", &self.endpoint)]),
            });
        }

        let mut connection = TransportConnection::new(
            self.remote_transport_config().with_timeout(
                control
                    .remaining()
                    .unwrap_or(self.timeout)
                    .min(self.timeout),
            ),
        );
        connection.connect()?;
        if let Err(error) = control.check() {
            let _ = connection.close();
            return Err(error);
        }
        {
            let mut guard = loop {
                control.check()?;
                match self.connection.try_lock() {
                    Ok(guard) => break guard,
                    Err(std::sync::TryLockError::WouldBlock) => {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(std::sync::TryLockError::Poisoned(_)) => {
                        return Err(McpError::NotConnected);
                    }
                }
            };
            if let Some(mut old_connection) = guard.replace(connection) {
                let _ = old_connection.close();
            }
        }

        self.initialize_reconnected_transport("MCP SSE initialize", control)?;
        self.sync_reconnect_epoch.fetch_add(1, Ordering::Release);
        Ok(())
    }

    /// Stdio 子进程死亡后重启并重新 initialize。
    ///
    /// 当 MCP 服务器子进程崩溃或异常退出时，后续的读写会返回 IO 错误。
    /// 此方法重新启动子进程并发送 initialize 恢复会话。
    fn reconnect_stdio_after_death(&self) -> Result<(), McpError> {
        self.reconnect_stdio_after_death_with_control(&McpRequestControl::with_timeout(
            McpCancellationToken::new(),
            self.timeout,
        ))
    }
    fn reconnect_stdio_after_death_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        self.reconnect_stdio_after_death_at_epoch(control, None)
    }
    fn reconnect_stdio_after_death_at_epoch(
        &self,
        control: &McpRequestControl,
        expected_epoch: Option<u64>,
    ) -> Result<(), McpError> {
        control.check()?;
        let _reconnect_guard = self.lock_sync_reconnect(control)?;
        if expected_epoch
            .is_some_and(|epoch| epoch != self.sync_reconnect_epoch.load(Ordering::Acquire))
        {
            return Ok(());
        }
        if self.transport_type != TransportType::Stdio {
            return Err(McpError::NotConnected);
        }
        if self.endpoint.is_empty() {
            return Err(McpError::InvalidInput {
                reason: t("mcp.stdioCommandEmpty").to_string(),
            });
        }

        // Any failure after the reconnect begins (spawn, deadline/cancel before the new
        // transport is installed, or a failed handshake) must leave no usable transport.
        // Otherwise a stale pre-reconnect connection survives a failed reconnect.
        let outcome = self.spawn_and_initialize_stdio_reconnect(control);
        if outcome.is_err() {
            self.clear_reconnect_transport();
        }
        outcome
    }

    fn spawn_and_initialize_stdio_reconnect(
        &self,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        let config = self.env.iter().fold(
            TransportConfig::stdio(self.endpoint.clone())
                .with_args(self.args.clone())
                .with_timeout(
                    control
                        .remaining()
                        .unwrap_or(self.timeout)
                        .min(self.timeout),
                ),
            |config, (key, value)| config.with_env(key, value),
        );
        let config = if let Some(directory) = self.working_directory.as_deref() {
            config.with_working_directory(directory)
        } else {
            config
        };
        let mut connection = TransportConnection::new(self.with_transport_observers(config));
        connection.connect()?;
        if let Err(error) = control.check() {
            let _ = connection.close();
            return Err(error);
        }
        {
            let mut guard = loop {
                control.check()?;
                match self.connection.try_lock() {
                    Ok(guard) => break guard,
                    Err(std::sync::TryLockError::WouldBlock) => {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(std::sync::TryLockError::Poisoned(_)) => {
                        return Err(McpError::NotConnected);
                    }
                }
            };
            if let Some(mut old_connection) = guard.replace(connection) {
                let _ = old_connection.close();
            }
        }

        self.initialize_reconnected_transport("MCP stdio initialize", control)?;
        self.sync_reconnect_epoch.fetch_add(1, Ordering::Release);
        Ok(())
    }

    fn tool_outcome<T>(method: &str, result: Result<T, McpError>) -> Result<T, McpError> {
        result.map_err(|error| match error {
            McpError::Io { .. }
            | McpError::TimedOut
            | McpError::NotConnected
            | McpError::Parse { .. }
            | McpError::SessionExpired { .. }
                if method == "tools/call" =>
            {
                McpError::OutcomeUnknown {
                    method: method.into(),
                    reason: error.to_string(),
                }
            }
            other => other,
        })
    }

    /// 发送业务 JSON-RPC 请求，并在连接断开时尝试重连一次后重试。
    ///
    /// - HTTP: session 过期时重建 session 后重试
    /// - SSE: stream 断开时重新建立 SSE 连接后重试
    /// - Stdio: 子进程死亡时重启子进程后重试
    fn send_wire_request_with_auto_reconnect(
        &self,
        method: &str,
        params: Value,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let result = self.circuit_breaker.execute(|| {
            if method == "tools/call" {
                Self::tool_outcome(
                    method,
                    self.send_wire_request_with_single_reconnect(method, params.clone()),
                )
            } else {
                self.retry_policy.execute(|_| {
                    self.send_wire_request_with_single_reconnect(method, params.clone())
                })
            }
        });
        let result = match result {
            Ok(response) => Ok(response),
            Err(CircuitError::Open) => Err(McpError::NotConnected),
            Err(CircuitError::Operation(error)) => Err(error),
        };
        let channel = if self.transport_type == TransportType::Stdio {
            OutboundAuditChannel::Helper
        } else {
            OutboundAuditChannel::Mcp
        };
        record_outbound_audit(
            OutboundAuditEvent::new(
                channel,
                method,
                self.endpoint.clone(),
                if result.is_ok() { "success" } else { "error" },
            )
            .with_transport(match self.transport_type {
                TransportType::Stdio => "stdio",
                TransportType::Sse => "sse",
                TransportType::Http => "http",
            }),
        );
        result
    }

    fn retry_with_control<T>(
        &self,
        control: &McpRequestControl,
        mut operation: impl FnMut(u32) -> Result<T, McpError>,
    ) -> Result<T, McpError> {
        static RETRY_ENTROPY: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0xA076_1D64_78BD_642F);
        self.retry_policy.execute_with(
            |attempt| {
                control.check()?;
                operation(attempt)
            },
            |delay| {
                let started = std::time::Instant::now();
                while started.elapsed() < delay {
                    if control.check().is_err() {
                        break;
                    }
                    std::thread::sleep(
                        delay
                            .saturating_sub(started.elapsed())
                            .min(Duration::from_millis(10)),
                    );
                }
            },
            || RETRY_ENTROPY.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed),
        )
    }

    fn send_wire_request_with_control_and_auto_reconnect(
        &self,
        method: &str,
        params: Value,
        control: &McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        control.check()?;
        let result = self.circuit_breaker.execute(|| {
            if method == "tools/call" {
                return Self::tool_outcome(
                    method,
                    self.send_wire_request_with_control_and_single_reconnect(
                        method,
                        params.clone(),
                        control,
                    ),
                );
            }
            self.retry_with_control(control, |_| {
                control.check()?;
                self.send_wire_request_with_control_and_single_reconnect(
                    method,
                    params.clone(),
                    control,
                )
            })
        });
        let result = match result {
            Ok(response) => Ok(response),
            Err(CircuitError::Open) => Err(McpError::NotConnected),
            Err(CircuitError::Operation(error)) => Err(error),
        };
        let channel = if self.transport_type == TransportType::Stdio {
            OutboundAuditChannel::Helper
        } else {
            OutboundAuditChannel::Mcp
        };
        record_outbound_audit(
            OutboundAuditEvent::new(
                channel,
                method,
                self.endpoint.clone(),
                if result.is_ok() { "success" } else { "error" },
            )
            .with_transport(match self.transport_type {
                TransportType::Stdio => "stdio",
                TransportType::Sse => "sse",
                TransportType::Http => "http",
            }),
        );
        result
    }

    fn send_wire_request_with_control_and_single_reconnect(
        &self,
        method: &str,
        params: Value,
        control: &McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let attempted_epoch = self.sync_reconnect_epoch.load(Ordering::Acquire);
        let retry =
            |reconnect: fn(&Self, &McpRequestControl, Option<u64>) -> Result<(), McpError>| {
                control.check()?;
                reconnect(self, control, Some(attempted_epoch))?;
                control.check()?;
                self.send_wire_request_with_control(method, params.clone(), control)
            };
        match self.send_wire_request_with_control(method, params.clone(), control) {
            Err(McpError::SessionExpired { .. }) if self.transport_type == TransportType::Http => {
                retry(Self::reconnect_http_session_after_expiry_at_epoch)
            }
            Ok(response)
                if method != "tools/call"
                    && self.transport_type == TransportType::Http
                    && response_is_http_connection_closed_session_expiry(&response) =>
            {
                retry(Self::reconnect_http_session_after_expiry_at_epoch)
            }
            Err(McpError::Io { .. })
                if method != "tools/call" && self.transport_type == TransportType::Sse =>
            {
                retry(Self::reconnect_sse_after_disconnect_at_epoch)
            }
            Err(McpError::Io { .. })
                if method != "tools/call" && self.transport_type == TransportType::Stdio =>
            {
                retry(Self::reconnect_stdio_after_death_at_epoch)
            }
            Err(McpError::NotConnected) if method != "tools/call" => match self.transport_type {
                TransportType::Sse => retry(Self::reconnect_sse_after_disconnect_at_epoch),
                TransportType::Stdio => retry(Self::reconnect_stdio_after_death_at_epoch),
                TransportType::Http => Err(McpError::NotConnected),
            },
            other => other,
        }
    }

    fn send_wire_request_with_single_reconnect(
        &self,
        method: &str,
        params: Value,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        match self.send_wire_request(method, params.clone()) {
            // HTTP session 过期
            Err(McpError::SessionExpired { .. }) if self.transport_type == TransportType::Http => {
                self.reconnect_http_session_after_expiry()?;
                self.send_wire_request(method, params)
            }
            // HTTP 响应中的 session 过期标志
            Ok(response)
                if method != "tools/call"
                    && self.transport_type == TransportType::Http
                    && response_is_http_connection_closed_session_expiry(&response) =>
            {
                self.reconnect_http_session_after_expiry()?;
                self.send_wire_request(method, params)
            }
            // SSE stream 断开或 IO 错误（持久读线程检测到断开）
            Err(McpError::Io { .. })
                if method != "tools/call" && self.transport_type == TransportType::Sse =>
            {
                self.reconnect_sse_after_disconnect()?;
                self.send_wire_request(method, params)
            }
            // Stdio IO 错误（子进程死亡）
            Err(McpError::Io { .. })
                if method != "tools/call" && self.transport_type == TransportType::Stdio =>
            {
                self.reconnect_stdio_after_death()?;
                self.send_wire_request(method, params)
            }
            // 未连接（可能 SSE 读线程已断开或 stdio 子进程已死）
            Err(McpError::NotConnected) if method != "tools/call" => match self.transport_type {
                TransportType::Sse => {
                    self.reconnect_sse_after_disconnect()?;
                    self.send_wire_request(method, params)
                }
                TransportType::Stdio => {
                    self.reconnect_stdio_after_death()?;
                    self.send_wire_request(method, params)
                }
                TransportType::Http => Err(McpError::NotConnected),
            },
            other => other,
        }
    }

    /// 从 JSON-RPC 响应中提取 result。
    fn response_result(response: McpJsonRpcWireResponse, context: &str) -> Result<Value, McpError> {
        if let Some(error) = response.error {
            return Err(McpError::InvalidInput {
                reason: t_with_params(
                    "mcp.contextError",
                    &[("context", context), ("error", &error.message)],
                ),
            });
        }
        response.result.ok_or_else(|| McpError::InvalidInput {
            reason: t_with_params("mcp.contextNoResult", &[("context", context)]),
        })
    }

    /// 初始化真实 MCP 连接并缓存服务端声明的能力。
    ///
    /// 连接建立后必须先发送 MCP `initialize`，再按服务端 capabilities 拉取工具、资源和
    /// prompt 元数据；这些缓存用于本地校验和动态工具发现，不能伪造真实内容。
    fn initialize_and_cache_remote_capabilities(&mut self) -> Result<(), McpError> {
        self.initialize_and_cache_remote_capabilities_with_control(&McpRequestControl::default())
    }

    async fn collect_sse_pages(
        &self,
        method: &str,
        key: &str,
        control: &McpRequestControl,
    ) -> Result<Vec<Value>, McpError> {
        let mut pages = Vec::new();
        let mut budget = CatalogPaginationBudget::default();
        let mut cursor: Option<String> = None;
        let mut seen = std::collections::HashSet::new();
        for _ in 0..MCP_CATALOG_MAX_PAGES {
            control.check()?;
            let params = cursor
                .as_ref()
                .map(|c| json!({"cursor":c}))
                .unwrap_or_else(|| json!({}));
            let page = Self::response_result(
                self.send_async_sse_wire_request(method, params, control)
                    .await?,
                method,
            )?;
            cursor = budget.accept(&page, key, method)?;
            pages.push(page);
            match &cursor {
                None => return Ok(pages),
                Some(c) if !seen.insert(c.clone()) => {
                    return Err(McpError::InvalidInput {
                        reason: format!("{method}: repeated pagination cursor"),
                    });
                }
                _ => {}
            }
        }
        Err(McpError::InvalidInput {
            reason: format!("{method}: pagination limit exceeded"),
        })
    }
    async fn initialize_and_cache_sse_capabilities_async(
        &mut self,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        let initialize_response = self
            .send_async_sse_wire_request(
                "initialize",
                json!({
                    "protocolVersion": mcp_protocol_version(),
                    "capabilities": self.client_capabilities(),
                    "clientInfo": {
                        "name": "PoemAI Rust",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
                control,
            )
            .await?;
        let initialize_result = Self::response_result(initialize_response, "MCP initialize")?;
        self.accept_protocol(&initialize_result)?;
        self.cached_init_result = Some(initialize_result.clone());
        let capabilities = initialize_result
            .get("capabilities")
            .and_then(Value::as_object)
            .cloned();
        self.send_async_sse_notification("notifications/initialized", json!({}), control)
            .await?;
        if capability_present(capabilities.as_ref(), "tools") {
            let pages = self
                .collect_sse_pages("tools/list", "tools", control)
                .await?;
            self.cached_tools = parse_tool_pages(&pages)?;
        }
        if capability_present(capabilities.as_ref(), "resources") {
            let pages = self
                .collect_sse_pages("resources/list", "resources", control)
                .await?;
            self.cached_resources = pages
                .iter()
                .map(parse_resources_list_result)
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .collect();
        }
        if capability_present(capabilities.as_ref(), "prompts") {
            let pages = self
                .collect_sse_pages("prompts/list", "prompts", control)
                .await?;
            self.cached_prompts = pages
                .iter()
                .map(parse_prompts_list_result)
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .collect();
        }
        if resource_templates_capability_present(capabilities.as_ref()) {
            if let Ok(pages) = self
                .collect_sse_pages("resources/templates/list", "resourceTemplates", control)
                .await
            {
                self.cached_resource_templates = pages
                    .iter()
                    .map(parse_resource_templates_list_result)
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .flatten()
                    .collect();
            }
        }
        control.check()
    }

    fn initialize_and_cache_remote_capabilities_with_control(
        &mut self,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        let initialize_response = self.send_wire_request_with_control(
            "initialize",
            json!({
                "protocolVersion": mcp_protocol_version(),
                "capabilities": self.client_capabilities(),
                "clientInfo": {
                    "name": "PoemAI Rust",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
            control,
        )?;
        let initialize_result = Self::response_result(initialize_response, "MCP initialize")?;
        self.accept_protocol(&initialize_result)?;
        self.cached_init_result = Some(initialize_result.clone());
        let capabilities = initialize_result
            .get("capabilities")
            .and_then(Value::as_object);

        // 即发即忘意味着不期望响应，但消息必须在会话准备就绪之前
        // 仍被传输接受。
        self.send_initialized_notification(control)?;

        if capability_present(capabilities, "tools") {
            let pages = collect_paginated_sync(
                |params| {
                    Self::response_result(
                        self.send_wire_request_with_control("tools/list", params, control)?,
                        "MCP tools/list",
                    )
                },
                "tools",
                "MCP tools/list",
            )?;
            self.cached_tools = parse_tool_pages(&pages)?;
        }
        if capability_present(capabilities, "resources") {
            let pages = collect_paginated_sync(
                |params| {
                    Self::response_result(
                        self.send_wire_request_with_control("resources/list", params, control)?,
                        "MCP resources/list",
                    )
                },
                "resources",
                "MCP resources/list",
            )?;
            self.cached_resources = pages
                .iter()
                .map(parse_resources_list_result)
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .collect();
            if resource_templates_capability_present(capabilities)
                && let Ok(pages) = collect_paginated_sync(
                    |params| {
                        Self::response_result(
                            self.send_wire_request_with_control(
                                "resources/templates/list",
                                params,
                                control,
                            )?,
                            "MCP resources/templates/list",
                        )
                    },
                    "resourceTemplates",
                    "MCP resources/templates/list",
                )
            {
                self.cached_resource_templates = pages
                    .iter()
                    .filter_map(|page| parse_resource_templates_list_result(page).ok())
                    .flatten()
                    .collect();
            }
        }
        if capability_present(capabilities, "prompts") {
            let pages = collect_paginated_sync(
                |params| {
                    Self::response_result(
                        self.send_wire_request_with_control("prompts/list", params, control)?,
                        "MCP prompts/list",
                    )
                },
                "prompts",
                "MCP prompts/list",
            )?;
            self.cached_prompts = pages
                .iter()
                .map(parse_prompts_list_result)
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .collect();
        }
        control.check()
    }

    /// 发送 JSON-RPC 通知（不需要响应）。
    ///
    /// 用于发送 `notifications/initialized` 等单向通知。
    fn send_initialized_notification(&self, control: &McpRequestControl) -> Result<(), McpError> {
        self.send_transport_notification_raw("notifications/initialized", json!({}), control)
    }
    fn send_transport_notification(&self, method: &str, params: Value) -> Result<(), McpError> {
        self.send_transport_notification_with_control(
            method,
            params,
            &McpRequestControl::with_timeout(McpCancellationToken::new(), self.timeout),
        )
    }
    fn send_transport_notification_with_control(
        &self,
        method: &str,
        params: Value,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        let _request_guard = self.lock_sync_request(control)?;
        self.send_transport_notification_raw(method, params, control)
    }
    fn send_transport_notification_raw(
        &self,
        method: &str,
        params: Value,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        self.check_stdio_execution()?;
        let mut guard = loop {
            control.check()?;
            match self.connection.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(std::sync::TryLockError::Poisoned(_)) => return Err(McpError::NotConnected),
            }
        };
        control.check()?;
        let connection = guard.as_mut().ok_or(McpError::NotConnected)?;
        let result =
            connection.send_notification(McpJsonRpcWireNotification::new(method, Some(params)));
        control.check()?;
        result
    }

    fn close_stdio_connection_after_interruption(&self) {
        if self.transport_type != TransportType::Stdio {
            return;
        }
        match self.connection.lock() {
            Ok(mut guard) => {
                if let Some(mut connection) = guard.take() {
                    let _ = connection.close();
                }
            }
            Err(error) => {
                tracing::error!(%error, "failed to close interrupted MCP stdio connection");
            }
        }
    }
}

impl Drop for RealMcpProvider {
    /// 释放真实 MCP provider 时关闭底层 transport。
    ///
    /// stdio transport 持有子进程；即使调用方忘记显式 disconnect，也必须在 drop 时清理。
    fn drop(&mut self) {
        if let Ok(mut connection) = self.connection.lock()
            && let Some(mut connection) = connection.take()
        {
            let _ = connection.close();
        }
    }
}

impl McpProvider for RealMcpProvider {
    fn routing_catalog(&self) -> McpRoutingCatalog {
        if self.require_connected().is_err() {
            return McpRoutingCatalog::default();
        }
        McpRoutingCatalog {
            tools: self.cached_tools.iter().map(|v| v.name.clone()).collect(),
            prompts: self.cached_prompts.iter().map(|v| v.name.clone()).collect(),
            resources: self
                .cached_resources
                .iter()
                .map(|v| v.uri.clone())
                .collect(),
        }
    }

    /// 调用 MCP 工具。
    ///
    /// 通过已建立的 transport 连接发送 tools/call 请求。
    fn call_tool(&self, name: &str, input_json: &str) -> Result<String, McpError> {
        self.require_connected()?;

        // 如果上层已缓存工具列表，则在本地先校验；未缓存时交给真实 server 返回协议错误。
        if !self.cached_tools.is_empty() && !self.cached_tools.iter().any(|tool| tool.name == name)
        {
            return Err(McpError::InvalidInput {
                reason: t_with_params("mcp.toolNotFound", &[("name", name)]),
            });
        }

        let arguments = if let Some(tool) = self.cached_tools.iter().find(|tool| tool.name == name)
        {
            validate_tool_input(tool, input_json)?
        } else {
            Self::parse_tool_arguments(input_json)?
        };

        let params = json!({
            "name": name,
            "arguments": arguments,
        });

        let response = self.send_wire_request_with_auto_reconnect("tools/call", params)?;
        let result = Self::response_result(response, &t("mcp.contextToolCall"))?;
        tool_result_text_or_error(validate_tool_output(
            self.cached_tools.iter().find(|tool| tool.name == name),
            parse_tool_call_result(&result)?,
        )?)
    }

    fn call_tool_with_control(
        &self,
        name: &str,
        input_json: &str,
        control: &McpRequestControl,
    ) -> Result<String, McpError> {
        let result = self.call_tool_result_with_control(name, input_json, control);
        result.and_then(tool_result_text_or_error)
    }

    fn call_tool_result_with_control(
        &self,
        name: &str,
        input_json: &str,
        control: &McpRequestControl,
    ) -> Result<ToolCallResult, McpError> {
        let mut mcp_metric_guard = runtime_metrics().mcp_guard();
        self.require_connected_with_control(control)?;
        control.check()?;
        if !self.cached_tools.is_empty() && !self.cached_tools.iter().any(|tool| tool.name == name)
        {
            return Err(McpError::InvalidInput {
                reason: t_with_params("mcp.toolNotFound", &[("name", name)]),
            });
        }
        let arguments = if let Some(tool) = self.cached_tools.iter().find(|tool| tool.name == name)
        {
            validate_tool_input(tool, input_json)?
        } else {
            Self::parse_tool_arguments(input_json)?
        };
        let response_result = if let Some(trace_context) = control.trace_context() {
            let span = tracing::info_span!(
                "mcp.tools_call",
                trace_id = %trace_context.trace_id,
                span_id = %trace_context.parent_span_id,
                transport = ?self.transport_type,
                tool_name = %name,
            );
            let _span_guard = span.enter();
            self.send_wire_request_with_control_and_auto_reconnect(
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
                control,
            )
        } else {
            self.send_wire_request_with_control_and_auto_reconnect(
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
                control,
            )
        };
        let response = match response_result {
            Ok(response) => response,
            Err(McpError::Cancelled) => {
                mcp_metric_guard.mark_cancelled();
                return Err(McpError::Cancelled);
            }
            Err(McpError::TimedOut) => {
                mcp_metric_guard.mark_timed_out();
                return Err(McpError::TimedOut);
            }
            Err(error) => return Err(error),
        };
        let result = Self::response_result(response, &t("mcp.contextToolCall"))?;
        if let Err(error) = control.check() {
            match error {
                McpError::Cancelled => mcp_metric_guard.mark_cancelled(),
                McpError::TimedOut => mcp_metric_guard.mark_timed_out(),
                _ => mcp_metric_guard.mark_error(),
            }
            return Err(error);
        }
        mcp_metric_guard.mark_ok();
        validate_tool_output(
            self.cached_tools.iter().find(|tool| tool.name == name),
            parse_tool_call_result(&result)?,
        )
    }

    fn call_tool_result_with_control_async(
        self: Arc<Self>,
        name: String,
        input_json: String,
        control: McpRequestControl,
    ) -> Pin<Box<dyn Future<Output = Result<ToolCallResult, McpError>> + Send + 'static>> {
        if self.transport_type == TransportType::Stdio || self.elicitation_runtime.is_some() {
            return call_tool_result_with_control_blocking(self, name, input_json, control);
        }
        Box::pin(async move {
            let future = async {
                match self.transport_type {
                    TransportType::Http => {
                        self.call_tool_result_http_async(&name, &input_json, &control)
                            .await
                    }
                    TransportType::Sse => {
                        self.call_tool_result_sse_async(&name, &input_json, &control)
                            .await
                    }
                    TransportType::Stdio => {
                        // Stdio 由函数入口处的提前返回处理；此分支
                        // 仅为匹配穷举性而存在。
                        tracing::warn!(
                            "MCPRegistry.call_tool_result_async: unreachable Stdio arm hit \
                             (outer guard should have returned already)"
                        );
                        Err(McpError::Cancelled)
                    }
                }
            };
            if let Some(trace_context) = control.trace_context() {
                future
                    .instrument(tracing::info_span!(
                        "mcp.tools_call.async",
                        trace_id = %trace_context.trace_id,
                        span_id = %trace_context.parent_span_id,
                        transport = ?self.transport_type,
                        tool_name = %name,
                    ))
                    .await
            } else {
                future.await
            }
        })
    }

    /// 读取 MCP 资源。
    fn read_resource(&self, uri: &str) -> Result<String, McpError> {
        self.require_connected()?;

        // 先检查缓存；未缓存时交给真实 server 的 resources/read 响应判断。
        if let Some(resource) = self
            .cached_resources
            .iter()
            .find(|r| r.uri == uri && !r.content.is_empty())
        {
            return Ok(resource.content.clone());
        }

        let response =
            self.send_wire_request_with_auto_reconnect("resources/read", json!({ "uri": uri }))?;
        let result = Self::response_result(response, &t("mcp.contextResourceRead"))?;
        parse_resource_read_result(&result)?;
        extract_resource_result_text(&result).ok_or_else(|| McpError::InvalidInput {
            reason: t_with_params("mcp.resourceNotFound", &[("uri", uri)]),
        })
    }

    /// 列出 MCP 资源。
    fn list_resources(&self) -> Result<Vec<McpResource>, McpError> {
        self.require_connected()?;
        if !self.cached_resources.is_empty() {
            return Ok(self.cached_resources.clone());
        }
        let pages = collect_paginated_sync(
            |params| {
                Self::response_result(
                    self.send_wire_request_with_auto_reconnect("resources/list", params)?,
                    "MCP resources/list",
                )
            },
            "resources",
            "MCP resources/list",
        )?;
        Ok(pages
            .iter()
            .map(parse_resources_list_result)
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect())
    }
    fn list_resources_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<McpResource>, McpError> {
        control.check()?;
        self.require_connected_with_control(control)?;
        if !self.cached_resources.is_empty() {
            return Ok(self.cached_resources.clone());
        }
        let pages = collect_paginated_sync(
            |params| {
                Self::response_result(
                    self.send_wire_request_with_control_and_auto_reconnect(
                        "resources/list",
                        params,
                        control,
                    )?,
                    "MCP resources/list",
                )
            },
            "resources",
            "MCP resources/list",
        )?;
        Ok(pages
            .iter()
            .map(parse_resources_list_result)
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect())
    }

    /// 列出 MCP 资源模板。
    fn list_resource_templates(&self) -> Result<Vec<ResourceTemplate>, McpError> {
        self.require_connected()?;
        if !self.cached_resource_templates.is_empty() {
            return Ok(self.cached_resource_templates.clone());
        }
        let pages = collect_paginated_sync(
            |params| {
                Self::response_result(
                    self.send_wire_request_with_auto_reconnect("resources/templates/list", params)?,
                    "MCP resources/templates/list",
                )
            },
            "resourceTemplates",
            "MCP resources/templates/list",
        )?;
        Ok(pages
            .iter()
            .map(parse_resource_templates_list_result)
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect())
    }
    fn list_resource_templates_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<ResourceTemplate>, McpError> {
        control.check()?;
        self.require_connected_with_control(control)?;
        if !self.cached_resource_templates.is_empty() {
            return Ok(self.cached_resource_templates.clone());
        }
        let pages = collect_paginated_sync(
            |params| {
                Self::response_result(
                    self.send_wire_request_with_control_and_auto_reconnect(
                        "resources/templates/list",
                        params,
                        control,
                    )?,
                    "MCP resources/templates/list",
                )
            },
            "resourceTemplates",
            "MCP resources/templates/list",
        )?;
        Ok(pages
            .iter()
            .map(parse_resource_templates_list_result)
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect())
    }

    /// 列出 MCP 工具元数据。
    fn list_tools_metadata(&self) -> Result<Vec<McpTool>, McpError> {
        self.require_connected()?;
        if !self.cached_tools.is_empty() {
            return Ok(self.cached_tools.clone());
        }
        let pages = collect_paginated_sync(
            |params| {
                Self::response_result(
                    self.send_wire_request_with_auto_reconnect("tools/list", params)?,
                    "MCP tools/list",
                )
            },
            "tools",
            "MCP tools/list",
        )?;
        parse_tool_pages(&pages)
    }
    fn list_tools_metadata_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<McpTool>, McpError> {
        control.check()?;
        self.require_connected_with_control(control)?;
        if !self.cached_tools.is_empty() {
            control.check()?;
            return Ok(self.cached_tools.clone());
        }
        let pages = collect_paginated_sync(
            |params| {
                Self::response_result(
                    self.send_wire_request_with_control_and_auto_reconnect(
                        "tools/list",
                        params,
                        control,
                    )?,
                    "MCP tools/list",
                )
            },
            "tools",
            "MCP tools/list",
        )?;
        let tools = parse_tool_pages(&pages)?;
        control.check()?;
        Ok(tools)
    }

    /// 列出 MCP prompt 元数据。
    fn list_prompts_metadata(&self) -> Result<Vec<McpPrompt>, McpError> {
        self.require_connected()?;
        if !self.cached_prompts.is_empty() {
            return Ok(self.cached_prompts.clone());
        }
        let pages = collect_paginated_sync(
            |params| {
                Self::response_result(
                    self.send_wire_request_with_auto_reconnect("prompts/list", params)?,
                    "MCP prompts/list",
                )
            },
            "prompts",
            "MCP prompts/list",
        )?;
        Ok(pages
            .iter()
            .map(parse_prompts_list_result)
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect())
    }
    fn list_prompts_metadata_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<McpPrompt>, McpError> {
        control.check()?;
        self.require_connected_with_control(control)?;
        if !self.cached_prompts.is_empty() {
            return Ok(self.cached_prompts.clone());
        }
        let pages = collect_paginated_sync(
            |params| {
                Self::response_result(
                    self.send_wire_request_with_control_and_auto_reconnect(
                        "prompts/list",
                        params,
                        control,
                    )?,
                    "MCP prompts/list",
                )
            },
            "prompts",
            "MCP prompts/list",
        )?;
        Ok(pages
            .iter()
            .map(parse_prompts_list_result)
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect())
    }

    /// 读取 MCP 资源完整内容。
    fn read_resource_contents(&self, uri: &str) -> Result<Vec<ResourceContent>, McpError> {
        self.require_connected()?;
        if let Some(resource) = self
            .cached_resources
            .iter()
            .find(|resource| resource.uri == uri && !resource.content.is_empty())
        {
            return Ok(vec![resource.to_content()]);
        }
        let response =
            self.send_wire_request_with_auto_reconnect("resources/read", json!({ "uri": uri }))?;
        let result = Self::response_result(response, &t("mcp.contextResourceRead"))?;
        parse_resource_read_result(&result)
    }
    fn read_resource_contents_with_control(
        &self,
        uri: &str,
        control: &McpRequestControl,
    ) -> Result<Vec<ResourceContent>, McpError> {
        control.check()?;
        self.require_connected_with_control(control)?;
        if let Some(resource) = self
            .cached_resources
            .iter()
            .find(|resource| resource.uri == uri && !resource.content.is_empty())
        {
            return Ok(vec![resource.to_content()]);
        }
        let response = self.send_wire_request_with_control_and_auto_reconnect(
            "resources/read",
            json!({ "uri": uri }),
            control,
        )?;
        let result = Self::response_result(response, &t("mcp.contextResourceRead"))?;
        parse_resource_read_result(&result)
    }

    /// 获取 MCP prompt。
    fn get_prompt(&self, name: &str) -> Result<String, McpError> {
        self.get_prompt_with_arguments(name, &HashMap::new())
    }

    /// 获取带参数 MCP prompt。
    fn get_prompt_with_arguments(
        &self,
        name: &str,
        arguments: &HashMap<String, String>,
    ) -> Result<String, McpError> {
        self.require_connected()?;

        // 无参数时可使用 fixture/测试缓存；带参数时必须走 prompts/get 让 server 渲染。
        if let Some(prompt) = self
            .cached_prompts
            .iter()
            .find(|p| arguments.is_empty() && p.name == name && !p.template.is_empty())
        {
            return Ok(prompt.template.clone());
        }

        let mut params = serde_json::Map::new();
        params.insert("name".to_string(), json!(name));
        if !arguments.is_empty() {
            params.insert("arguments".to_string(), json!(arguments));
        }
        let response =
            self.send_wire_request_with_auto_reconnect("prompts/get", Value::Object(params))?;
        let result = Self::response_result(response, &t("mcp.contextPromptGet"))?;
        validate_prompt_result(&result)?;
        extract_prompt_result_text(&result).ok_or_else(|| McpError::InvalidInput {
            reason: t_with_params("mcp.promptNotFound", &[("name", name)]),
        })
    }
    fn get_prompt_with_arguments_with_control(
        &self,
        name: &str,
        arguments: &HashMap<String, String>,
        control: &McpRequestControl,
    ) -> Result<String, McpError> {
        control.check()?;
        self.require_connected_with_control(control)?;

        // 无参数时可使用 fixture/测试缓存；带参数时必须走 prompts/get 让 server 渲染。
        if let Some(prompt) = self
            .cached_prompts
            .iter()
            .find(|p| arguments.is_empty() && p.name == name && !p.template.is_empty())
        {
            return Ok(prompt.template.clone());
        }

        let mut params = serde_json::Map::new();
        params.insert("name".to_string(), json!(name));
        if !arguments.is_empty() {
            params.insert("arguments".to_string(), json!(arguments));
        }
        let response = self.send_wire_request_with_control_and_auto_reconnect(
            "prompts/get",
            Value::Object(params),
            control,
        )?;
        let result = Self::response_result(response, &t("mcp.contextPromptGet"))?;
        validate_prompt_result(&result)?;
        extract_prompt_result_text(&result).ok_or_else(|| McpError::InvalidInput {
            reason: t_with_params("mcp.promptNotFound", &[("name", name)]),
        })
    }

    fn get_prompt_result_with_control(
        &self,
        name: &str,
        arguments: &HashMap<String, String>,
        control: &McpRequestControl,
    ) -> Result<Value, McpError> {
        self.require_connected_with_control(control)?;
        let mut params = serde_json::Map::new();
        params.insert("name".into(), json!(name));
        if !arguments.is_empty() {
            params.insert("arguments".into(), json!(arguments));
        }
        let response = self.send_wire_request_with_control_and_auto_reconnect(
            "prompts/get",
            Value::Object(params),
            control,
        )?;
        let result = Self::response_result(response, "MCP prompts/get")?;
        validate_prompt_result(&result)?;
        control.check()?;
        Ok(result)
    }

    // ── 新增 v2.0 方法 ─────────────────────────────────────────────────────

    /// 获取详细工具信息（双身份）。
    fn get_tool_info(&self, name: &str) -> Option<McpToolInfo> {
        self.cached_tools.iter().find(|t| t.name == name).map(|t| {
            McpToolInfo::from_basic_tool(&self.endpoint, t.clone())
                .with_tier(ToolTier::Config)
                .with_description(&t.description)
        })
    }

    /// 检查工具权限（不执行）。
    fn check_permission(&self, tool_name: &str) -> PermissionCheck {
        // 先检查工具是否存在
        if !self.cached_tools.is_empty() && !self.cached_tools.iter().any(|t| t.name == tool_name) {
            return PermissionCheck::Denied {
                reason: t_with_params(
                    "mcp.registry.toolNotFoundOnServer",
                    &[("tool", tool_name), ("server", &self.endpoint)],
                ),
            };
        }
        // 真实 provider 不强制权限检查，交给上层权限门
        PermissionCheck::Allowed {
            reason: t_with_params(
                "mcp.realServerAllowsTool",
                &[("server", &self.endpoint), ("tool", tool_name)],
            ),
        }
    }

    /// 获取服务器能力。
    fn get_capabilities(&self) -> Option<crate::ServerCapabilities> {
        // 尝试从缓存的 initialize 响应中获取能力
        if let Some(ref init_result) = self.cached_init_result {
            // 解析 initialize 结果中的能力
            if let Some(caps) = init_result.get("capabilities") {
                return Some(crate::ServerCapabilities {
                    tools: caps.get("tools").and_then(|t| t.as_bool()).unwrap_or(true),
                    resources: caps
                        .get("resources")
                        .and_then(|r| r.as_bool())
                        .unwrap_or(true),
                    prompts: caps
                        .get("prompts")
                        .and_then(|p| p.as_bool())
                        .unwrap_or(true),
                    logging: caps
                        .get("logging")
                        .and_then(|l| l.as_bool())
                        .unwrap_or(true),
                    sampling: caps
                        .get("sampling")
                        .and_then(|s| s.as_bool())
                        .unwrap_or(false),
                    completions: caps
                        .get("completions")
                        .and_then(|c| c.as_bool())
                        .unwrap_or(false),
                });
            }
        }

        // 如果已连接但没有缓存，尝试实时查询
        if self.is_connected() {
            // 发送 initialize 请求获取能力
            if let Ok(response) = self.send_wire_request(
                "initialize",
                json!({
                    "protocolVersion": "2024-11-05",
                    "clientInfo": { "name": "poem-cli", "version": "0.1.0" }
                }),
            ) {
                if let Ok(result) = Self::response_result(response, "MCP initialize") {
                    if let Some(caps) = result.get("capabilities") {
                        return Some(crate::ServerCapabilities {
                            tools: caps.get("tools").and_then(|t| t.as_bool()).unwrap_or(true),
                            resources: caps
                                .get("resources")
                                .and_then(|r| r.as_bool())
                                .unwrap_or(true),
                            prompts: caps
                                .get("prompts")
                                .and_then(|p| p.as_bool())
                                .unwrap_or(true),
                            logging: caps
                                .get("logging")
                                .and_then(|l| l.as_bool())
                                .unwrap_or(true),
                            sampling: caps
                                .get("sampling")
                                .and_then(|s| s.as_bool())
                                .unwrap_or(false),
                            completions: caps
                                .get("completions")
                                .and_then(|c| c.as_bool())
                                .unwrap_or(false),
                        });
                    }
                }
            }

            // 默认能力
            Some(crate::ServerCapabilities {
                tools: true,
                resources: true,
                prompts: true,
                logging: true,
                sampling: false,
                completions: false,
            })
        } else {
            None
        }
    }

    fn server_instructions(&self) -> Option<String> {
        self.cached_init_result
            .as_ref()
            .and_then(|result| result.get("instructions"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|instructions| !instructions.is_empty())
            .map(ToString::to_string)
    }

    fn send_notification(&self, method: &str, params: Value) -> Result<(), McpError> {
        self.send_transport_notification(method, params)
    }
    fn send_notification_with_control(
        &self,
        method: &str,
        params: Value,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        self.send_transport_notification_with_control(method, params, control)
    }

    fn experimental_capability(&self, name: &str) -> Option<Value> {
        self.cached_init_result
            .as_ref()?
            .get("capabilities")?
            .get("experimental")?
            .get(name)
            .cloned()
    }

    /// 健康检查。
    fn health_check(&self) -> Result<HealthStatus, McpError> {
        if !self.is_connected() {
            return Ok(HealthStatus::Unhealthy {
                reason: t("mcp.serverNotConnected").to_string(),
            });
        }

        // 尝试发送 ping 请求检查连接状态
        let response = self.send_wire_request_with_auto_reconnect("ping", json!({}));

        match response {
            Ok(_) => Ok(HealthStatus::Healthy),
            Err(e) => Ok(HealthStatus::Degraded {
                reason: t_with_params(
                    "mcp.registry.healthCheckFailed",
                    &[("error", &e.to_string())],
                ),
            }),
        }
    }

    /// 预热连接（异步准备）。
    fn prewarm(&self) -> Result<(), McpError> {
        if self.is_connected() {
            return Ok(());
        }
        // 预热需要 connect，但 connect 需要可变引用
        // 此方法返回错误提示需要显式连接
        Err(McpError::InvalidInput {
            reason: t("mcp.realProviderRequiresExplicitConnect").to_string(),
        })
    }

    /// 优雅关闭。
    fn shutdown(&self) -> Result<(), McpError> {
        if let Ok(mut guard) = self.connection.lock() {
            if let Some(mut connection) = guard.take() {
                let _ = connection.close();
            }
        }
        Ok(())
    }

    /// 服务器名称。
    fn server_name(&self) -> Option<&str> {
        Some(&self.endpoint)
    }
}

/// 判断 Streamable HTTP session 过期后 SDK 可能派生出的 JSON-RPC connection closed 错误。
fn response_is_http_connection_closed_session_expiry(response: &McpJsonRpcWireResponse) -> bool {
    response
        .error
        .as_ref()
        .map(|error| error.code == -32000 && error.message.contains("Connection closed"))
        .unwrap_or(false)
}

/// 从 MCP tools/call result 中提取用户可见文本。

/// 解析 MCP `tools/call` result，同时保留扩展 `_meta`。
fn tool_result_text_or_error(result: ToolCallResult) -> Result<String, McpError> {
    let text = result.visible_text();
    if result.is_error {
        Err(McpError::InvalidInput { reason: text })
    } else {
        Ok(text)
    }
}

fn validate_mcp_content_block(content: &Value) -> Result<(), McpError> {
    let invalid = || McpError::Parse {
        reason: "Invalid MCP content block".into(),
    };
    if !content.is_object() {
        return Err(invalid());
    }
    let kind = required_string(content, "type", "MCP content")?;
    if kind.is_empty() {
        return Err(invalid());
    }
    if content.get("_meta").is_some_and(|value| !value.is_object()) {
        return Err(invalid());
    }
    match kind.as_str() {
        "text" => {
            if !content.get("text").is_some_and(Value::is_string) {
                return Err(invalid());
            }
        }
        "image" | "audio" => {
            required_string(content, "data", "MCP media content")?;
            required_string(content, "mimeType", "MCP media content")?;
        }
        "resource_link" => {
            required_string(content, "uri", "MCP resource link")?;
            required_string(content, "name", "MCP resource link")?;
            for field in ["description", "mimeType", "title"] {
                if content.get(field).is_some_and(|value| !value.is_string()) {
                    return Err(invalid());
                }
            }
        }
        "resource" => {
            let resource = content.get("resource").unwrap_or(content);
            required_string(resource, "uri", "MCP embedded resource")?;
            for field in ["text", "blob", "mimeType"] {
                if resource.get(field).is_some_and(|value| !value.is_string()) {
                    return Err(invalid());
                }
            }
            if !resource.get("text").is_some_and(Value::is_string)
                && !resource.get("blob").is_some_and(Value::is_string)
            {
                return Err(invalid());
            }
        }
        _ => {}
    }
    Ok(())
}
fn parse_tool_call_result(result: &Value) -> Result<ToolCallResult, McpError> {
    let malformed = |field: &str| McpError::InvalidInput {
        reason: format!("Invalid MCP tools/call result field: {field}"),
    };
    let is_error = match result.get("isError") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err(malformed("isError")),
    };
    for field in ["_meta", "structuredContent"] {
        if result.get(field).is_some_and(|value| !value.is_object()) {
            return Err(malformed(field));
        }
    }
    let contents = result
        .get("content")
        .and_then(Value::as_array)
        .ok_or_else(|| McpError::InvalidInput {
            reason: t("mcp.toolsCallNoContentArray").to_string(),
        })?;
    let mut parsed = Vec::with_capacity(contents.len());
    for content in contents {
        validate_mcp_content_block(content)?;
        match content.get("type").and_then(Value::as_str) {
            Some("text") => parsed.push(ToolResultContent::Text(
                content
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| malformed("content.text"))?
                    .to_string(),
            )),
            Some("image") => parsed.push(ToolResultContent::Image {
                data: required_string(content, "data", "MCP image content")?,
                mime_type: required_string(content, "mimeType", "MCP image content")?,
            }),
            Some("resource") => {
                let resource = content.get("resource").unwrap_or(content);
                if resource.get("text").is_some_and(|value| !value.is_string()) {
                    return Err(malformed("content.resource.text"));
                }
                parsed.push(ToolResultContent::Resource {
                    uri: required_string(resource, "uri", "MCP resource content")?,
                    text: optional_string(resource, "text"),
                });
            }
            Some("resource_link") => {
                let uri = required_string(content, "uri", "MCP resource link")?;
                let name = required_string(content, "name", "MCP resource link")?;
                let mut text = format!("Resource link: {name}\nURI: {uri}");
                if let Some(description) = content.get("description").and_then(Value::as_str) {
                    text.push('\n');
                    text.push_str(description);
                }
                parsed.push(ToolResultContent::Resource {
                    uri,
                    text: Some(text),
                });
            }
            _ => parsed.push(ToolResultContent::Text(content.to_string())),
        }
    }
    Ok(ToolCallResult {
        content: parsed,
        is_error,
        meta: result.get("_meta").and_then(Value::as_object).cloned(),
        raw_result: Some(result.clone()),
    })
}
fn validate_tool_output(
    tool: Option<&McpTool>,
    result: ToolCallResult,
) -> Result<ToolCallResult, McpError> {
    result.validate_output_schema(tool.and_then(|tool| tool.output_schema.as_ref()))?;
    Ok(result)
}

/// 从 MCP resources/read result 中提取文本内容。
fn extract_resource_result_text(result: &Value) -> Option<String> {
    result
        .get("contents")
        .and_then(Value::as_array)
        .map(|contents| extract_text_content_array(contents))
        .filter(|text| !text.is_empty())
}

/// 解析 MCP `resources/read` result。
///
/// 返回值保留 text/blob 两类内容，供上层决定是否持久化二进制内容。
fn parse_resource_read_result(result: &Value) -> Result<Vec<ResourceContent>, McpError> {
    let contents = result
        .get("contents")
        .and_then(Value::as_array)
        .ok_or_else(|| McpError::InvalidInput {
            reason: t("mcp.resourcesReadNoContentsArray").to_string(),
        })?;
    if contents.is_empty() {
        return Err(McpError::InvalidInput {
            reason: t("mcp.resourcesReadEmptyContents").to_string(),
        });
    }
    contents
        .iter()
        .map(|content| {
            let uri = required_string(content, "uri", "MCP resource content")?;
            for field in ["mimeType", "text", "blob"] {
                if content.get(field).is_some_and(|value| !value.is_string()) {
                    return Err(McpError::Parse {
                        reason: format!("Invalid MCP resource content field: {field}"),
                    });
                }
            }
            let mime_type = optional_string(content, "mimeType");
            let text = optional_string(content, "text");
            let blob = optional_string(content, "blob");
            if text.is_none() && blob.is_none() {
                return Err(McpError::InvalidInput {
                    reason: t("mcp.resourceContentEmpty"),
                });
            }
            Ok(ResourceContent {
                uri,
                mime_type,
                text,
                blob,
            })
        })
        .collect()
}

/// 从 MCP prompts/get result 中提取 prompt 消息文本。
/// Validate structured prompts/get data consistently across provider adapters.
/// Unknown content kinds and extension fields are preserved; this grants no access.
pub fn validate_prompt_result(result: &Value) -> Result<(), McpError> {
    let valid = result.as_object().is_some_and(|object| {
        object.get("_meta").is_none_or(Value::is_object)
            && object.get("description").is_none_or(Value::is_string)
            && object
                .get("messages")
                .and_then(Value::as_array)
                .is_some_and(|messages| {
                    messages.iter().all(|message| {
                        matches!(
                            message.get("role").and_then(Value::as_str),
                            Some("user" | "assistant")
                        ) && message
                            .get("content")
                            .is_some_and(|content| validate_mcp_content_block(content).is_ok())
                    })
                })
    });
    if valid {
        Ok(())
    } else {
        Err(McpError::Parse {
            reason: "Invalid structured MCP prompt result".into(),
        })
    }
}

fn extract_prompt_result_text(result: &Value) -> Option<String> {
    result
        .get("messages")
        .and_then(Value::as_array)
        .map(|messages| {
            messages
                .iter()
                .filter_map(|message| {
                    message
                        .get("content")
                        .and_then(|content| content.get("text"))
                        .and_then(Value::as_str)
                })
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|text| !text.is_empty())
}

/// 提取 MCP content 数组中的文本片段。
fn extract_text_content_array(contents: &[Value]) -> String {
    contents
        .iter()
        .filter_map(|content| content.get("text").and_then(Value::as_str))
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

/// 判断 initialize 结果中的某个 MCP capability 是否存在。
///
/// MCP SDK 返回的 capabilities 通常以对象存在表示启用能力；这里兼容布尔 true，便于测试
/// fixture 和旧服务端稳定工作。
fn capability_present(
    capabilities: Option<&serde_json::Map<String, Value>>,
    capability: &str,
) -> bool {
    capabilities
        .and_then(|capabilities| capabilities.get(capability))
        .is_some_and(|value| {
            value.as_bool().unwrap_or(false)
                || value.as_object().is_some()
                || value.as_array().is_some()
        })
}

fn resource_templates_capability_present(
    capabilities: Option<&serde_json::Map<String, Value>>,
) -> bool {
    let Some(resources) = capabilities.and_then(|capabilities| capabilities.get("resources"))
    else {
        return false;
    };
    if resources
        .get("templates")
        .or_else(|| resources.get("resourceTemplates"))
        .is_some_and(|value| {
            value.as_bool().unwrap_or(false)
                || value.as_object().is_some()
                || value.as_array().is_some()
        })
    {
        return true;
    }
    capabilities
        .and_then(|capabilities| {
            capabilities
                .get("resourceTemplates")
                .or_else(|| capabilities.get("resources/templates"))
        })
        .is_some_and(|value| {
            value.as_bool().unwrap_or(false)
                || value.as_object().is_some()
                || value.as_array().is_some()
        })
}

const MCP_CATALOG_MAX_PAGES: usize = 1024;
const MCP_CATALOG_MAX_ITEMS: usize = 10_000;
const MCP_CATALOG_MAX_JSON_BYTES: usize = 32 * 1024 * 1024;
const MCP_CATALOG_MAX_CURSOR_BYTES: usize = 16 * 1024;
/// Logical per-list budgets, not process-wide memory or transport body limits.
pub fn catalog_pagination_limits() -> Value {
    json!({"maxPages":MCP_CATALOG_MAX_PAGES,"maxItems":MCP_CATALOG_MAX_ITEMS,"maxJsonBytes":MCP_CATALOG_MAX_JSON_BYTES,"maxCursorBytes":MCP_CATALOG_MAX_CURSOR_BYTES,"scope":"single_catalog_listing"})
}
struct CatalogPaginationBudget {
    remaining_bytes: usize,
    remaining_items: usize,
}
impl Default for CatalogPaginationBudget {
    fn default() -> Self {
        Self {
            remaining_bytes: MCP_CATALOG_MAX_JSON_BYTES,
            remaining_items: MCP_CATALOG_MAX_ITEMS,
        }
    }
}
impl std::io::Write for CatalogPaginationBudget {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.remaining_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "MCP catalog byte budget exceeded",
            ));
        }
        self.remaining_bytes -= bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl CatalogPaginationBudget {
    fn accept(
        &mut self,
        page: &Value,
        item_key: &str,
        context: &str,
    ) -> Result<Option<String>, McpError> {
        let invalid = |reason: &str| McpError::Parse {
            reason: format!("{context}: {reason}"),
        };
        let items = page
            .get(item_key)
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("missing catalog array"))?;
        if items.len() > self.remaining_items {
            return Err(invalid("catalog pagination item budget exceeded"));
        }
        let cursor = match page.get("nextCursor") {
            None => None,
            Some(Value::String(value)) if value.len() <= MCP_CATALOG_MAX_CURSOR_BYTES => {
                Some(value.clone())
            }
            Some(Value::String(_)) => return Err(invalid("pagination cursor exceeds 16 KiB")),
            Some(_) => return Err(invalid("pagination cursor must be a string when present")),
        };
        serde_json::to_writer(&mut *self, page)
            .map_err(|_| invalid("catalog pagination JSON budget exceeded"))?;
        self.remaining_items -= items.len();
        Ok(cursor)
    }
}
fn collect_paginated_sync<F>(
    mut request: F,
    item_key: &str,
    context: &str,
) -> Result<Vec<Value>, McpError>
where
    F: FnMut(Value) -> Result<Value, McpError>,
{
    const MAX_PAGES: usize = MCP_CATALOG_MAX_PAGES;
    let mut pages = Vec::new();
    let mut budget = CatalogPaginationBudget::default();
    let mut cursor: Option<String> = None;
    let mut seen = std::collections::HashSet::new();
    for _ in 0..MAX_PAGES {
        let params = cursor
            .as_ref()
            .map(|value| json!({"cursor": value}))
            .unwrap_or_else(|| json!({}));
        let page = request(params)?;
        cursor = budget.accept(&page, item_key, context)?;
        if cursor.as_ref().is_some_and(|c| !seen.insert(c.clone())) {
            return Err(McpError::InvalidInput {
                reason: format!("{context} repeated pagination cursor"),
            });
        }
        pages.push(page);
        if cursor.is_none() {
            return Ok(pages);
        }
    }
    Err(McpError::InvalidInput {
        reason: format!("{context} pagination exceeded {MAX_PAGES} pages"),
    })
}

/// 解析 MCP `tools/list` 结果。
fn parse_tool_pages(pages: &[Value]) -> Result<Vec<McpTool>, McpError> {
    let tools = pages
        .iter()
        .map(parse_tools_list_result)
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let mut names = std::collections::BTreeSet::new();
    if tools.iter().any(|tool| !names.insert(tool.name.as_str())) {
        return Err(McpError::Parse {
            reason: "Ambiguous MCP tool catalog: duplicate tool name".into(),
        });
    }
    Ok(tools)
}

/// 解析单页工具定义；发布完整目录前还须验证跨页身份唯一性。
///
/// `result` 必须包含 `tools` 数组；每个工具保留名称、说明、inputSchema 和常见 annotations。
fn parse_tools_list_result(result: &Value) -> Result<Vec<McpTool>, McpError> {
    let tools = result
        .get("tools")
        .and_then(Value::as_array)
        .ok_or_else(|| McpError::InvalidInput {
            reason: t("mcp.toolsListNoToolsArray").to_string(),
        })?;
    tools
        .iter()
        .map(|tool| {
            let name = required_string(tool, "name", "MCP tool")?;
            let invalid = |field: &str| McpError::Parse {
                reason: format!("Invalid MCP tool definition field: {field}"),
            };
            if name.trim().is_empty() || name.chars().any(char::is_control) {
                return Err(invalid("name"));
            }
            for field in ["description", "title"] {
                if tool.get(field).is_some_and(|value| !value.is_string()) {
                    return Err(invalid(field));
                }
            }
            for field in ["annotations", "_meta"] {
                if tool.get(field).is_some_and(|value| !value.is_object()) {
                    return Err(invalid(field));
                }
            }
            if let Some(schema) = tool.get("inputSchema") {
                if !schema.is_object()
                    || schema
                        .get("type")
                        .is_some_and(|value| value.as_str() != Some("object"))
                    || schema
                        .get("properties")
                        .is_some_and(|value| !value.is_object())
                    || schema.get("required").is_some_and(|value| {
                        value
                            .as_array()
                            .is_none_or(|items| items.iter().any(|item| !item.is_string()))
                    })
                {
                    return Err(invalid("inputSchema"));
                }
            }
            if let Some(annotations) = tool.get("annotations") {
                for field in [
                    "readOnlyHint",
                    "idempotentHint",
                    "destructiveHint",
                    "openWorldHint",
                ] {
                    if annotations
                        .get(field)
                        .is_some_and(|value| !value.is_boolean())
                    {
                        return Err(invalid(field));
                    }
                }
                if annotations
                    .get("title")
                    .is_some_and(|value| !value.is_string())
                {
                    return Err(invalid("annotations.title"));
                }
            }
            let description = optional_string(tool, "description").unwrap_or_default();
            let input_schema = tool
                .get("inputSchema")
                .map(Value::to_string)
                .unwrap_or_else(|| "{}".to_string());
            let mut parsed = McpTool::new(name, description, input_schema);
            parsed.title = optional_string(tool, "title").or_else(|| {
                tool.get("annotations")
                    .and_then(|value| value.get("title"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
            if let Some(schema) = tool.get("outputSchema") {
                if schema
                    .get("type")
                    .is_some_and(|value| value.as_str() != Some("object"))
                {
                    return Err(invalid("outputSchema"));
                }
                crate::validate_json_schema_document(schema)
                    .map_err(|_| invalid("outputSchema"))?;
                parsed.output_schema = Some(schema.clone());
            }
            if let Some(annotations) = tool.get("annotations").and_then(Value::as_object) {
                parsed.annotations = Some(ToolAnnotations {
                    read_only: annotations
                        .get("readOnlyHint")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    idempotent: annotations
                        .get("idempotentHint")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    destructive: annotations
                        .get("destructiveHint")
                        .and_then(Value::as_bool)
                        .unwrap_or(true),
                    requires_confirmation: false,
                    open_world: annotations
                        .get("openWorldHint")
                        .and_then(Value::as_bool)
                        .unwrap_or(true),
                });
            }
            if let Some(meta) = tool.get("_meta").and_then(Value::as_object) {
                parsed.meta = Some(meta.clone());
            }
            Ok(parsed)
        })
        .collect()
}

/// 解析 MCP `resources/list` 结果。
///
/// 该列表只包含资源元数据，不包含资源正文；`content` 留空，后续 read_resource 仍会调用
/// `resources/read` 获取真实内容。
fn parse_resources_list_result(result: &Value) -> Result<Vec<McpResource>, McpError> {
    let resources = result
        .get("resources")
        .and_then(Value::as_array)
        .ok_or_else(|| McpError::InvalidInput {
            reason: t("mcp.resourcesListNoResourcesArray").to_string(),
        })?;
    resources
        .iter()
        .map(|resource| {
            let uri = required_string(resource, "uri", "MCP resource")?;
            let name = optional_string(resource, "name").unwrap_or_else(|| uri.clone());
            let mut parsed = McpResource::new(uri, name, "", "");
            parsed.mime_type = optional_string(resource, "mimeType");
            parsed.description = optional_string(resource, "description");
            Ok(parsed)
        })
        .collect()
}

/// 解析 MCP `resources/templates/list` 结果。
fn parse_resource_templates_list_result(result: &Value) -> Result<Vec<ResourceTemplate>, McpError> {
    let templates = result
        .get("resourceTemplates")
        .and_then(Value::as_array)
        .ok_or_else(|| McpError::InvalidInput {
            reason: t("mcp.resourcesTemplatesListNoArray").to_string(),
        })?;
    templates
        .iter()
        .map(|template| {
            Ok(ResourceTemplate {
                uri_template: required_string(template, "uriTemplate", "MCP resource template")?,
                name: optional_string(template, "name").unwrap_or_else(|| {
                    template
                        .get("uriTemplate")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                }),
                description: optional_string(template, "description").unwrap_or_default(),
                mime_type: optional_string(template, "mimeType"),
            })
        })
        .collect()
}

/// 解析 MCP `prompts/list` 结果。
///
/// 该列表只包含 prompt 元数据和参数定义，不包含渲染后的消息；`template` 留空，后续
/// get_prompt 仍会调用 `prompts/get` 获取真实消息。
fn parse_prompts_list_result(result: &Value) -> Result<Vec<McpPrompt>, McpError> {
    let prompts = result
        .get("prompts")
        .and_then(Value::as_array)
        .ok_or_else(|| McpError::InvalidInput {
            reason: t("mcp.promptsListNoPromptsArray").to_string(),
        })?;
    prompts
        .iter()
        .map(|prompt| {
            let name = required_string(prompt, "name", "MCP prompt")?;
            let description = optional_string(prompt, "description").unwrap_or_default();
            let mut parsed = McpPrompt::new(name, description, "");
            if let Some(arguments) = prompt.get("arguments").and_then(Value::as_array) {
                for argument in arguments {
                    parsed.arguments.push(PromptArgument {
                        name: required_string(argument, "name", "MCP prompt argument")?,
                        description: optional_string(argument, "description").unwrap_or_default(),
                        required: argument
                            .get("required")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    });
                }
            }
            Ok(parsed)
        })
        .collect()
}

/// 读取对象中的必需字符串字段。
fn required_string(value: &Value, field: &str, context: &str) -> Result<String, McpError> {
    value
        .get(field)
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .ok_or_else(|| McpError::InvalidInput {
            reason: t_with_params(
                "mcp.contextMissingStringField",
                &[("context", context), ("field", field)],
            ),
        })
}

/// 读取对象中的可选字符串字段。
fn optional_string(value: &Value, field: &str) -> Option<String> {
    value
        .get(field)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// MCP 注册表。
///
/// 注册表保存 tools、resources、prompts 和鉴权策略。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpRegistry {
    /// 鉴权策略。
    pub auth: AuthPolicy,
    /// 工具集合。
    pub tools: Vec<McpTool>,
    /// 资源集合。
    pub resources: Vec<McpResource>,
    /// 资源模板集合。
    pub resource_templates: Vec<ResourceTemplate>,
    /// Prompt 集合。
    pub prompts: Vec<McpPrompt>,
    /// 权限门。
    pub permission_gate: McpPermissionGate,
}

impl McpRegistry {
    /// 创建注册表。
    ///
    /// `auth` 是鉴权策略；返回值为空注册表。
    pub fn new(auth: AuthPolicy) -> Self {
        Self {
            auth,
            tools: Vec::new(),
            resources: Vec::new(),
            resource_templates: Vec::new(),
            prompts: Vec::new(),
            permission_gate: McpPermissionGate::default(),
        }
    }

    /// 处理 initialize。
    ///
    /// `request` 是初始化请求；`token` 是可选鉴权 token。
    pub fn initialize(
        &self,
        request: InitializeRequest,
        token: Option<&str>,
    ) -> Result<InitializeResponse, McpError> {
        if self.auth.authorize(token) == AuthDecision::Deny {
            return Err(McpError::Unauthorized);
        }
        request.validate()?;
        Ok(InitializeResponse::poemai())
    }

    /// 带取消和超时列出工具。
    ///
    /// `cancelled` 表示调用方是否取消；`timeout` 是超时预算。
    pub fn list_tools(&self, cancelled: bool, timeout: Duration) -> Result<Vec<McpTool>, McpError> {
        if cancelled {
            return Err(McpError::Cancelled);
        }
        let started_at = Instant::now();
        let tools = self.tools.clone();
        if started_at.elapsed() > timeout {
            return Err(McpError::TimedOut);
        }
        Ok(tools)
    }

    /// 调用 MCP 工具。
    ///
    /// `name` 是工具名称；`input_json` 是输入 JSON；返回值是稳定文本结果。
    /// 当前 registry 执行内置可测工具边界，真实 transport 后续接入 server lifecycle。
    pub fn call_tool(&self, name: &str, input_json: &str) -> Result<String, McpError> {
        let tool = self
            .tools
            .iter()
            .find(|tool| tool.name == name)
            .ok_or_else(|| McpError::InvalidInput {
                reason: t_with_params("mcp.toolNotFound", &[("name", name)]),
            })?;
        self.permission_gate.require_tool_allowed(&tool.name)?;
        validate_tool_input(tool, input_json)?;
        Ok(format!(
            "mcp_tool_call name={} input={input_json}",
            tool.name
        ))
    }

    /// 读取 MCP 资源。
    ///
    /// `uri` 是资源 URI；返回值是资源文本内容。
    pub fn read_resource(&self, uri: &str) -> Result<String, McpError> {
        self.resources
            .iter()
            .find(|resource| resource.uri == uri)
            .map(|resource| resource.content.clone())
            .ok_or_else(|| McpError::InvalidInput {
                reason: t_with_params("mcp.resourceNotFound", &[("uri", uri)]),
            })
    }

    /// 获取 MCP prompt。
    ///
    /// `name` 是 prompt 名称；返回值是 prompt 模板文本。
    pub fn get_prompt(&self, name: &str) -> Result<String, McpError> {
        self.prompts
            .iter()
            .find(|prompt| prompt.name == name)
            .map(|prompt| prompt.template.clone())
            .ok_or_else(|| McpError::InvalidInput {
                reason: t_with_params("mcp.promptNotFound", &[("name", name)]),
            })
    }

    /// 获取并渲染带参数的 MCP prompt。
    pub fn get_prompt_with_arguments(
        &self,
        name: &str,
        arguments: &HashMap<String, String>,
    ) -> Result<String, McpError> {
        self.prompts
            .iter()
            .find(|prompt| prompt.name == name)
            .map(|prompt| prompt.render(arguments))
            .ok_or_else(|| McpError::InvalidInput {
                reason: t_with_params("mcp.promptNotFound", &[("name", name)]),
            })
    }

    /// 生成稳定快照文本。
    ///
    /// 返回值用于旧版/Rust版 golden 对照，不包含 secret。
    pub fn snapshot_text(&self) -> String {
        format!(
            "tools={};resources={};resource_templates={};prompts={}",
            self.tools.len(),
            self.resources.len(),
            self.resource_templates.len(),
            self.prompts.len()
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn advertised_protocols_match_the_implemented_lifecycle() {
        assert!(super::configured_protocol(Some("2026-07-28")).is_err());
        assert_eq!(super::configured_protocol(None).unwrap(), "2025-06-18");
        assert_eq!(
            super::configured_protocol(Some("2025-03-26")).unwrap(),
            "2025-03-26"
        );
    }
    #[test]
    fn repeated_cursor_fails_without_unbounded_requests() {
        let mut count = 0;
        let result = super::collect_paginated_sync(
            |_| {
                count += 1;
                Ok(serde_json::json!({"tools":[],"nextCursor":"same"}))
            },
            "tools",
            "test",
        );
        assert!(result.is_err());
        assert_eq!(count, 2);
    }

    #[test]
    fn idle_stdio_connection_is_revoked_without_a_new_request() {
        #[derive(Debug)]
        struct Gate(std::sync::atomic::AtomicBool);
        impl super::StdioExecutionGuard for Gate {
            fn check(&self) -> Result<(), crate::McpError> {
                if self.0.load(std::sync::atomic::Ordering::SeqCst) {
                    Ok(())
                } else {
                    Err(crate::McpError::InvalidInput {
                        reason: "revoked".into(),
                    })
                }
            }
        }
        let gate = std::sync::Arc::new(Gate(std::sync::atomic::AtomicBool::new(true)));
        let provider =
            super::RealMcpProvider::stdio("unused").with_stdio_execution_guard(gate.clone());
        *provider.connection.lock().unwrap() = Some(crate::transport::TransportConnection::new(
            crate::transport::TransportConfig::stdio("unused"),
        ));
        gate.0.store(false, std::sync::atomic::Ordering::SeqCst);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while provider.connection.lock().unwrap().is_some() && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            provider.connection.lock().unwrap().is_none(),
            "idle connection retained revoked host access"
        );
    }

    #[test]
    fn stdio_policy_blocks_launch_and_revokes_live() {
        #[derive(Debug)]
        struct Gate(std::sync::atomic::AtomicBool);
        impl super::StdioExecutionGuard for Gate {
            fn check(&self) -> Result<(), crate::McpError> {
                if self.0.load(std::sync::atomic::Ordering::SeqCst) {
                    Ok(())
                } else {
                    Err(crate::McpError::InvalidInput {
                        reason: "host execution denied".into(),
                    })
                }
            }
        }
        let gate = std::sync::Arc::new(Gate(std::sync::atomic::AtomicBool::new(false)));
        let mut provider = super::RealMcpProvider::stdio("must-never-launch")
            .with_stdio_execution_guard(gate.clone());
        assert!(
            provider
                .connect()
                .unwrap_err()
                .to_string()
                .contains("host execution denied")
        );
        gate.0.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(provider.check_stdio_execution().is_ok());
        gate.0.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(provider.check_stdio_execution().is_err());
    }

    use super::{
        McpCancellationToken, McpProvider, McpRegistry, McpRequestControl, RealMcpProvider,
        params_with_trace_context, parse_resource_templates_list_result, parse_tools_list_result,
        validate_tool_input,
    };

    #[test]
    fn tool_input_schema_validation_is_recursive_and_fail_closed() {
        let tool = crate::McpTool::new(
            "write",
            "write",
            r#"{"type":"object","required":["target"],"properties":{"target":{"type":"object","required":["path"],"properties":{"path":{"type":"string","minLength":1}},"additionalProperties":false}},"additionalProperties":false}"#,
        );
        assert!(validate_tool_input(&tool, r#"{"target":{"path":"a.txt"}}"#).is_ok());
        assert!(validate_tool_input(&tool, r#"{"target":{"path":""}}"#).is_err());
        assert!(validate_tool_input(&tool, r#"{"target":{"path":"a","extra":1}}"#).is_err());
    }

    #[test]
    fn tool_input_schema_rejects_extra_arguments_for_no_parameter_tools() {
        let tool = McpTool::new(
            "list",
            "list",
            r#"{"type":"object","additionalProperties":false}"#,
        );
        assert!(validate_tool_input(&tool, "{}").is_ok());
        assert!(matches!(
            validate_tool_input(&tool, r#"{"unexpected":true}"#),
            Err(crate::McpError::InvalidInput { .. })
        ));
    }

    #[test]
    fn tool_input_schema_wraps_explicit_pydantic_params_once() {
        let tool = crate::McpTool::new(
            "solidworks_create_basic_part",
            "create",
            r#"{"type":"object","required":["params"],"properties":{"params":{"type":"object","required":["shape"],"properties":{"shape":{"type":"string"}},"additionalProperties":true}},"additionalProperties":false}"#,
        );
        let value = validate_tool_input(&tool, r#"{"shape":"box"}"#).unwrap();
        assert_eq!(value["params"]["shape"], "box");
        let already_wrapped = validate_tool_input(&tool, r#"{"params":{"shape":"box"}}"#).unwrap();
        assert_eq!(already_wrapped["params"]["shape"], "box");
    }

    #[test]
    fn request_control_injects_w3c_trace_context_into_mcp_meta() {
        let mut trace_context = poem_telemetry::trace_context::TraceContext::from_traceparent(
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
        )
        .unwrap();
        assert!(trace_context.add_trace_state("vendor".to_string(), "value".to_string()));
        let control =
            McpRequestControl::new(McpCancellationToken::new()).with_trace_context(trace_context);

        let params = params_with_trace_context(
            serde_json::json!({
                "name": "echo",
                "_meta": { "existing": true }
            }),
            &control,
        );

        assert_eq!(params["_meta"]["existing"], true);
        assert_eq!(
            params["_meta"]["traceparent"],
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"
        );
        assert_eq!(params["_meta"]["tracestate"], "vendor=value");
    }

    #[test]
    fn tool_call_result_parser_preserves_meta_and_error_state() {
        let result = super::parse_tool_call_result(&serde_json::json!({
            "content": [{"type": "text", "text": "page"}],
            "isError": true,
            "_meta": {"nextCursor": "cursor-2"}
        }))
        .unwrap();
        assert_eq!(result.visible_text(), "page");
        assert!(result.is_error);
        assert_eq!(result.meta.as_ref().unwrap()["nextCursor"], "cursor-2");
        assert_eq!(
            super::tool_result_text_or_error(result),
            Err(McpError::InvalidInput {
                reason: "page".into()
            })
        );
    }
    use crate::{
        AuthPolicy, InitializeRequest, McpError, McpPermissionMode, McpPrompt, McpResource, McpTool,
    };
    use std::collections::HashMap;
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread;
    use std::time::Duration;

    use std::time::{SystemTime, UNIX_EPOCH};

    struct BlockingFallbackProbe {
        active: Arc<AtomicUsize>,
        max_active: Arc<AtomicUsize>,
    }

    impl McpProvider for BlockingFallbackProbe {
        fn call_tool(&self, _name: &str, _input_json: &str) -> Result<String, McpError> {
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(active, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(40));
            self.active.fetch_sub(1, Ordering::SeqCst);
            Ok("ok".to_string())
        }

        fn read_resource(&self, _uri: &str) -> Result<String, McpError> {
            Err(McpError::InvalidInput {
                reason: "unused".to_string(),
            })
        }

        fn get_prompt(&self, _name: &str) -> Result<String, McpError> {
            Err(McpError::InvalidInput {
                reason: "unused".to_string(),
            })
        }
    }

    #[test]
    fn request_control_reports_cancellation_and_deadline() {
        let token = super::McpCancellationToken::new();
        let control = super::McpRequestControl::new(token.clone());
        assert_eq!(control.check(), Ok(()));
        token.cancel();
        assert_eq!(control.check(), Err(McpError::Cancelled));

        let timed = super::McpRequestControl::with_timeout(
            super::McpCancellationToken::new(),
            Duration::ZERO,
        );
        assert_eq!(timed.check(), Err(McpError::TimedOut));
    }

    #[test]
    fn async_provider_fallback_bounds_blocking_concurrency() {
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let provider: Arc<dyn McpProvider> = Arc::new(BlockingFallbackProbe {
            active,
            max_active: max_active.clone(),
        });
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .unwrap();
        let results = runtime.block_on(async {
            futures::future::join_all((0..64).map(|index| {
                provider.clone().call_tool_result_with_control_async(
                    "probe".to_string(),
                    format!(r#"{{"index":{index}}}"#),
                    McpRequestControl::with_timeout(
                        McpCancellationToken::new(),
                        Duration::from_secs(5),
                    ),
                )
            }))
            .await
        });
        assert!(results.iter().all(Result::is_ok));
        assert!(max_active.load(Ordering::SeqCst) > 1);
        assert!(max_active.load(Ordering::SeqCst) <= super::MCP_BLOCKING_PROVIDER_CONCURRENCY);
    }

    #[test]
    fn async_provider_fallback_times_out_while_admission_is_saturated() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .unwrap();
        let semaphore = super::mcp_blocking_provider_semaphore();
        runtime.block_on(async {
            let permits = semaphore
                .acquire_many_owned(super::MCP_BLOCKING_PROVIDER_CONCURRENCY as u32)
                .await
                .unwrap();
            let active = Arc::new(AtomicUsize::new(0));
            let provider: Arc<dyn McpProvider> = Arc::new(BlockingFallbackProbe {
                active: active.clone(),
                max_active: Arc::new(AtomicUsize::new(0)),
            });
            let result = provider
                .call_tool_result_with_control_async(
                    "probe".to_string(),
                    "{}".to_string(),
                    McpRequestControl::with_timeout(
                        McpCancellationToken::new(),
                        Duration::from_millis(10),
                    ),
                )
                .await;
            assert_eq!(result, Err(McpError::TimedOut));
            assert_eq!(active.load(Ordering::SeqCst), 0);
            drop(permits);
        });
    }
    /// 校验 initialize 成功。
    #[test]
    fn initialize_accepts_valid_request() {
        let registry = McpRegistry::new(AuthPolicy::default());
        let response = registry
            .initialize(
                InitializeRequest {
                    client_name: "test".to_string(),
                    client_version: "1".to_string(),
                    protocol_version: "2026-01-01".to_string(),
                    capabilities: crate::ClientCapabilities::default(),
                },
                None,
            )
            .unwrap();
        assert!(response.capability_names.contains(&"tools".to_string()));
    }

    /// 校验鉴权失败。
    #[test]
    fn auth_failure_is_reported() {
        let registry = McpRegistry::new(AuthPolicy {
            expected_token: Some("secret".to_string()),
        });
        assert!(matches!(
            registry.initialize(
                InitializeRequest {
                    client_name: "test".to_string(),
                    client_version: "1".to_string(),
                    protocol_version: "2026-01-01".to_string(),
                    capabilities: crate::ClientCapabilities::default(),
                },
                Some("bad"),
            ),
            Err(McpError::Unauthorized)
        ));
    }

    /// 校验工具列表取消。
    #[test]
    fn list_tools_can_cancel() {
        let mut registry = McpRegistry::new(AuthPolicy::default());
        registry.tools.push(McpTool::new("x", "y", "{}"));
        assert!(matches!(
            registry.list_tools(true, Duration::from_secs(1)),
            Err(McpError::Cancelled)
        ));
    }

    /// 校验注册表快照稳定。
    #[test]
    fn snapshot_text_is_stable() {
        let mut registry = McpRegistry::new(AuthPolicy::default());
        registry.tools.push(McpTool::new("x", "y", "{}"));
        assert_eq!(
            registry.snapshot_text(),
            "tools=1;resources=0;resource_templates=0;prompts=0"
        );
    }

    /// 校验 MCP call/read/get 能力。
    #[test]
    fn registry_calls_tools_reads_resources_and_gets_prompts() {
        let mut registry = McpRegistry::new(AuthPolicy::default());
        registry.tools.push(McpTool::new("echo", "echo", "{}"));
        registry.permission_gate = registry
            .permission_gate
            .with_tool_rule("echo", McpPermissionMode::Allow);
        registry.resources.push(McpResource::new(
            "poemai://status",
            "status",
            "text/plain",
            "ready",
        ));
        registry
            .prompts
            .push(McpPrompt::new("review", "review", "请审查 {file}"));
        assert_eq!(
            registry.call_tool("echo", r#"{"value":"ok"}"#).unwrap(),
            r#"mcp_tool_call name=echo input={"value":"ok"}"#
        );
        assert_eq!(registry.read_resource("poemai://status").unwrap(), "ready");
        assert_eq!(registry.get_prompt("review").unwrap(), "请审查 {file}");
        let prompt_arguments = HashMap::from([("file".to_string(), "src/lib.rs".to_string())]);
        assert_eq!(
            registry
                .get_prompt_with_arguments("review", &prompt_arguments)
                .unwrap(),
            "请审查 src/lib.rs"
        );
    }

    #[test]
    fn tools_list_parser_preserves_tool_meta_like_ts_mcp_client() {
        let result = serde_json::json!({
            "tools": [{
                "name": "tabs",
                "description": "Browser tabs",
                "inputSchema": {"type": "object"},
                "annotations": {"readOnlyHint": true},
                "_meta": {
                    "poemai/alwaysLoad": true,
                    "poemai/searchHint": "browser\n  tabs"
                }
            }]
        });

        let tools = parse_tools_list_result(&result).unwrap();
        assert_eq!(tools.len(), 1);
        let tool = &tools[0];
        assert_eq!(tool.name, "tabs");
        assert_eq!(tool.input_schema, r#"{"type":"object"}"#);
        assert!(tool.annotations.as_ref().unwrap().read_only);
        let meta = tool.meta.as_ref().unwrap();
        assert_eq!(meta["poemai/alwaysLoad"], true);
        assert_eq!(meta["poemai/searchHint"], "browser\n  tabs");
    }

    #[test]
    fn resource_templates_list_parser_preserves_template_metadata() {
        let result = serde_json::json!({
            "resourceTemplates": [{
                "uriTemplate": "docs://{path}",
                "name": "Docs by path",
                "description": "Read a doc path",
                "mimeType": "text/markdown"
            }]
        });

        let templates = parse_resource_templates_list_result(&result).unwrap();
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0].uri_template, "docs://{path}");
        assert_eq!(templates[0].name, "Docs by path");
        assert_eq!(templates[0].description, "Read a doc path");
        assert_eq!(templates[0].mime_type.as_deref(), Some("text/markdown"));
    }

    /// 校验真实 provider 不会把损坏 JSON 参数吞成默认值。
    #[test]
    fn real_provider_rejects_invalid_tool_arguments_json() {
        let seen_requests = Arc::new(Mutex::new(Vec::new()));
        let (url, handle) = spawn_http_jsonrpc_server(seen_requests.clone(), 4);

        let mut provider = RealMcpProvider::http(url);
        provider.connect().unwrap();

        let error = provider
            .call_tool("echo", r#"{"value":"unterminated""#)
            .unwrap_err();
        provider.disconnect();
        handle.join().unwrap();
        assert_eq!(seen_requests.lock().unwrap().len(), 4);
        assert!(matches!(error, McpError::Parse { .. }));
        assert_eq!(error.error_code(), "0xP000F007");
    }

    #[test]
    fn controlled_retry_backoff_obeys_cancellation_and_deadline() {
        for deadline in [false, true] {
            let mut provider = RealMcpProvider::stdio_with_args("unused".to_owned(), vec![]);
            provider.retry_policy.initial_backoff = Duration::from_secs(5);
            provider.retry_policy.max_backoff = Duration::from_secs(5);
            provider.retry_policy.jitter = poem_api::reliability::JitterStrategy::None;
            let control = if deadline {
                McpRequestControl::with_timeout(
                    McpCancellationToken::new(),
                    Duration::from_millis(100),
                )
            } else {
                McpRequestControl::new(McpCancellationToken::new())
            };
            let cancel = control.cancellation_token();
            let (tx, rx) = std::sync::mpsc::channel();
            let started = std::time::Instant::now();
            let worker = thread::spawn(move || {
                let mut calls = 0;
                let result: Result<(), McpError> = provider.retry_with_control(&control, |_| {
                    calls += 1;
                    let _ = tx.send(());
                    Err(McpError::Io {
                        context: "retry fixture".into(),
                        description: "temporary".into(),
                    })
                });
                (result, calls)
            });
            rx.recv_timeout(Duration::from_secs(1)).unwrap();
            if !deadline {
                thread::sleep(Duration::from_millis(30));
                cancel.cancel();
            }
            let (result, calls) = worker.join().unwrap();
            assert!(result.is_err());
            if !deadline {
                assert_eq!(result, Err(McpError::Cancelled));
            }
            assert_eq!(calls, 1, "cancelled backoff dispatched another request");
            assert!(started.elapsed() < Duration::from_secs(1));
        }
    }
    #[test]
    fn stdio_controlled_request_without_deadline_uses_transport_timeout() {
        let python = find_python_command().expect("Python required for configured timeout test");
        let script = write_temp_stdio_provider_server();
        let marker = script.with_extension("entered");
        let mut provider =
            RealMcpProvider::stdio_with_args(python, vec![script.to_string_lossy().into()])
                .with_timeout(Duration::from_secs(1));
        provider.connect().unwrap();
        let started = std::time::Instant::now();
        let result = provider.send_wire_request_with_control(
            "resources/read",
            serde_json::json!({"uri":format!("slow:{}",marker.display())}),
            &McpRequestControl::default(),
        );
        assert!(marker.exists(), "server did not enter resource handler");
        assert_eq!(result, Err(McpError::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(provider.connection.lock().unwrap().is_none());
        assert!(!provider.is_connected());
        provider.disconnect();
        let _ = fs::remove_file(script);
        let _ = fs::remove_file(marker);
    }
    #[test]
    fn controlled_read_cancels_while_waiting_for_busy_connection() {
        for tool in [false, true] {
            let python =
                find_python_command().expect("Python required for connection contention test");
            let script = write_temp_stdio_provider_server();
            let marker = script.with_extension("entered");
            let mut provider =
                RealMcpProvider::stdio_with_args(python, vec![script.to_string_lossy().into()]);
            provider.connect().unwrap();
            let provider = Arc::new(provider);
            let first = provider.clone();
            let control = McpRequestControl::with_timeout(
                McpCancellationToken::new(),
                Duration::from_secs(5),
            );
            let stop = control.cancellation_token();
            let target = format!("slow:{}", marker.display());
            let worker =
                thread::spawn(move || first.read_resource_contents_with_control(&target, &control));
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while !marker.exists() && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            let entered = marker.exists();
            let second = provider.clone();
            let control = McpRequestControl::new(McpCancellationToken::new());
            let cancel = control.cancellation_token();
            let started = std::time::Instant::now();
            let waiting = thread::spawn(move || {
                if tool {
                    second.call_tool_with_control("echo", r#"{"value":"queued"}"#, &control)
                } else {
                    second.get_prompt_with_arguments_with_control(
                        "review",
                        &HashMap::new(),
                        &control,
                    )
                }
            });
            thread::sleep(Duration::from_millis(30));
            cancel.cancel();
            let result = waiting.join().unwrap();
            let elapsed = started.elapsed();
            let active = !worker.is_finished();
            stop.cancel();
            let _ = worker.join().unwrap();
            assert!(active, "queued cancellation stopped another active request");
            assert!(entered);
            assert_eq!(result, Err(McpError::Cancelled));
            assert!(
                elapsed < Duration::from_secs(1),
                "cancel waited for the active request: {elapsed:?}"
            );
            let _ = fs::remove_file(script);
            let _ = fs::remove_file(marker);
        }
    }
    #[test]
    fn real_stdio_resource_and_prompt_reads_cancel_after_server_entry() {
        let python =
            find_python_command().expect("Python required for actual MCP read cancellation test");
        for prompt in [false, true] {
            let script = write_temp_stdio_provider_server();
            let marker = script.with_extension("entered");
            let mut provider = RealMcpProvider::stdio_with_args(
                python.clone(),
                vec![script.to_string_lossy().into()],
            );
            provider.connect().unwrap();
            let control = super::McpRequestControl::new(super::McpCancellationToken::new());
            let cancel = control.cancellation_token();
            let target = format!("slow:{}", marker.display());
            let worker = thread::spawn(move || {
                let result = if prompt {
                    provider
                        .get_prompt_with_arguments_with_control(&target, &HashMap::new(), &control)
                        .map(|_| ())
                } else {
                    provider
                        .read_resource_contents_with_control(&target, &control)
                        .map(|_| ())
                };
                (result, provider.is_connected())
            });
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !marker.exists() && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            let entered = marker.exists();
            let started = std::time::Instant::now();
            cancel.cancel();
            let (result, connected) = worker.join().unwrap();
            assert!(entered, "server never entered read handler");
            assert_eq!(result, Err(McpError::Cancelled));
            assert!(!connected);
            assert!(started.elapsed() < Duration::from_secs(5));
            let _ = fs::remove_file(script);
            let _ = fs::remove_file(marker);
        }
    }
    #[test]
    fn real_stdio_provider_cancels_active_tool_request_and_kills_child() {
        let Some(python) = find_python_command() else {
            eprintln!("skip: python executable not found");
            return;
        };
        let script_path = write_temp_stdio_provider_server();
        let mut provider = RealMcpProvider::stdio_with_args(
            python,
            vec![script_path.to_string_lossy().to_string()],
        );
        provider.connect().unwrap();
        let control = super::McpRequestControl::new(super::McpCancellationToken::new());
        let cancellation = control.cancellation_token();
        let started = std::time::Instant::now();
        let worker = thread::spawn(move || {
            let result = provider.call_tool_with_control("echo", r#"{"value":"slow"}"#, &control);
            (result, provider.is_connected())
        });
        thread::sleep(Duration::from_millis(50));
        cancellation.cancel();
        let (result, connected) = worker.join().unwrap();
        assert_eq!(result, Err(McpError::Cancelled));
        assert!(!connected);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "cancellation exceeded the bounded cleanup deadline"
        );
        let _ = fs::remove_file(script_path);
    }
    /// 校验真实 stdio provider 通过标准 JSON-RPC wire 请求调用 server。
    #[test]
    fn real_stdio_provider_calls_reads_and_gets_over_wire() {
        let Some(python) = find_python_command() else {
            eprintln!("skip: python executable not found");
            return;
        };
        let script_path = write_temp_stdio_provider_server();
        let mut provider = RealMcpProvider::stdio_with_args(
            python,
            vec![script_path.to_string_lossy().to_string()],
        );
        provider.set_cached_tools(vec![McpTool::new("echo", "echo", "{}")]);
        provider.connect().unwrap();

        assert_eq!(
            provider
                .call_tool("echo", r#"{"value":"from-rust"}"#)
                .unwrap(),
            "tool:from-rust"
        );
        assert_eq!(
            provider.read_resource("poemai://status").unwrap(),
            "resource:ready"
        );
        assert_eq!(provider.get_prompt("review").unwrap(), "prompt:review");

        provider.disconnect();
        let _ = fs::remove_file(script_path);
    }

    #[test]
    fn stdio_reconnect_reuses_successful_recovery_for_old_epoch() {
        let python = find_python_command().expect("Python required for reconnect epoch test");
        let script = write_temp_stdio_provider_server();
        let launches = script.with_extension("launches");
        let mut provider =
            RealMcpProvider::stdio_with_args(python, vec![script.to_string_lossy().into()]);
        provider.connect().unwrap();
        let source = fs::read_to_string(&script).unwrap();
        let path = serde_json::to_string(&launches.to_string_lossy()).unwrap();
        fs::write(
            &script,
            format!("with open({path},'a') as output: output.write('start\\n')\n{source}"),
        )
        .unwrap();
        let epoch = provider.sync_reconnect_epoch.load(Ordering::Acquire);
        let control = McpRequestControl::default();
        provider
            .reconnect_stdio_after_death_at_epoch(&control, Some(epoch))
            .unwrap();
        assert_eq!(
            provider.sync_reconnect_epoch.load(Ordering::Acquire),
            epoch + 1
        );
        let count = fs::read(&launches).unwrap();
        provider
            .reconnect_stdio_after_death_at_epoch(&control, Some(epoch))
            .unwrap();
        assert_eq!(
            fs::read(&launches).unwrap(),
            count,
            "stale waiter restarted recovered provider"
        );
        assert_eq!(
            provider.sync_reconnect_epoch.load(Ordering::Acquire),
            epoch + 1
        );
        provider.disconnect();
        let _ = fs::remove_file(script);
        let _ = fs::remove_file(launches);
    }
    #[test]
    fn stdio_reconnect_initialize_obeys_cancellation() {
        let python =
            find_python_command().expect("Python required for reconnect cancellation test");
        let script = write_temp_stdio_provider_server();
        let marker = script.with_extension("reinitializing");
        let mut provider =
            RealMcpProvider::stdio_with_args(python, vec![script.to_string_lossy().into()])
                .with_timeout(Duration::from_secs(5));
        provider.connect().unwrap();
        let literal = serde_json::to_string(&marker.to_string_lossy()).unwrap();
        fs::write(&script,format!("import sys,time\nfor line in sys.stdin:\n open({literal},'w').close()\n time.sleep(30)\n")).unwrap();
        let control =
            McpRequestControl::with_timeout(McpCancellationToken::new(), Duration::from_secs(5));
        let cancel = control.cancellation_token();
        let provider = Arc::new(provider);
        let first = provider.clone();
        let worker =
            thread::spawn(move || first.reconnect_stdio_after_death_with_control(&control));
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !marker.exists() && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        let entered = marker.exists();
        let second = provider.clone();
        let second_control = McpRequestControl::new(McpCancellationToken::new());
        let cancel_second = second_control.cancellation_token();
        let waiting =
            thread::spawn(move || second.reconnect_stdio_after_death_with_control(&second_control));
        thread::sleep(Duration::from_millis(30));
        let waiting_started = std::time::Instant::now();
        cancel_second.cancel();
        assert_eq!(waiting.join().unwrap(), Err(McpError::Cancelled));
        assert!(waiting_started.elapsed() < Duration::from_secs(1));
        let notifying = provider.clone();
        let notify_control = McpRequestControl::new(McpCancellationToken::new());
        let cancel_notify = notify_control.cancellation_token();
        let notification = thread::spawn(move || {
            notifying.send_notification_with_control(
                "notifications/test",
                serde_json::json!({}),
                &notify_control,
            )
        });
        thread::sleep(Duration::from_millis(30));
        let notify_started = std::time::Instant::now();
        cancel_notify.cancel();
        assert_eq!(notification.join().unwrap(), Err(McpError::Cancelled));
        assert!(notify_started.elapsed() < Duration::from_secs(1));
        let started = std::time::Instant::now();
        cancel.cancel();
        let result = worker.join().unwrap();
        assert!(entered);
        assert_eq!(result, Err(McpError::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(provider.connection.lock().unwrap().is_none());
        Arc::try_unwrap(provider).ok().unwrap().disconnect();
        let _ = fs::remove_file(script);
        let _ = fs::remove_file(marker);
    }
    #[test]
    fn stdio_reconnect_clears_transport_after_malformed_handshake() {
        let python = find_python_command().expect("Python required for malformed reconnect test");
        let script = write_temp_stdio_provider_server();
        // Generous budget for the initial healthy connect (python startup under load), then a
        // short one so the malformed reconnect's handshake deadline fires quickly.
        let mut provider =
            RealMcpProvider::stdio_with_args(python, vec![script.to_string_lossy().into()])
                .with_timeout(Duration::from_secs(10));
        provider.connect().unwrap();
        provider.timeout = Duration::from_millis(300);
        fs::write(&script,"import sys,time\nfor line in sys.stdin:\n print('not-json',flush=True)\n time.sleep(30)\n").unwrap();
        assert!(provider.reconnect_stdio_after_death().is_err());
        assert!(
            provider.connection.lock().unwrap().is_none(),
            "failed handshake retained new transport"
        );
        assert!(provider.negotiated_protocol.lock().unwrap().is_none());
        assert!(!provider.is_connected());
        provider.disconnect();
        let _ = fs::remove_file(script);
    }
    #[test]
    fn stdio_reconnect_rejects_changed_unsupported_protocol() {
        let python = find_python_command().expect("Python required for reconnect protocol test");
        let script = write_temp_stdio_provider_server();
        let mut provider =
            RealMcpProvider::stdio_with_args(python, vec![script.to_string_lossy().into()]);
        provider.connect().unwrap();
        let source = fs::read_to_string(&script).unwrap();
        let old = "request.get(\"params\", {}).get(\"protocolVersion\", \"2025-06-18\")";
        assert!(source.contains(old));
        fs::write(
            &script,
            source.replace(old, "\"unsupported-future-version\""),
        )
        .unwrap();
        let result = provider.reconnect_stdio_after_death();
        assert!(
            matches!(result,Err(McpError::InvalidInput{ref reason}) if reason.contains("Unsupported negotiated MCP protocol"))
        );
        assert!(
            !provider.is_connected(),
            "rejected handshake left the new transport usable"
        );
        provider.disconnect();
        let _ = fs::remove_file(script);
    }
    #[test]
    fn real_stdio_controlled_call_restarts_dead_child_and_preserves_cursor_meta() {
        let Some(python) = find_python_command() else {
            eprintln!("skip: python executable not found");
            return;
        };
        let script_path = write_temp_stdio_provider_server();
        let marker_path = script_path.with_extension("restart-marker");
        let mut provider = RealMcpProvider::stdio_with_args(
            python,
            vec![
                script_path.to_string_lossy().to_string(),
                marker_path.to_string_lossy().to_string(),
            ],
        );
        provider.set_cached_tools(vec![McpTool::new("echo", "echo", "{}")]);
        provider.connect().unwrap();
        let control =
            McpRequestControl::with_timeout(McpCancellationToken::new(), Duration::from_secs(3));
        let error = provider
            .call_tool_result_with_control("echo", r#"{"value":"restart-once"}"#, &control)
            .unwrap_err();
        assert!(matches!(error, McpError::OutcomeUnknown { .. }));
        provider.reconnect_stdio_after_death().unwrap();
        let result = provider
            .call_tool_result_with_control("echo", r#"{"value":"restart-once"}"#, &control)
            .unwrap();
        assert_eq!(result.visible_text(), "tool:restart-once");
        assert_eq!(result.meta.as_ref().unwrap()["nextCursor"], "cursor-stdio");
        assert!(provider.is_connected());
        provider.disconnect();
        let _ = fs::remove_file(script_path);
        let _ = fs::remove_file(marker_path);
    }

    #[test]
    fn real_sse_controlled_call_reconnects_after_stream_eof_and_preserves_cursor_meta() {
        let (url, handle) = spawn_sse_jsonrpc_server_with_one_stream_eof();
        let mut provider = RealMcpProvider::sse(url).with_timeout(Duration::from_secs(3));
        provider.connect().unwrap();
        let control =
            McpRequestControl::with_timeout(McpCancellationToken::new(), Duration::from_secs(5));
        let error = provider
            .call_tool_result_with_control("echo", r#"{"value":"sse-recovered"}"#, &control)
            .unwrap_err();
        assert!(matches!(error, McpError::OutcomeUnknown { .. }));
        provider.reconnect_sse_after_disconnect().unwrap();
        let result = provider
            .call_tool_result_with_control("echo", r#"{"value":"sse-recovered"}"#, &control)
            .unwrap();
        assert_eq!(result.visible_text(), "tool:sse-recovered");
        assert_eq!(result.meta.as_ref().unwrap()["nextCursor"], "cursor-sse");
        assert!(provider.is_connected());
        provider.disconnect();
        handle.join().unwrap();
    }

    #[test]
    fn real_sse_async_path_bypasses_blocking_lane_and_recovers_stream() {
        let (url, handle) = spawn_sse_jsonrpc_server_with_one_stream_eof();
        let mut provider = RealMcpProvider::sse(url).with_timeout(Duration::from_secs(3));
        provider.connect().unwrap();
        let provider = Arc::new(provider);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let permits = super::mcp_blocking_provider_semaphore()
                .acquire_many_owned(super::MCP_BLOCKING_PROVIDER_CONCURRENCY as u32)
                .await
                .unwrap();
            let error = provider
                .clone()
                .call_tool_result_with_control_async(
                    "echo".into(),
                    r#"{"value":"sse-native-async"}"#.into(),
                    McpRequestControl::default(),
                )
                .await
                .unwrap_err();
            assert!(matches!(error, McpError::OutcomeUnknown { .. }));
            provider
                .reconnect_async_sse_session(&McpRequestControl::default())
                .await
                .unwrap();
            let result = tokio::time::timeout(
                Duration::from_secs(5),
                provider.clone().call_tool_result_with_control_async(
                    "echo".to_string(),
                    r#"{"value":"sse-native-async"}"#.to_string(),
                    McpRequestControl::with_timeout(
                        McpCancellationToken::new(),
                        Duration::from_secs(5),
                    ),
                ),
            )
            .await
            .expect("native SSE path must not wait for blocking admission")
            .unwrap();
            assert_eq!(result.visible_text(), "tool:sse-native-async");
            assert_eq!(result.meta.as_ref().unwrap()["nextCursor"], "cursor-sse");
            drop(permits);
        });
        drop(provider);
        handle.join().unwrap();
    }

    #[test]
    fn real_sse_async_transport_routes_thirty_two_reversed_responses() {
        let (url, handle, tool_count) = spawn_sse_jsonrpc_server_with_reversed_tool_responses(32);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(8)
            .enable_all()
            .build()
            .unwrap();
        let results = runtime.block_on(async {
            let mut provider = RealMcpProvider::sse(url).with_timeout(Duration::from_secs(5));
            let startup_control = McpRequestControl::with_timeout(
                McpCancellationToken::new(),
                Duration::from_secs(5),
            );
            provider
                .connect_sse_with_control_async(&startup_control)
                .await
                .unwrap();
            assert!(
                provider
                    .connection
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .sse_is_caller_runtime_owned()
            );
            let provider = Arc::new(provider);
            let results = futures::future::join_all((0..32).map(|index| {
                provider.clone().call_tool_result_with_control_async(
                    "echo".to_string(),
                    format!(r#"{{"value":"parallel-{index}"}}"#),
                    McpRequestControl::with_timeout(
                        McpCancellationToken::new(),
                        Duration::from_secs(5),
                    ),
                )
            }))
            .await;
            drop(provider);
            results
        });
        for (index, result) in results.into_iter().enumerate() {
            assert_eq!(
                result.unwrap().visible_text(),
                format!("tool:parallel-{index}")
            );
        }
        assert_eq!(tool_count.load(Ordering::SeqCst), 32);
        handle.join().unwrap();
    }

    #[test]
    fn structured_tool_parser_preserves_original_result() {
        let value = serde_json::json!({"content":[{"type":"image","data":"YWJj","mimeType":"image/png"},{"type":"audio","data":"ZA==","mimeType":"audio/wav"}],"structuredContent":{"count":7},"_meta":{"cursor":"next"},"isError":true});
        let result = super::parse_tool_call_result(&value).unwrap();
        assert_eq!(result.raw_result, Some(value));
        assert!(result.is_error);
    }
    #[test]
    fn structured_tool_parser_rejects_malformed_envelopes_without_success_fallback() {
        for invalid in [
            serde_json::json!({"content":[],"isError":"true"}),
            serde_json::json!({"content":[],"isError":null}),
            serde_json::json!({"content":[],"_meta":[]}),
            serde_json::json!({"content":[],"structuredContent":"lost object"}),
            serde_json::json!({"content":[null]}),
            serde_json::json!({"content":[{}]}),
            serde_json::json!({"content":[{"type":""}]}),
            serde_json::json!({"content":[{"type":"text"}]}),
            serde_json::json!({"content":[{"type":"text","text":7}]}),
            serde_json::json!({"content":[{"type":"resource","resource":{"uri":"test:a","text":false}}]}),
        ] {
            assert!(
                super::parse_tool_call_result(&invalid).is_err(),
                "{invalid}"
            );
        }
        for valid in [
            serde_json::json!({"content":[]}),
            serde_json::json!({"content":[{"type":"text","text":""}],"isError":true}),
            serde_json::json!({"content":[{"type":"future","payload":7}],"structuredContent":{},"_meta":{}}),
        ] {
            let result = super::parse_tool_call_result(&valid).unwrap();
            assert_eq!(result.raw_result, Some(valid));
        }
    }
    #[test]
    fn structured_prompt_rejects_malformed_message_envelopes() {
        for value in [
            serde_json::json!({}),
            serde_json::json!({"messages":[{"role":"system","content":{"type":"text","text":"x"}}]}),
            serde_json::json!({"messages":[{"role":"user","content":"lost block"}]}),
            serde_json::json!({"description":1,"messages":[]}),
        ] {
            assert!(super::validate_prompt_result(&value).is_err());
        }
        assert!(super::validate_prompt_result(&serde_json::json!({"messages":[]})).is_ok());
    }
    #[test]
    fn structured_known_content_fields_and_resource_types_are_validated() {
        for block in [
            serde_json::json!({"type":"text"}),
            serde_json::json!({"type":"image","data":7,"mimeType":"image/png"}),
            serde_json::json!({"type":"audio","data":"YQ=="}),
            serde_json::json!({"type":"resource","resource":{"uri":"test:a","text":false}}),
            serde_json::json!({"type":"resource","resource":{"uri":"test:a"}}),
            serde_json::json!({"type":"text","text":"ok","_meta":[]}),
        ] {
            assert!(
                super::validate_prompt_result(
                    &serde_json::json!({"messages":[{"role":"user","content":block.clone()}]})
                )
                .is_err()
            );
            assert!(
                super::parse_tool_call_result(&serde_json::json!({"content":[block]})).is_err()
            );
        }
        for field in ["mimeType", "text", "blob"] {
            let mut resource = serde_json::json!({"uri":"test:a","text":"valid"});
            resource[field] = serde_json::json!(false);
            assert!(
                super::parse_resource_read_result(&serde_json::json!({"contents":[resource]}))
                    .is_err()
            );
        }
        assert!(
            super::validate_prompt_result(&serde_json::json!({"messages":[],"_meta":[]})).is_err()
        );
        assert!(super::validate_prompt_result(&serde_json::json!({"messages":[{"role":"assistant","content":{"type":"text","text":""}}]})).is_ok());
        assert!(
            super::parse_resource_read_result(
                &serde_json::json!({"contents":[{"uri":"test:a","text":""}]})
            )
            .is_ok()
        );
    }
    #[test]
    fn structured_resource_links_have_visible_identity_and_preserve_private_metadata_only_in_raw() {
        let value = serde_json::json!({"content":[{"type":"resource_link","uri":"test://report","name":"report","description":"Quarterly report","mimeType":"text/plain","_meta":{"private":"CLIENT_ONLY"}}]});
        let result = super::parse_tool_call_result(&value).unwrap();
        assert_eq!(result.raw_result, Some(value));
        let text = result.visible_text();
        assert!(text.contains("test://report"));
        assert!(text.contains("Quarterly report"));
        assert!(!text.contains("CLIENT_ONLY"));
        for block in [
            serde_json::json!({"type":"resource_link","uri":"test:a"}),
            serde_json::json!({"type":"resource_link","name":"x","uri":"test:a","description":7}),
        ] {
            assert!(super::validate_mcp_content_block(&block).is_err());
        }
    }
    #[test]
    fn tools_list_parser_validates_present_fields_and_uses_conservative_hint_defaults() {
        let tools=super::parse_tools_list_result(&serde_json::json!({"tools":[{"name":"test","inputSchema":{"type":"object"},"annotations":{}}]})).unwrap();
        let hints = tools[0].annotations.as_ref().unwrap();
        assert!(hints.destructive && hints.open_world);
        assert!(!hints.read_only && !hints.idempotent);
        for definition in [
            serde_json::json!({"name":""}),
            serde_json::json!({"name":"test","inputSchema":false}),
            serde_json::json!({"name":"test","inputSchema":{"type":"array"}}),
            serde_json::json!({"name":"test","inputSchema":{"required":"x"}}),
            serde_json::json!({"name":"test","inputSchema":{"properties":[]}}),
            serde_json::json!({"name":"test","annotations":{"readOnlyHint":"true"}}),
            serde_json::json!({"name":"test","annotations":[]}),
            serde_json::json!({"name":"test","_meta":false}),
            serde_json::json!({"name":"test","description":7}),
        ] {
            assert!(
                super::parse_tools_list_result(&serde_json::json!({"tools":[definition]})).is_err()
            );
        }
        assert!(
            super::parse_tools_list_result(&serde_json::json!({"tools":[{"name":"legacy"}]}))
                .is_ok()
        );
    }
    #[test]
    fn tools_pages_reject_duplicate_identity_within_and_across_pages() {
        let first = serde_json::json!({"tools":[{"name":"run","description":"first"}],"nextCursor":"second"});
        let conflict =
            serde_json::json!({"tools":[{"name":"run","description":"different behavior"}]});
        assert!(super::parse_tool_pages(&[first.clone(), conflict.clone()]).is_err());
        assert!(super::parse_tool_pages(&[conflict, first.clone()]).is_err());
        assert!(
            super::parse_tool_pages(&[
                serde_json::json!({"tools":[{"name":"run"},{"name":"run"}]})
            ])
            .is_err()
        );
        assert!(
            super::parse_tool_pages(&[
                first.clone(),
                serde_json::json!({"tools":[{"name":"later","inputSchema":false}]})
            ])
            .is_err()
        );
        let valid =
            super::parse_tool_pages(&[first, serde_json::json!({"tools":[{"name":"Run"}]})])
                .unwrap();
        assert_eq!(valid.len(), 2);
        assert_eq!(valid[0].description, "first");
    }
    #[test]
    fn pagination_validates_opaque_cursors_and_cumulative_catalog_budgets() {
        let mut requests = Vec::new();
        let pages = super::collect_paginated_sync(
            |params| {
                requests.push(params);
                Ok(if requests.len() == 1 {
                    serde_json::json!({"tools":[],"nextCursor":""})
                } else {
                    serde_json::json!({"tools":[]})
                })
            },
            "tools",
            "fixture",
        )
        .unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(requests[1]["cursor"], "");
        for cursor in [
            serde_json::Value::Null,
            serde_json::json!(7),
            serde_json::json!(false),
            serde_json::json!({}),
            serde_json::json!("x".repeat(16 * 1024 + 1)),
        ] {
            assert!(
                super::collect_paginated_sync(
                    |_| Ok(serde_json::json!({"tools":[],"nextCursor":cursor.clone()})),
                    "tools",
                    "fixture"
                )
                .is_err()
            );
        }
        assert!(
            super::collect_paginated_sync(
                |_| Ok(serde_json::json!({"tools":[],"nextCursor":""})),
                "tools",
                "fixture"
            )
            .is_err()
        );
        let mut budget = super::CatalogPaginationBudget::default();
        assert!(
            budget
                .accept(
                    &serde_json::json!({"tools":vec![serde_json::json!({});10_001]}),
                    "tools",
                    "fixture"
                )
                .is_err()
        );
        let page = serde_json::json!({"tools":[{"name":"中文\\\""}]});
        let bytes = serde_json::to_vec(&page).unwrap().len();
        let mut budget = super::CatalogPaginationBudget {
            remaining_bytes: bytes * 2,
            remaining_items: 2,
        };
        assert!(budget.accept(&page, "tools", "fixture").is_ok());
        assert!(budget.accept(&page, "tools", "fixture").is_ok());
        assert!(budget.accept(&page, "tools", "fixture").is_err());
        let mut budget = super::CatalogPaginationBudget {
            remaining_bytes: bytes - 1,
            remaining_items: 2,
        };
        assert!(budget.accept(&page, "tools", "fixture").is_err());
    }
    #[test]
    fn tool_output_schema_preserved_and_success_results_enforced() {
        let schema = serde_json::json!({"type":"object","properties":{"count":{"type":"integer"}},"required":["count"]});
        let tools=super::parse_tool_pages(&[serde_json::json!({"tools":[{"name":"report","title":"Report","annotations":{"title":"fallback"},"outputSchema":schema}]})]).unwrap();
        let tool = &tools[0];
        assert_eq!(tool.title.as_deref(), Some("Report"));
        assert_eq!(tool.output_schema.as_ref(), Some(&schema));
        for body in [
            serde_json::json!({"content":[],"structuredContent":{"count":7}}),
            serde_json::json!({"content":[],"isError":true}),
        ] {
            let parsed = super::parse_tool_call_result(&body).unwrap();
            assert!(super::validate_tool_output(Some(tool), parsed).is_ok());
        }
        for body in [
            serde_json::json!({"content":[]}),
            serde_json::json!({"content":[],"structuredContent":{"count":"PRIVATE_VALUE"}}),
        ] {
            let error = super::validate_tool_output(
                Some(tool),
                super::parse_tool_call_result(&body).unwrap(),
            )
            .unwrap_err();
            assert!(!error.to_string().contains("PRIVATE_VALUE"));
        }
        for invalid in [
            serde_json::json!([]),
            serde_json::json!({"type":"array"}),
            serde_json::json!({"type":"object","properties":false}),
        ] {
            assert!(
                super::parse_tool_pages(&[
                    serde_json::json!({"tools":[{"name":"bad","outputSchema":invalid}]})
                ])
                .is_err()
            );
        }
    }
    #[test]
    fn real_http_duplicate_tool_pages_fail_connection_and_clear_catalog() {
        for controlled in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let url = format!("http://{}/mcp", listener.local_addr().unwrap());
            let server = thread::spawn(move || {
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                let mut handled = 0;
                while handled < 3 {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "duplicate catalog fixture did not complete"
                    );
                    let (mut stream, _) = match listener.accept() {
                        Ok(value) => value,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                        Err(error) => panic!("{error}"),
                    };
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let parts = read_http_request(&mut stream);
                    if parts.method == "GET" {
                        write_http_status_response(&mut stream, 405, "Method Not Allowed", "");
                        continue;
                    }
                    let request: serde_json::Value = serde_json::from_str(&parts.body).unwrap();
                    if request.get("id").is_none() {
                        write_http_status_response(&mut stream, 202, "Accepted", "");
                        continue;
                    }
                    handled += 1;
                    let result = match request["method"].as_str().unwrap() {
                        "initialize" => {
                            serde_json::json!({"protocolVersion":request["params"]["protocolVersion"],"serverInfo":{"name":"duplicate-fixture","version":"1"},"capabilities":{"tools":{}}})
                        }
                        "tools/list" if request["params"].get("cursor").is_none() => {
                            serde_json::json!({"tools":[{"name":"run","inputSchema":{"type":"object"}}],"nextCursor":"next"})
                        }
                        "tools/list" => {
                            assert_eq!(request["params"]["cursor"], "next");
                            serde_json::json!({"tools":[{"name":"run","description":"different","inputSchema":{"type":"object"}}]})
                        }
                        method => panic!("unexpected method {method}"),
                    };
                    write_http_json_response(
                        &mut stream,
                        &serde_json::json!({"jsonrpc":"2.0","id":request["id"],"result":result})
                            .to_string(),
                    );
                }
            });
            let mut provider = RealMcpProvider::http(url);
            let error = if controlled {
                provider.connect_with_control(&super::McpRequestControl::default())
            } else {
                provider.connect()
            }
            .unwrap_err();
            assert!(error.to_string().contains("duplicate tool name"));
            assert!(!provider.is_connected());
            assert!(provider.cached_tools.is_empty());
            assert!(provider.cached_init_result.is_none());
            assert!(provider.list_tools_metadata().is_err());
            server.join().unwrap();
        }
    }
    #[test]
    fn real_http_structured_prompt_preserves_roles_multimodal_and_metadata() {
        let expected = serde_json::json!({"description":"Visual review","messages":[
            {"role":"user","content":{"type":"text","text":"Review this"}},
            {"role":"user","content":{"type":"image","data":"aW1hZ2U=","mimeType":"image/png"}},
            {"role":"assistant","content":{"type":"resource","resource":{"uri":"poemai://report","text":"report","mimeType":"text/plain"}}}
        ],"_meta":{"trace":"preserve"}});
        let served = expected.clone();
        let (url, server) =
            spawn_http_jsonrpc_server_with_one_error("prompts/get", 5, move |stream, request| {
                write_http_json_response(
                    stream,
                    &serde_json::json!({"jsonrpc":"2.0","id":request["id"],"result":served})
                        .to_string(),
                );
            });
        let mut provider = RealMcpProvider::http(url);
        provider.connect().unwrap();
        let result = provider
            .get_prompt_result_with_control(
                "review",
                &HashMap::new(),
                &McpRequestControl::default(),
            )
            .unwrap();
        assert_eq!(result, expected);
        provider.disconnect();
        server.join().unwrap();
    }
    #[test]
    fn real_http_resource_and_prompt_cancel_after_entry_and_allow_next_request() {
        for prompt in [false, true] {
            let method = if prompt {
                "prompts/get"
            } else {
                "resources/read"
            };
            let (entered_tx, entered_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let (url, server) = spawn_http_jsonrpc_server_with_one_error(
                method,
                6,
                move |stream, request| {
                    entered_tx.send(()).unwrap();
                    let _ = release_rx.recv_timeout(Duration::from_secs(3));
                    let response=serde_json::json!({"jsonrpc":"2.0","id":request["id"],"result":http_jsonrpc_fixture_result(method,request)}).to_string();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response.len(),
                        response
                    );
                    let _ = stream.flush();
                },
            );
            let mut provider = RealMcpProvider::http(url).with_timeout(Duration::from_secs(2));
            provider.connect().unwrap();
            let provider = Arc::new(provider);
            let control = McpRequestControl::with_timeout(
                McpCancellationToken::new(),
                Duration::from_secs(2),
            );
            let cancel = control.cancellation_token();
            let reading = provider.clone();
            let worker = thread::spawn(move || {
                if prompt {
                    reading.get_prompt_with_arguments_with_control(
                        "review",
                        &HashMap::new(),
                        &control,
                    )
                } else {
                    reading
                        .read_resource_contents_with_control("poemai://status", &control)
                        .map(|_| String::new())
                }
            });
            let entered = entered_rx.recv_timeout(Duration::from_secs(3)).is_ok();
            let started = std::time::Instant::now();
            cancel.cancel();
            let result = worker.join().unwrap();
            let elapsed = started.elapsed();
            let _ = release_tx.send(());
            assert!(entered);
            assert_eq!(result, Err(McpError::Cancelled));
            assert!(elapsed < Duration::from_secs(1));
            if prompt {
                assert_eq!(
                    provider
                        .get_prompt_with_arguments_with_control(
                            "review",
                            &HashMap::new(),
                            &McpRequestControl::default()
                        )
                        .unwrap(),
                    "prompt:http"
                );
            } else {
                assert!(
                    !provider
                        .read_resource_contents_with_control(
                            "poemai://status",
                            &McpRequestControl::default()
                        )
                        .unwrap()
                        .is_empty()
                );
            }
            Arc::try_unwrap(provider).ok().unwrap().disconnect();
            server.join().unwrap();
        }
    }
    #[test]
    fn real_http_async_provider_cancels_active_tool_request() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let mut handled = 0;
            while handled < 5 {
                let (mut stream, _) = listener.accept().unwrap();
                let request_parts = read_http_request(&mut stream);
                if request_parts.method != "POST" {
                    write_http_status_response(&mut stream, 405, "Method Not Allowed", "");
                    continue;
                }
                let request: serde_json::Value = serde_json::from_str(&request_parts.body).unwrap();
                if request.get("id").is_none() {
                    write_http_status_response(&mut stream, 202, "Accepted", "");
                    continue;
                }
                handled += 1;
                let method = request["method"].as_str().unwrap_or("");
                if method == "tools/call" {
                    thread::sleep(Duration::from_millis(500));
                }
                let response = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": request["id"].clone(),
                    "result": http_jsonrpc_fixture_result(method, &request)
                })
                .to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                );
                let _ = stream.flush();
            }
        });

        let mut provider = RealMcpProvider::http(url);
        provider.connect().unwrap();
        let provider = Arc::new(provider);
        let control = super::McpRequestControl::new(super::McpCancellationToken::new());
        let cancellation = control.cancellation_token();
        let started = std::time::Instant::now();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let result = runtime.block_on(async {
            let call = provider.clone().call_tool_result_with_control_async(
                "echo".to_string(),
                r#"{"value":"slow"}"#.to_string(),
                control,
            );
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(50)).await;
                cancellation.cancel();
            });
            call.await
        });
        assert_eq!(result, Err(McpError::Cancelled));
        assert!(started.elapsed() < Duration::from_millis(300));
        drop(provider);
        server.join().unwrap();
    }
    /// 校验真实 HTTP provider 复用 transport 并发送标准 JSON-RPC wire 请求。
    #[test]
    fn real_http_provider_uses_transport_wire_requests() {
        let seen_requests = Arc::new(Mutex::new(Vec::new()));
        let (url, handle) = spawn_http_jsonrpc_server(seen_requests.clone(), 7);
        let mut provider = RealMcpProvider::http(url);
        provider.connect().unwrap();

        assert_eq!(
            provider.call_tool("echo", r#"{"value":"http"}"#).unwrap(),
            "tool:http"
        );
        assert_eq!(
            provider.read_resource("poemai://status").unwrap(),
            "resource:http"
        );
        assert_eq!(provider.get_prompt("review").unwrap(), "prompt:http");
        provider.disconnect();
        handle.join().unwrap();

        let requests = seen_requests.lock().unwrap();
        assert_eq!(requests.len(), 7);
        assert_eq!(requests[0]["jsonrpc"], "2.0");
        assert_eq!(requests[0]["id"], "1");
        assert_eq!(requests[0]["method"], "initialize");
        assert_eq!(requests[1]["method"], "tools/list");
        assert_eq!(requests[2]["method"], "resources/list");
        assert_eq!(requests[3]["method"], "prompts/list");
        assert_eq!(requests[4]["id"], "5");
        assert_eq!(requests[4]["method"], "tools/call");
        assert_eq!(requests[4]["params"]["name"], "echo");
        assert_eq!(requests[4]["params"]["arguments"]["value"], "http");
        assert_eq!(requests[5]["id"], "6");
        assert_eq!(requests[5]["method"], "resources/read");
        assert_eq!(requests[6]["id"], "7");
        assert_eq!(requests[6]["method"], "prompts/get");
    }

    /// 校验 initialize、tools/resources/prompts discovery 全部携带配置请求头。
    #[test]
    fn real_http_provider_applies_headers_to_capability_discovery() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let seen_headers = Arc::new(Mutex::new(Vec::new()));
        let server_headers = seen_headers.clone();
        let handle = thread::spawn(move || {
            let mut handled = 0;
            while handled < 4 {
                let (mut stream, _) = listener.accept().unwrap();
                let request = read_http_request(&mut stream);
                if request.method == "GET" {
                    write_http_status_response(&mut stream, 405, "Method Not Allowed", "");
                    continue;
                }
                let wire: serde_json::Value = serde_json::from_str(&request.body).unwrap();
                if wire.get("id").is_none() {
                    write_http_status_response(&mut stream, 202, "Accepted", "");
                    continue;
                }
                server_headers.lock().unwrap().push(request.headers);
                handled += 1;
                let method = wire["method"].as_str().unwrap_or("");
                let response = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": wire["id"].clone(),
                    "result": http_jsonrpc_fixture_result(method, &wire)
                })
                .to_string();
                write_http_json_response(&mut stream, &response);
            }
        });

        let mut provider = RealMcpProvider::http(url).with_headers(HashMap::from([
            ("Authorization".to_string(), "Bearer secret".to_string()),
            ("X-Workspace".to_string(), "poem".to_string()),
        ]));
        provider.connect().unwrap();
        assert_eq!(
            provider.server_instructions().as_deref(),
            Some("Use fixture tools only for test data.")
        );
        provider.disconnect();
        assert!(provider.server_instructions().is_none());
        handle.join().unwrap();

        let requests = seen_headers.lock().unwrap();
        assert_eq!(requests.len(), 4);
        for headers in requests.iter() {
            assert!(
                headers
                    .iter()
                    .any(|(name, value)| name.eq_ignore_ascii_case("authorization")
                        && value == "Bearer secret")
            );
            assert!(
                headers.iter().any(
                    |(name, value)| name.eq_ignore_ascii_case("x-workspace") && value == "poem"
                )
            );
        }
    }

    /// 校验 HTTP provider 使用统一 JSON-RPC error 解析。
    #[test]
    fn real_http_provider_reports_jsonrpc_error_message() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let mut handled_requests = 0;
            while handled_requests < 5 {
                let (mut stream, _) = listener.accept().unwrap();
                let request_parts = read_http_request(&mut stream);
                let method = request_parts.method;
                let body = request_parts.body;
                if method == "GET" {
                    write_http_status_response(&mut stream, 405, "Method Not Allowed", "");
                    continue;
                }
                assert_eq!(method, "POST");
                let request: serde_json::Value = serde_json::from_str(&body).unwrap();
                // 通知请求（没有 id）不计数
                if request.get("id").is_none() {
                    write_http_status_response(&mut stream, 202, "Accepted", "");
                    continue;
                }
                handled_requests += 1;
                let method = request["method"].as_str().unwrap_or("");
                let response = if method == "tools/call" {
                    serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": request["id"].clone(),
                        "error": {"code": -32601, "message": "missing tool"}
                    })
                } else {
                    serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": request["id"].clone(),
                        "result": http_jsonrpc_fixture_result(method, &request)
                    })
                }
                .to_string();
                write_http_json_response(&mut stream, &response);
            }
        });

        let mut provider = RealMcpProvider::http(url);
        provider.connect().unwrap();
        let error = provider.call_tool("echo", "{}").unwrap_err();
        handle.join().unwrap();

        assert!(error.to_string().contains("missing tool"));
    }

    /// 校验真实 MCP wire 缺失 mimeType 时按 TS schema 保持可选字段，而不是补 text/plain。
    #[test]
    fn real_http_provider_preserves_missing_resource_mime_type_like_ts_optional_schema() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let mut handled_requests = 0;
            while handled_requests < 4 {
                let (mut stream, _) = listener.accept().unwrap();
                let request_parts = read_http_request(&mut stream);
                if request_parts.method == "GET" {
                    write_http_status_response(&mut stream, 405, "Method Not Allowed", "");
                    continue;
                }
                let request: serde_json::Value = serde_json::from_str(&request_parts.body).unwrap();
                // 通知请求（没有 id）不计数
                if request.get("id").is_none() {
                    write_http_status_response(&mut stream, 202, "Accepted", "");
                    continue;
                }
                handled_requests += 1;
                let method = request["method"].as_str().unwrap_or("");
                let result = match method {
                    "initialize" => serde_json::json!({
                        "protocolVersion": request["params"]["protocolVersion"].clone(),
                        "serverInfo": {"name": "http-fixture", "version": "1.0.0"},
                        "capabilities": {"resources": {"templates": {}}}
                    }),
                    "resources/list" => serde_json::json!({
                        "resources": [{"uri": "poemai://no-mime", "name": "No MIME"}]
                    }),
                    "resources/templates/list" => serde_json::json!({
                        "resourceTemplates": [{
                            "uriTemplate": "poemai://docs/{path}",
                            "name": "Docs",
                            "description": "Docs template"
                        }]
                    }),
                    "resources/read" => serde_json::json!({
                        "contents": [{"uri": request["params"]["uri"].clone(), "text": "ready"}]
                    }),
                    other => serde_json::json!({"unexpected": other}),
                };
                let response = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": request["id"].clone(),
                    "result": result
                })
                .to_string();
                write_http_json_response(&mut stream, &response);
            }
        });

        let mut provider = RealMcpProvider::http(url);
        provider.connect().unwrap();
        let resources = provider.list_resources().unwrap();
        assert_eq!(resources[0].uri, "poemai://no-mime");
        assert_eq!(resources[0].mime_type, None);
        let templates = provider.list_resource_templates().unwrap();
        assert_eq!(templates[0].uri_template, "poemai://docs/{path}");
        assert_eq!(templates[0].mime_type, None);
        let contents = provider.read_resource_contents("poemai://no-mime").unwrap();
        assert_eq!(contents[0].mime_type, None);
        assert_eq!(contents[0].text.as_deref(), Some("ready"));
        provider.disconnect();
        handle.join().unwrap();
    }

    /// 校验 HTTP session 过期错误会重建 transport 并重试工具调用。
    #[test]
    fn real_http_provider_reconnects_and_retries_tool_call_on_session_expired() {
        let (url, handle) = spawn_http_jsonrpc_server_with_one_session_expiry("tools/call", 7);

        let mut provider = RealMcpProvider::http(url);
        provider.connect().unwrap();
        let result = provider
            .call_tool("echo", r#"{"value":"recovered"}"#)
            .unwrap();
        assert_eq!(result, "tool:recovered");
        assert!(provider.is_connected());
        provider.disconnect();
        handle.join().unwrap();
    }

    /// 校验 HTTP transport 派生的 -32000 Connection closed 错误同样触发重建并重试。
    #[test]
    fn real_http_provider_reconnects_and_retries_tool_call_on_connection_closed_error() {
        let (url, handle) =
            spawn_http_jsonrpc_server_with_one_connection_closed_error("tools/call", 7);

        let mut provider = RealMcpProvider::http(url);
        provider.connect().unwrap();
        let error = provider
            .call_tool("echo", r#"{"value":"closed-recovered"}"#)
            .unwrap_err();
        assert!(matches!(error, McpError::InvalidInput { .. }));
        provider.reconnect_http_session_after_expiry().unwrap();
        let result = provider
            .call_tool("echo", r#"{"value":"closed-recovered"}"#)
            .unwrap();
        assert_eq!(result, "tool:closed-recovered");
        assert!(provider.is_connected());
        provider.disconnect();
        handle.join().unwrap();
    }

    #[test]
    fn real_http_reconnect_preserves_structured_tool_cursor_meta() {
        let (url, handle) =
            spawn_http_jsonrpc_server_with_one_connection_closed_error("tools/call", 7);
        let mut provider = RealMcpProvider::http(url);
        provider.connect().unwrap();
        let control =
            McpRequestControl::with_timeout(McpCancellationToken::new(), Duration::from_secs(2));
        let error = provider
            .call_tool_result_with_control("echo", r#"{"value":"cursor-recovered"}"#, &control)
            .unwrap_err();
        assert!(matches!(error, McpError::InvalidInput { .. }));
        provider.reconnect_http_session_after_expiry().unwrap();
        let result = provider
            .call_tool_result_with_control("echo", r#"{"value":"cursor-recovered"}"#, &control)
            .unwrap();
        assert_eq!(result.visible_text(), "tool:cursor-recovered");
        assert_eq!(result.meta.as_ref().unwrap()["nextCursor"], "cursor-http");
        provider.disconnect();
        handle.join().unwrap();
    }

    #[test]
    fn real_http_async_path_bypasses_blocking_lane_and_recovers_session() {
        let (url, handle) = spawn_http_jsonrpc_server_with_one_session_expiry("tools/call", 7);
        let mut provider = RealMcpProvider::http(url);
        provider.connect().unwrap();
        let provider = Arc::new(provider);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let permits = super::mcp_blocking_provider_semaphore()
                .acquire_many_owned(super::MCP_BLOCKING_PROVIDER_CONCURRENCY as u32)
                .await
                .unwrap();
            let result = tokio::time::timeout(
                Duration::from_secs(2),
                provider.clone().call_tool_result_with_control_async(
                    "echo".to_string(),
                    r#"{"value":"native-async"}"#.to_string(),
                    McpRequestControl::with_timeout(
                        McpCancellationToken::new(),
                        Duration::from_secs(2),
                    ),
                ),
            )
            .await
            .expect("native HTTP path must not wait for blocking admission")
            .unwrap();
            assert_eq!(result.visible_text(), "tool:native-async");
            assert_eq!(result.meta.as_ref().unwrap()["nextCursor"], "cursor-http");
            drop(permits);
        });
        drop(provider);
        handle.join().unwrap();
    }

    #[test]
    fn real_http_async_session_lifecycle_rotates_id_and_deletes_latest_generation() {
        let (url, handle, evidence) = spawn_http_session_lifecycle_server();
        let mut provider = RealMcpProvider::http(url);
        provider.connect().unwrap();
        let provider = Arc::new(provider);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = runtime
            .block_on(provider.clone().call_tool_result_with_control_async(
                "echo".to_string(),
                r#"{"value":"session-rotated"}"#.to_string(),
                McpRequestControl::with_timeout(
                    McpCancellationToken::new(),
                    Duration::from_secs(2),
                ),
            ))
            .unwrap();
        assert_eq!(result.visible_text(), "tool:session-rotated");
        drop(runtime);
        let mut provider = Arc::try_unwrap(provider).ok().unwrap();
        provider.disconnect();
        handle.join().unwrap();

        let evidence = evidence.lock().unwrap();
        assert_eq!(evidence.initialize_session_ids, vec![None, None]);
        assert!(
            evidence
                .generation_one_session_ids
                .iter()
                .all(|session_id| session_id.as_deref() == Some("session-1"))
        );
        assert_eq!(
            evidence.tool_session_ids,
            vec![Some("session-1".to_string()), Some("session-2".to_string())]
        );
        assert_eq!(evidence.deleted_session_ids, vec!["session-2"]);
    }

    #[test]
    fn real_http_async_path_recovers_connection_closed_response() {
        let (url, handle) =
            spawn_http_jsonrpc_server_with_one_connection_closed_error("tools/call", 7);
        let mut provider = RealMcpProvider::http(url);
        provider.connect().unwrap();
        let provider = Arc::new(provider);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let error = runtime
            .block_on(provider.clone().call_tool_result_with_control_async(
                "echo".into(),
                r#"{"value":"closed-native-async"}"#.into(),
                McpRequestControl::default(),
            ))
            .unwrap_err();
        assert!(matches!(error, McpError::InvalidInput { .. }));
        runtime
            .block_on(provider.reinitialize_async_http_session(None, &McpRequestControl::default()))
            .unwrap();
        let result = runtime
            .block_on(provider.clone().call_tool_result_with_control_async(
                "echo".to_string(),
                r#"{"value":"closed-native-async"}"#.to_string(),
                McpRequestControl::with_timeout(
                    McpCancellationToken::new(),
                    Duration::from_secs(2),
                ),
            ))
            .unwrap();
        assert_eq!(result.visible_text(), "tool:closed-native-async");
        assert_eq!(result.meta.as_ref().unwrap()["nextCursor"], "cursor-http");
        drop(provider);
        handle.join().unwrap();
    }

    /// 校验 HTTP session 过期错误会重建 transport 并重试资源读取。
    #[test]
    fn real_http_provider_reconnects_and_retries_resource_read_on_session_expired() {
        let (url, handle) = spawn_http_jsonrpc_server_with_one_session_expiry("resources/read", 7);

        let mut provider = RealMcpProvider::http(url);
        provider.connect().unwrap();
        let result = provider.read_resource("poemai://status").unwrap();
        assert_eq!(result, "resource:http");
        assert!(provider.is_connected());
        provider.disconnect();
        handle.join().unwrap();
    }

    /// 校验 HTTP session 过期错误会重建 transport 并重试 prompt 获取。
    #[test]
    fn real_http_provider_reconnects_and_retries_prompt_get_on_session_expired() {
        let (url, handle) = spawn_http_jsonrpc_server_with_one_session_expiry("prompts/get", 7);

        let mut provider = RealMcpProvider::http(url);
        provider.connect().unwrap();
        let result = provider.get_prompt("review").unwrap();
        assert_eq!(result, "prompt:http");
        assert!(provider.is_connected());
        provider.disconnect();
        handle.join().unwrap();
    }

    /// 校验真实 HTTP provider 会把 prompt arguments 转发给 `prompts/get`。
    #[test]
    fn real_http_provider_sends_prompt_arguments_like_ts_get_prompt_command() {
        let seen_requests = Arc::new(Mutex::new(Vec::new()));
        let (url, handle) = spawn_http_jsonrpc_server(seen_requests.clone(), 5);

        let mut provider = RealMcpProvider::http(url);
        provider.connect().unwrap();
        let result = provider
            .get_prompt_with_arguments(
                "review",
                &HashMap::from([("file".to_string(), "src/lib.rs".to_string())]),
            )
            .unwrap();
        assert_eq!(result, "prompt:http");
        provider.disconnect();
        handle.join().unwrap();

        let requests = seen_requests.lock().unwrap();
        let prompt_get = requests
            .iter()
            .find(|request| request["method"] == "prompts/get")
            .unwrap();
        assert_eq!(prompt_get["params"]["name"], "review");
        assert_eq!(prompt_get["params"]["arguments"]["file"], "src/lib.rs");
    }

    /// 查找可用 Python 命令。
    fn find_python_command() -> Option<String> {
        ["python", "py"].into_iter().find_map(|command| {
            Command::new(command)
                .arg("--version")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .ok()
                .filter(|status| status.success())
                .map(|_| command.to_string())
        })
    }

    /// 写入测试用 stdio MCP provider server。
    fn write_temp_stdio_provider_server() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "poem-mcp-stdio-provider-{}-{}.py",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(
            &path,
            r#"
import json
import os
import sys
import time

for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    params = request.get("params") or {}
    # JSON-RPC notifications intentionally have no response. In particular, replying to
    # notifications/initialized with id:null creates an invalid response that a conforming
    # client must reject.
    if "id" not in request:
        continue
    if method == "initialize":
        result = {
            "protocolVersion": request.get("params", {}).get("protocolVersion", "2025-06-18"),
            "serverInfo": {"name": "stdio-fixture", "version": "1.0.0"},
            "capabilities": {"tools": {}, "resources": {}, "prompts": {}}
        }
    elif method == "tools/list":
        result = {"tools": [{"name": "echo", "description": "echo", "inputSchema": {"type": "object"}}]}
    elif method == "resources/list":
        result = {"resources": [{"uri": "poemai://status", "name": "status", "mimeType": "text/plain"}]}
    elif method == "prompts/list":
        result = {"prompts": [{"name": "review", "description": "review"}]}
    elif method == "tools/call":
        value = params.get("arguments", {}).get("value")
        if value == "slow":
            time.sleep(5)
        if value == "restart-once" and len(sys.argv) > 1:
            marker = sys.argv[1]
            if not os.path.exists(marker):
                with open(marker, "w", encoding="utf-8") as handle:
                    handle.write("restart")
                sys.exit(0)
        result = {
            "content": [{"type": "text", "text": f"tool:{value}"}],
            "_meta": {"nextCursor": "cursor-stdio"}
        }
    elif method == "resources/read":
        if str(params.get("uri", "")).startswith("slow:"):
            with open(params["uri"][5:], "w") as marker: marker.write("entered")
            time.sleep(30)
        result = {"contents": [{"uri": params.get("uri"), "mimeType": "text/plain", "text": "resource:ready"}]}
    elif method == "prompts/get":
        if str(params.get("name", "")).startswith("slow:"):
            with open(params["name"][5:], "w") as marker: marker.write("entered")
            time.sleep(30)
        result = {"messages": [{"role": "user", "content": {"type": "text", "text": "prompt:review"}}]}
    else:
        print(json.dumps({"jsonrpc": "2.0", "id": request.get("id"), "error": {"code": -32601, "message": "unknown"}}), flush=True)
        continue
    print(json.dumps({"jsonrpc": "2.0", "id": request.get("id"), "result": result}), flush=True)
"#,
        )
        .unwrap();
        path
    }

    /// 启动测试用 HTTP JSON-RPC server。
    fn spawn_http_jsonrpc_server(
        seen_requests: Arc<Mutex<Vec<serde_json::Value>>>,
        request_count: usize,
    ) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let mut handled_requests = 0;
            while handled_requests < request_count {
                let (mut stream, _) = listener.accept().unwrap();
                let request_parts = read_http_request(&mut stream);
                let method = request_parts.method;
                let body = request_parts.body;
                if method == "GET" {
                    write_http_status_response(&mut stream, 405, "Method Not Allowed", "");
                    continue;
                }
                assert_eq!(method, "POST");
                let request: serde_json::Value = serde_json::from_str(&body).unwrap();
                // 通知请求（没有 id）不计数，只返回 202
                if request.get("id").is_none() {
                    write_http_status_response(&mut stream, 202, "Accepted", "");
                    continue;
                }
                seen_requests.lock().unwrap().push(request.clone());
                handled_requests += 1;
                let method = request["method"].as_str().unwrap_or("");
                let result = http_jsonrpc_fixture_result(method, &request);
                let response = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": request["id"].clone(),
                    "result": result
                })
                .to_string();
                write_http_json_response(&mut stream, &response);
            }
        });
        (url, handle)
    }

    fn spawn_sse_jsonrpc_server_with_one_stream_eof() -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let url = format!("http://{address}/sse");
        let get_count = Arc::new(AtomicUsize::new(0));
        let first_tool_posted = Arc::new((Mutex::new(false), Condvar::new()));
        let recovered_response = Arc::new((Mutex::new(None::<String>), Condvar::new()));
        let recovered_tool_posted = Arc::new(AtomicBool::new(false));
        let handle = thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let mut workers = Vec::new();
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while !recovered_tool_posted.load(Ordering::SeqCst) {
                if std::time::Instant::now() >= deadline {
                    panic!("SSE recovery fixture timed out waiting for recovered tool call");
                }
                let (mut stream, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(error) => panic!("SSE test listener accept failed: {error}"),
                };
                stream.set_nonblocking(false).unwrap();
                let get_count = get_count.clone();
                let first_tool_posted = first_tool_posted.clone();
                let recovered_response = recovered_response.clone();
                let recovered_tool_posted = recovered_tool_posted.clone();
                workers.push(thread::spawn(move || {
                    let request = read_http_request(&mut stream);
                    if request.method == "GET" {
                        let generation = get_count.fetch_add(1, Ordering::SeqCst) + 1;
                        if generation == 1 || generation == 3 {
                            let body = "event: endpoint\ndata: /message\n\n";
                            write!(
                                stream,
                                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                            .unwrap();
                            stream.flush().unwrap();
                            return;
                        }

                        write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                        )
                        .unwrap();
                        stream.flush().unwrap();
                        if generation == 2 {
                            let (ready, wake) = &*first_tool_posted;
                            let mut ready = ready.lock().unwrap();
                            while !*ready {
                                ready = wake.wait(ready).unwrap();
                            }
                            return;
                        }

                        let (response, wake) = &*recovered_response;
                        let mut response = response.lock().unwrap();
                        while response.is_none() {
                            response = wake.wait(response).unwrap();
                        }
                        let event = format!("data: {}\n\n", response.take().unwrap());
                        write!(stream, "{:X}\r\n{}\r\n", event.len(), event).unwrap();
                        stream.flush().unwrap();
                        return;
                    }

                    let request: serde_json::Value =
                        serde_json::from_str(&request.body).unwrap_or_else(|_| serde_json::json!({}));
                    if request.get("id").is_none() {
                        write_http_status_response(&mut stream, 202, "Accepted", "");
                        return;
                    }
                    let method = request["method"].as_str().unwrap_or("");
                    if method == "tools/call" {
                        let (first_tool, wake) = &*first_tool_posted;
                        let mut first_tool = first_tool.lock().unwrap();
                        if !*first_tool {
                            *first_tool = true;
                            wake.notify_all();
                        } else {
                            let response = serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": request["id"].clone(),
                                "result": {
                                    "content": [{
                                        "type": "text",
                                        "text": format!(
                                            "tool:{}",
                                            request["params"]["arguments"]["value"]
                                                .as_str()
                                                .unwrap_or("")
                                        )
                                    }],
                                    "_meta": {"nextCursor": "cursor-sse"}
                                }
                            })
                            .to_string();
                            let (slot, wake) = &*recovered_response;
                            *slot.lock().unwrap() = Some(response);
                            wake.notify_all();
                            recovered_tool_posted.store(true, Ordering::SeqCst);
                        }
                        write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        )
                        .unwrap();
                        stream.flush().unwrap();
                        return;
                    }

                    let response = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": request["id"].clone(),
                        "result": http_jsonrpc_fixture_result(method, &request)
                    })
                    .to_string();
                    write_http_json_response(&mut stream, &response);
                }));
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });
        (url, handle)
    }

    fn spawn_sse_jsonrpc_server_with_reversed_tool_responses(
        expected_tools: usize,
    ) -> (String, thread::JoinHandle<()>, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let url = format!("http://{address}/sse");
        let get_count = Arc::new(AtomicUsize::new(0));
        let persistent_stream = Arc::new((Mutex::new(None::<std::net::TcpStream>), Condvar::new()));
        let tool_requests = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let tool_count = Arc::new(AtomicUsize::new(0));
        let returned_tool_count = tool_count.clone();
        let completed = Arc::new(AtomicBool::new(false));
        let handle = thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let mut workers = Vec::new();
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while !completed.load(Ordering::SeqCst) {
                if std::time::Instant::now() >= deadline {
                    completed.store(true, Ordering::SeqCst);
                    break;
                }
                let (mut stream, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("concurrent SSE listener failed: {error}"),
                };
                stream.set_nonblocking(false).unwrap();
                let get_count = get_count.clone();
                let persistent_stream = persistent_stream.clone();
                let tool_requests = tool_requests.clone();
                let tool_count = tool_count.clone();
                let completed = completed.clone();
                workers.push(thread::spawn(move || {
                    let request_parts = read_http_request(&mut stream);
                    if request_parts.method == "GET" {
                        let generation = get_count.fetch_add(1, Ordering::SeqCst) + 1;
                        if generation == 1 {
                            let body = "event: endpoint\ndata: /message\n\n";
                            write!(
                                stream,
                                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                            .unwrap();
                            stream.flush().unwrap();
                            return;
                        }
                        write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                        )
                        .unwrap();
                        stream.flush().unwrap();
                        let (slot, wake) = &*persistent_stream;
                        *slot.lock().unwrap() = Some(stream);
                        wake.notify_all();
                        while !completed.load(Ordering::SeqCst) {
                            thread::sleep(Duration::from_millis(2));
                        }
                        return;
                    }

                    let request: serde_json::Value =
                        serde_json::from_str(&request_parts.body)
                            .unwrap_or_else(|_| serde_json::json!({}));
                    if request.get("id").is_none() {
                        write_http_status_response(&mut stream, 202, "Accepted", "");
                        return;
                    }
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .unwrap();
                    stream.flush().unwrap();
                    let method = request["method"].as_str().unwrap_or("");
                    if method != "tools/call" {
                        let response = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": request["id"].clone(),
                            "result": http_jsonrpc_fixture_result(method, &request)
                        })
                        .to_string();
                        write_persistent_sse_response(&persistent_stream, &response);
                        return;
                    }
                    tool_count.fetch_add(1, Ordering::SeqCst);

                    let reversed = {
                        let mut requests = tool_requests.lock().unwrap();
                        requests.push(request);
                        if requests.len() == expected_tools {
                            Some(requests.iter().rev().cloned().collect::<Vec<_>>())
                        } else {
                            None
                        }
                    };
                    if let Some(reversed) = reversed {
                        for request in reversed {
                            let response = serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": request["id"].clone(),
                                "result": http_jsonrpc_fixture_result("tools/call", &request)
                            })
                            .to_string();
                            write_persistent_sse_response(&persistent_stream, &response);
                        }
                        completed.store(true, Ordering::SeqCst);
                    }
                }));
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });
        (url, handle, returned_tool_count)
    }

    fn write_persistent_sse_response(
        persistent_stream: &Arc<(Mutex<Option<std::net::TcpStream>>, Condvar)>,
        response: &str,
    ) {
        let (slot, wake) = &**persistent_stream;
        let mut slot = slot.lock().unwrap();
        while slot.is_none() {
            slot = wake.wait(slot).unwrap();
        }
        let event = format!("data: {response}\n\n");
        let stream = slot.as_mut().unwrap();
        write!(stream, "{:X}\r\n{}\r\n", event.len(), event).unwrap();
        stream.flush().unwrap();
    }

    #[derive(Debug, Default)]
    struct HttpSessionLifecycleEvidence {
        initialize_session_ids: Vec<Option<String>>,
        generation_one_session_ids: Vec<Option<String>>,
        tool_session_ids: Vec<Option<String>>,
        deleted_session_ids: Vec<String>,
    }

    fn spawn_http_session_lifecycle_server() -> (
        String,
        thread::JoinHandle<()>,
        Arc<Mutex<HttpSessionLifecycleEvidence>>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let evidence = Arc::new(Mutex::new(HttpSessionLifecycleEvidence::default()));
        let server_evidence = evidence.clone();
        let handle = thread::spawn(move || {
            let mut generation = 0_u8;
            let mut expired_first_tool_call = false;
            loop {
                let (mut stream, _) = listener.accept().unwrap();
                let request = read_http_request(&mut stream);
                let session_id = request
                    .headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("Mcp-Session-Id"))
                    .map(|(_, value)| value.clone());
                if request.method == "DELETE" {
                    assert_eq!(session_id.as_deref(), Some("session-2"));
                    server_evidence
                        .lock()
                        .unwrap()
                        .deleted_session_ids
                        .push(session_id.unwrap());
                    write_http_status_response(&mut stream, 200, "OK", "");
                    break;
                }
                assert_eq!(request.method, "POST");
                let message: serde_json::Value = serde_json::from_str(&request.body).unwrap();
                let method = message["method"].as_str().unwrap_or("");
                if message.get("id").is_none() {
                    if generation == 1 {
                        assert_eq!(session_id.as_deref(), Some("session-1"));
                        server_evidence
                            .lock()
                            .unwrap()
                            .generation_one_session_ids
                            .push(session_id);
                    }
                    write_http_status_response(&mut stream, 202, "Accepted", "");
                    continue;
                }
                if method == "initialize" {
                    assert!(session_id.is_none(), "initialize leaked an old session ID");
                    server_evidence
                        .lock()
                        .unwrap()
                        .initialize_session_ids
                        .push(session_id);
                    generation += 1;
                    assert!(generation <= 2, "unexpected third HTTP session generation");
                    let response = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": message["id"].clone(),
                        "result": http_jsonrpc_fixture_result(method, &message)
                    })
                    .to_string();
                    write_http_status_response_with_headers(
                        &mut stream,
                        200,
                        "OK",
                        &[("Mcp-Session-Id", format!("session-{generation}"))],
                        &response,
                    );
                    continue;
                }
                let expected_session = format!("session-{generation}");
                assert_eq!(session_id.as_deref(), Some(expected_session.as_str()));
                if generation == 1 {
                    server_evidence
                        .lock()
                        .unwrap()
                        .generation_one_session_ids
                        .push(session_id.clone());
                }
                if method == "tools/call" {
                    server_evidence
                        .lock()
                        .unwrap()
                        .tool_session_ids
                        .push(session_id);
                    if !expired_first_tool_call {
                        expired_first_tool_call = true;
                        let response = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": message["id"].clone(),
                            "error": {"code": -32001, "message": "Session not found"}
                        })
                        .to_string();
                        write_http_status_response(&mut stream, 404, "Not Found", &response);
                        continue;
                    }
                }
                let response = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": message["id"].clone(),
                    "result": http_jsonrpc_fixture_result(method, &message)
                })
                .to_string();
                write_http_json_response(&mut stream, &response);
            }
        });
        (url, handle, evidence)
    }

    /// 启动会对指定 method 第一次返回 session expired 的 HTTP JSON-RPC server。
    fn spawn_http_jsonrpc_server_with_one_session_expiry(
        expired_method: &'static str,
        request_count: usize,
    ) -> (String, thread::JoinHandle<()>) {
        spawn_http_jsonrpc_server_with_one_error(
            expired_method,
            request_count,
            |stream, request| {
                let response = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": request["id"].clone(),
                    "error": {"code": -32001, "message": "Session not found"}
                })
                .to_string();
                write_http_status_response(stream, 404, "Not Found", &response);
            },
        )
    }

    /// 启动会对指定 method 第一次返回 JSON-RPC connection closed 错误的 server。
    fn spawn_http_jsonrpc_server_with_one_connection_closed_error(
        expired_method: &'static str,
        request_count: usize,
    ) -> (String, thread::JoinHandle<()>) {
        spawn_http_jsonrpc_server_with_one_error(
            expired_method,
            request_count,
            |stream, request| {
                let response = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": request["id"].clone(),
                    "error": {"code": -32000, "message": "Connection closed"}
                })
                .to_string();
                write_http_json_response(stream, &response);
            },
        )
    }

    /// 启动会对指定 method 第一次返回自定义错误的 HTTP JSON-RPC server。
    fn spawn_http_jsonrpc_server_with_one_error<F>(
        expired_method: &'static str,
        request_count: usize,
        write_error_response: F,
    ) -> (String, thread::JoinHandle<()>)
    where
        F: Fn(&mut std::net::TcpStream, &serde_json::Value) + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let mut handled_requests = 0;
            let mut expired_once = false;
            while handled_requests < request_count {
                let (mut stream, _) = listener.accept().unwrap();
                let request_parts = read_http_request(&mut stream);
                let method = request_parts.method;
                let body = request_parts.body;
                if method == "GET" {
                    write_http_status_response(&mut stream, 405, "Method Not Allowed", "");
                    continue;
                }
                assert_eq!(method, "POST");
                let request: serde_json::Value = serde_json::from_str(&body).unwrap();
                // 通知请求（没有 id）不计数，只返回 202
                if request.get("id").is_none() {
                    write_http_status_response(&mut stream, 202, "Accepted", "");
                    continue;
                }
                handled_requests += 1;
                let method = request["method"].as_str().unwrap_or("");
                if method == expired_method && !expired_once {
                    expired_once = true;
                    write_error_response(&mut stream, &request);
                } else {
                    let response = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": request["id"].clone(),
                        "result": http_jsonrpc_fixture_result(method, &request)
                    })
                    .to_string();
                    write_http_json_response(&mut stream, &response);
                }
            }
        });
        (url, handle)
    }

    /// 构造测试 HTTP JSON-RPC server 的成功响应 result。
    fn http_jsonrpc_fixture_result(method: &str, request: &serde_json::Value) -> serde_json::Value {
        match method {
            "initialize" => serde_json::json!({
                "protocolVersion": request["params"]["protocolVersion"].clone(),
                "serverInfo": {"name": "http-fixture", "version": "1.0.0"},
                "capabilities": {"tools": {}, "resources": {}, "prompts": {}},
                "instructions": "Use fixture tools only for test data."
            }),
            "tools/list" => serde_json::json!({
                "tools": [{
                    "name": "echo",
                    "description": "echo",
                    "inputSchema": {"type": "object"},
                    "annotations": {"readOnlyHint": true}
                }]
            }),
            "resources/list" => serde_json::json!({
                "resources": [{
                    "uri": "poemai://status",
                    "name": "status",
                    "mimeType": "text/plain"
                }]
            }),
            "prompts/list" => serde_json::json!({
                "prompts": [{
                    "name": "review",
                    "description": "review"
                }]
            }),
            "tools/call" => serde_json::json!({
                "content": [{
                    "type": "text",
                    "text": format!(
                        "tool:{}",
                        request["params"]["arguments"]["value"].as_str().unwrap_or("")
                    )
                }],
                "_meta": {"nextCursor": "cursor-http"}
            }),
            "resources/read" => serde_json::json!({
                "contents": [{
                    "uri": request["params"]["uri"].clone(),
                    "mimeType": "text/plain",
                    "text": "resource:http"
                }]
            }),
            "prompts/get" => serde_json::json!({
                "messages": [{
                    "role": "user",
                    "content": {"type": "text", "text": "prompt:http"}
                }]
            }),
            _ => serde_json::json!({"unknown": method}),
        }
    }

    /// 测试 HTTP 请求拆解结果。
    struct TestHttpRequest {
        method: String,
        headers: Vec<(String, String)>,
        body: String,
    }

    /// 读取测试 HTTP 请求方法、headers 和请求体。
    fn read_http_request(stream: &mut std::net::TcpStream) -> TestHttpRequest {
        // Accepted sockets can inherit non-blocking mode from the listener (Windows),
        // so force blocking reads with a bounded timeout instead of relying on the caller.
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut buffer = Vec::new();
        let mut chunk = [0_u8; 1024];
        loop {
            let read = match stream.read(&mut chunk) {
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => panic!("reading test HTTP request failed: {error}"),
            };
            if read == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..read]);
            if let Some(header_end) = find_header_end(&buffer) {
                let header = String::from_utf8_lossy(&buffer[..header_end]);
                let method = header
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().next())
                    .unwrap_or("")
                    .to_string();
                let headers = header
                    .lines()
                    .skip(1)
                    .filter_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        Some((name.trim().to_string(), value.trim().to_string()))
                    })
                    .collect::<Vec<_>>();
                let content_length = header
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        if name.eq_ignore_ascii_case("content-length") {
                            value.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
                let body_start = header_end + 4;
                let have_body = buffer.len().saturating_sub(body_start);
                if have_body >= content_length {
                    let body =
                        String::from_utf8(buffer[body_start..body_start + content_length].to_vec())
                            .unwrap();
                    return TestHttpRequest {
                        method,
                        headers,
                        body,
                    };
                }
            }
        }
        TestHttpRequest {
            method: String::new(),
            headers: Vec::new(),
            body: String::new(),
        }
    }

    /// 查找 HTTP header 结束位置。
    fn find_header_end(buffer: &[u8]) -> Option<usize> {
        buffer.windows(4).position(|window| window == b"\r\n\r\n")
    }

    /// 写入测试 HTTP JSON 响应。
    fn write_http_json_response(stream: &mut std::net::TcpStream, body: &str) {
        write_http_status_response(stream, 200, "OK", body);
    }

    /// 写入测试 HTTP 状态响应。
    fn write_http_status_response(
        stream: &mut std::net::TcpStream,
        status: u16,
        reason: &str,
        body: &str,
    ) {
        write!(
            stream,
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .unwrap();
        stream.flush().unwrap();
    }

    fn write_http_status_response_with_headers(
        stream: &mut std::net::TcpStream,
        status: u16,
        reason: &str,
        headers: &[(&str, String)],
        body: &str,
    ) {
        write!(
            stream,
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        )
        .unwrap();
        for (name, value) in headers {
            write!(stream, "{name}: {value}\r\n").unwrap();
        }
        write!(stream, "Connection: close\r\n\r\n{body}").unwrap();
        stream.flush().unwrap();
    }
}
