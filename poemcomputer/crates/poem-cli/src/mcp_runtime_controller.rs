#[path = "mcp_failure_supervisor.rs"]
mod failure_supervisor;
#[path = "mcp_source_guard.rs"]
pub(crate) mod source_guard;
use crate::CliContext;
use crate::runtime::{
    RuntimeMcpServerDiagnostic, configured_mcp_provider_for_context,
    mcp_server_allowed_by_context_policy,
};
use poem_i18n::{t, t_with_params};
use poem_mcp::registry::HealthStatus;
use poem_mcp::{
    ConnectionManagerConfig, McpCacheScope, McpCancellationToken, McpConnectionIdentity,
    McpConnectionManager, McpError, McpPrompt, McpProvider, McpRequestControl, McpResource,
    McpTool, McpToolInfo, PermissionCheck, RealMcpProvider, ResourceContent, ResourceTemplate,
    ServerCapabilities, ToolCallResult,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

// Desktop applications exposed through MCP (for example AutoCAD)
// are single-instance COM/IPC endpoints. Separate GUI sessions may have
// separate stdio providers, but their tool calls must still be serialized per
// server process-wide.
static DESKTOP_MCP_LOCKS: std::sync::OnceLock<Mutex<BTreeMap<String, Arc<Mutex<()>>>>> =
    std::sync::OnceLock::new();

fn desktop_mcp_lock(server_name: &str) -> Option<Arc<Mutex<()>>> {
    let leaf = server_name.rsplit(':').next().unwrap_or(server_name);
    let backend = match leaf {
        "cad-mcp" | "autocad" => "desktop:autocad",
        "solidworks" | "solidworks-automation" => "desktop:solidworks",
        "kicad" => "desktop:kicad",
        _ => return None,
    };
    let locks = DESKTOP_MCP_LOCKS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut locks = locks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    Some(
        locks
            .entry(backend.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone(),
    )
}

#[derive(Clone)]
struct McpAsyncRuntime {
    inner: Arc<McpAsyncRuntimeInner>,
}

struct McpAsyncRuntimeInner {
    handle: Option<tokio::runtime::Handle>,
    initialization_error: Option<String>,
    shutdown: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl std::fmt::Debug for McpAsyncRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpAsyncRuntime")
            .finish_non_exhaustive()
    }
}

impl Default for McpAsyncRuntime {
    fn default() -> Self {
        let (handle_tx, handle_rx) = std::sync::mpsc::sync_channel(1);
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
        let thread_result = std::thread::Builder::new()
            .name("poem-mcp-async-runtime".to_string())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .thread_name("poem-mcp-async-worker")
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = handle_tx.send(Err(error.to_string()));
                        return;
                    }
                };
                if handle_tx.send(Ok(runtime.handle().clone())).is_err() {
                    return;
                }
                runtime.block_on(async {
                    let _ = shutdown_rx.await;
                });
                runtime.shutdown_timeout(std::time::Duration::from_secs(2));
            });
        let (handle, initialization_error, thread) = match thread_result {
            Ok(thread) => match handle_rx.recv() {
                Ok(Ok(handle)) => (Some(handle), None, Some(thread)),
                Ok(Err(error)) => (None, Some(error), Some(thread)),
                Err(error) => (
                    None,
                    Some(t_with_params(
                        "cli.mcpRuntimeController.handleChannelClosed",
                        &[("error", error.to_string().as_str())],
                    )),
                    Some(thread),
                ),
            },
            Err(error) => (
                None,
                Some(t_with_params(
                    "cli.mcpRuntimeController.threadStartFailed",
                    &[("error", error.to_string().as_str())],
                )),
                None,
            ),
        };
        Self {
            inner: Arc::new(McpAsyncRuntimeInner {
                handle,
                initialization_error,
                shutdown: Mutex::new(Some(shutdown_tx)),
                thread: Mutex::new(thread),
            }),
        }
    }
}

impl McpAsyncRuntime {
    fn connect_sse(
        &self,
        mut provider: RealMcpProvider,
        control: McpRequestControl,
    ) -> (RealMcpProvider, Result<(), McpError>) {
        let Some(handle) = self.inner.handle.as_ref() else {
            return (
                provider,
                Err(McpError::Io {
                    context: t("cli.mcpRuntimeController.initSseRuntime"),
                    description: self
                        .inner
                        .initialization_error
                        .clone()
                        .unwrap_or_else(|| t("cli.mcpRuntimeController.asyncRuntimeUnavailable")),
                }),
            );
        };
        handle.block_on(async move {
            let result = provider.connect_sse_with_control_async(&control).await;
            (provider, result)
        })
    }
}

impl Drop for McpAsyncRuntimeInner {
    fn drop(&mut self) {
        if let Ok(shutdown) = self.shutdown.get_mut()
            && let Some(shutdown) = shutdown.take()
        {
            let _ = shutdown.send(());
        }
        if let Ok(thread) = self.thread.get_mut()
            && let Some(thread) = thread.take()
        {
            let _ = thread.join();
        }
    }
}

struct SharedMcpProvider {
    owner_id: String,
    source_guard: Option<Arc<source_guard::SourceGuard>>,
    server_name: String,
    fingerprint: String,
    provider: Arc<dyn McpProvider>,
    expected_generation: u64,
    active_generation: Arc<AtomicU64>,
    tool_cache: std::sync::Weak<McpConnectionManager>,
    supervisor: Arc<Mutex<failure_supervisor::FailureSupervisor>>,
}

impl SharedMcpProvider {
    fn check_authority(&self) -> Result<(), McpError> {
        if !self.is_current() {
            return Err(McpError::NotConnected);
        }
        if let Some(guard) = &self.source_guard {
            guard.check().map_err(|_| McpError::InvalidInput {
                reason: t("cli.mcpRuntimeController.sourceChanged"),
            })?;
        }
        Ok(())
    }
    fn cached<T>(&self, operation: impl FnOnce() -> Result<T, McpError>) -> Result<T, McpError> {
        self.check_authority()?;
        let result = operation();
        self.check_authority()?;
        result
    }
    fn is_current(&self) -> bool {
        self.active_generation.load(Ordering::Acquire) == self.expected_generation
    }

    fn with_provider<T>(
        &self,
        operation: impl FnOnce(&dyn McpProvider) -> Result<T, McpError>,
    ) -> Result<T, McpError> {
        self.with_provider_control(&McpRequestControl::default(), false, operation)
    }
    fn with_provider_control<T>(
        &self,
        control: &McpRequestControl,
        settle_success: bool,
        operation: impl FnOnce(&dyn McpProvider) -> Result<T, McpError>,
    ) -> Result<T, McpError> {
        self.with_provider_checked(control, settle_success, settle_success, operation)
    }
    fn with_provider_checked<T>(
        &self,
        control: &McpRequestControl,
        settle_success: bool,
        may_mutate: bool,
        operation: impl FnOnce(&dyn McpProvider) -> Result<T, McpError>,
    ) -> Result<T, McpError> {
        control.check()?;
        self.check_authority()?;
        let desktop_lock = desktop_mcp_lock(&self.server_name);
        let _guard = if let Some(lock) = desktop_lock.as_ref() {
            Some(loop {
                control.check()?;
                match lock.try_lock() {
                    Ok(guard) => break guard,
                    Err(std::sync::TryLockError::WouldBlock) => {
                        std::thread::sleep(std::time::Duration::from_millis(5))
                    }
                    Err(_) => return Err(McpError::NotConnected),
                }
            })
        } else {
            None
        };
        control.check()?;
        self.supervisor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .check(&self.server_name, &self.fingerprint)
            .map_err(|reason| McpError::InvalidInput { reason })?;
        let attempt_epoch = self
            .supervisor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .attempt_epoch(&self.server_name, &self.fingerprint);
        control.check()?;
        self.check_authority()?;
        let result = operation(self.provider.as_ref());
        if self.check_authority().is_err() || control.check().is_err() {
            return Err(if may_mutate {
                McpError::OutcomeUnknown {
                    method: if settle_success {
                        "tools/call".into()
                    } else {
                        "notifications/send".into()
                    },
                    reason: t("cli.mcpRuntimeController.authorityChangedAfterDispatch"),
                }
            } else {
                McpError::InvalidInput {
                    reason: t("cli.mcpRuntimeController.authorityChangedBeforeDelivery"),
                }
            });
        }
        if self.is_current()
            && result.as_ref().err().is_some_and(|error| {
                matches!(
                    error,
                    McpError::Io { .. }
                        | McpError::NotConnected
                        | McpError::Parse { .. }
                        | McpError::OutcomeUnknown { .. }
                )
            })
        {
            self.supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .failed_at(&self.server_name, &self.fingerprint, &attempt_epoch);
        }
        if settle_success && self.is_current() && result.is_ok() {
            self.supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .succeeded_at(&self.server_name, &self.fingerprint, &attempt_epoch);
        }
        result
    }
}

impl McpProvider for SharedMcpProvider {
    fn cached_content_authority(&self) -> Result<Option<String>, McpError> {
        self.check_authority()?;
        Ok(Some(format!(
            "{}:{}:{}:{}",
            self.owner_id, self.server_name, self.fingerprint, self.expected_generation
        )))
    }
    fn routing_catalog(&self) -> poem_mcp::McpRoutingCatalog {
        if let Some(manager) = self.tool_cache.upgrade() {
            return self
                .cached(|| Ok(manager.routing_catalog(&self.server_name)))
                .unwrap_or_default();
        }
        self.cached(|| Ok(self.provider.routing_catalog()))
            .unwrap_or_default()
    }

    fn call_tool(&self, name: &str, input_json: &str) -> Result<String, McpError> {
        let result = self.with_provider_control(&McpRequestControl::default(), true, |provider| {
            provider.call_tool(name, input_json)
        });
        result
    }

    fn call_tool_result_with_control(
        &self,
        name: &str,
        input_json: &str,
        control: &McpRequestControl,
    ) -> Result<ToolCallResult, McpError> {
        let result = self.with_provider_control(control, true, |provider| {
            provider.call_tool_result_with_control(name, input_json, control)
        });
        result
    }

    fn read_resource(&self, uri: &str) -> Result<String, McpError> {
        self.with_provider(|provider| provider.read_resource(uri))
    }

    fn list_resources(&self) -> Result<Vec<McpResource>, McpError> {
        if let Some(manager) = self.tool_cache.upgrade() {
            return self.cached(|| manager.list_resources(&self.server_name));
        }
        self.with_provider(McpProvider::list_resources)
    }

    fn list_resource_templates(&self) -> Result<Vec<ResourceTemplate>, McpError> {
        self.with_provider(McpProvider::list_resource_templates)
    }

    fn list_tools_metadata(&self) -> Result<Vec<McpTool>, McpError> {
        if let Some(manager) = self.tool_cache.upgrade() {
            return self.cached(|| manager.list_tools(&self.server_name));
        }
        self.with_provider(McpProvider::list_tools_metadata)
    }

    fn list_prompts_metadata(&self) -> Result<Vec<McpPrompt>, McpError> {
        if let Some(manager) = self.tool_cache.upgrade() {
            return self.cached(|| manager.list_prompts(&self.server_name));
        }
        self.with_provider(McpProvider::list_prompts_metadata)
    }

    fn server_instructions(&self) -> Option<String> {
        self.cached(|| Ok(self.provider.server_instructions()))
            .ok()
            .flatten()
    }

    fn send_notification(&self, method: &str, params: serde_json::Value) -> Result<(), McpError> {
        self.with_provider_checked(&McpRequestControl::default(), false, true, |provider| {
            provider.send_notification(method, params)
        })
    }

    fn send_notification_with_control(
        &self,
        method: &str,
        params: serde_json::Value,
        control: &McpRequestControl,
    ) -> Result<(), McpError> {
        self.with_provider_checked(control, false, true, |provider| {
            provider.send_notification_with_control(method, params, control)
        })
    }

    fn experimental_capability(&self, name: &str) -> Option<serde_json::Value> {
        self.cached(|| Ok(self.provider.experimental_capability(name)))
            .ok()
            .flatten()
    }

    fn list_resources_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<McpResource>, McpError> {
        self.with_provider_checked(control, false, false, |provider| {
            provider.list_resources_with_control(control)
        })
    }
    fn list_tools_metadata_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<McpTool>, McpError> {
        self.with_provider_checked(control, false, false, |provider| {
            provider.list_tools_metadata_with_control(control)
        })
    }
    fn list_resource_templates_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<ResourceTemplate>, McpError> {
        self.with_provider_checked(control, false, false, |provider| {
            provider.list_resource_templates_with_control(control)
        })
    }
    fn list_prompts_metadata_with_control(
        &self,
        control: &McpRequestControl,
    ) -> Result<Vec<McpPrompt>, McpError> {
        self.with_provider_checked(control, false, false, |provider| {
            provider.list_prompts_metadata_with_control(control)
        })
    }
    fn read_resource_contents_with_control(
        &self,
        uri: &str,
        control: &McpRequestControl,
    ) -> Result<Vec<ResourceContent>, McpError> {
        self.with_provider_checked(control, false, false, |provider| {
            provider.read_resource_contents_with_control(uri, control)
        })
    }
    fn get_prompt_with_arguments_with_control(
        &self,
        name: &str,
        arguments: &std::collections::HashMap<String, String>,
        control: &McpRequestControl,
    ) -> Result<String, McpError> {
        self.with_provider_checked(control, false, false, |provider| {
            provider.get_prompt_with_arguments_with_control(name, arguments, control)
        })
    }
    fn read_resource_contents(&self, uri: &str) -> Result<Vec<ResourceContent>, McpError> {
        self.with_provider(|provider| provider.read_resource_contents(uri))
    }

    fn get_prompt(&self, name: &str) -> Result<String, McpError> {
        self.with_provider(|provider| provider.get_prompt(name))
    }

    fn get_prompt_with_arguments(
        &self,
        name: &str,
        arguments: &std::collections::HashMap<String, String>,
    ) -> Result<String, McpError> {
        self.with_provider(|provider| provider.get_prompt_with_arguments(name, arguments))
    }

    fn get_prompt_result_with_control(
        &self,
        name: &str,
        arguments: &std::collections::HashMap<String, String>,
        control: &McpRequestControl,
    ) -> Result<serde_json::Value, McpError> {
        self.with_provider_checked(control, false, false, |provider| {
            let result = provider.get_prompt_result_with_control(name, arguments, control)?;
            poem_mcp::registry::validate_prompt_result(&result)?;
            Ok(result)
        })
    }

    fn get_tool_info(&self, name: &str) -> Option<McpToolInfo> {
        self.cached(|| Ok(self.provider.get_tool_info(name)))
            .ok()
            .flatten()
    }

    fn check_permission(&self, tool_name: &str) -> PermissionCheck {
        if self.check_authority().is_err() {
            return PermissionCheck::Denied {
                reason: t_with_params(
                    "cli.mcpRuntimeController.leaseStale",
                    &[("server", self.server_name.as_str())],
                ),
            };
        }
        let result = self.provider.check_permission(tool_name);
        if self.check_authority().is_err() {
            return PermissionCheck::Denied {
                reason: t("cli.mcpRuntimeController.sourceAuthChanged"),
            };
        }
        result
    }

    fn get_capabilities(&self) -> Option<ServerCapabilities> {
        self.cached(|| Ok(self.provider.get_capabilities()))
            .ok()
            .flatten()
    }

    fn health_check(&self) -> Result<HealthStatus, McpError> {
        self.with_provider(McpProvider::health_check)
    }

    fn prewarm(&self) -> Result<(), McpError> {
        self.with_provider(McpProvider::prewarm)
    }

    fn shutdown(&self) -> Result<(), McpError> {
        if !self.is_current() {
            return Err(McpError::NotConnected);
        }
        self.provider.shutdown()
    }

    fn server_name(&self) -> Option<&str> {
        Some(&self.server_name)
    }

    fn connection_identity(&self) -> Option<McpConnectionIdentity> {
        self.check_authority()
            .is_ok()
            .then(|| McpConnectionIdentity {
                server_name: self.server_name.clone(),
                fingerprint: self.fingerprint.clone(),
                generation: self.expected_generation,
            })
    }
}

struct ManagedMcpConnection {
    source_guard: Option<Arc<source_guard::SourceGuard>>,
    fingerprint: String,
    generation: u64,
    provider: Arc<dyn McpProvider>,
    diagnostic: RuntimeMcpServerDiagnostic,
}

impl std::fmt::Debug for ManagedMcpConnection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedMcpConnection")
            .field("fingerprint", &self.fingerprint)
            .field("generation", &self.generation)
            .field("diagnostic", &self.diagnostic)
            .finish_non_exhaustive()
    }
}

struct PendingMcpConnection {
    source_guard: Option<Arc<source_guard::SourceGuard>>,
    supervisor_epoch: String,
    name: String,
    transport: String,
    fingerprint: String,
    cache_scope: McpCacheScope,
    provider: PendingMcpProvider,
}

enum PendingMcpProvider {
    Real(RealMcpProvider),
    #[cfg(test)]
    Injected {
        provider: Arc<dyn McpProvider>,
        startup_delay: std::time::Duration,
    },
}

impl PendingMcpProvider {
    fn connected_provider(self) -> Arc<dyn McpProvider> {
        match self {
            Self::Real(provider) => Arc::new(provider),
            #[cfg(test)]
            Self::Injected { provider, .. } => provider,
        }
    }

    fn set_metadata_change_observer(&mut self, observer: poem_mcp::McpMetadataChangeObserver) {
        match self {
            Self::Real(provider) => provider.set_metadata_change_observer(observer),
            #[cfg(test)]
            Self::Injected { .. } => {}
        }
    }

    fn set_notification_observer(&mut self, observer: poem_mcp::McpNotificationObserver) {
        match self {
            Self::Real(provider) => provider.set_notification_observer(observer),
            #[cfg(test)]
            Self::Injected { .. } => {}
        }
    }
}

#[cfg(test)]
#[derive(Clone)]
struct TestStartupInjection {
    provider: Arc<dyn McpProvider>,
    startup_delay: std::time::Duration,
}

#[cfg(test)]
fn test_startup_injections()
-> &'static Mutex<std::collections::HashMap<String, TestStartupInjection>> {
    static INJECTIONS: std::sync::OnceLock<
        Mutex<std::collections::HashMap<String, TestStartupInjection>>,
    > = std::sync::OnceLock::new();
    INJECTIONS.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

#[cfg(test)]
fn register_test_startup_injection(
    provider: Arc<dyn McpProvider>,
    startup_delay: std::time::Duration,
) -> String {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    let url = format!(
        "test://mcp-startup/{}",
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    );
    test_startup_injections()
        .lock()
        .expect("test MCP startup injection registry lock")
        .insert(
            url.clone(),
            TestStartupInjection {
                provider,
                startup_delay,
            },
        );
    url
}

#[cfg(test)]
fn test_startup_injection_for_url(url: &str) -> Option<TestStartupInjection> {
    test_startup_injections()
        .lock()
        .ok()
        .and_then(|injections| injections.get(url).cloned())
}
/// 由父上下文持有、当前 controller 仅只读复用的 MCP provider。
///
/// inherited lease 永远不能由子 controller shutdown；当父 provider generation
/// 失效时，下次同步会移除此 lease，并按子上下文配置重新建立 owned connection。
struct InheritedMcpConnection {
    fingerprint: String,
    provider: Arc<dyn McpProvider>,
    diagnostic: RuntimeMcpServerDiagnostic,
}

impl std::fmt::Debug for InheritedMcpConnection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("InheritedMcpConnection")
            .field("fingerprint", &self.fingerprint)
            .field("diagnostic", &self.diagnostic)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone)]
pub struct McpStartupPolicy {
    pub max_concurrency: usize,
    pub server_timeout: std::time::Duration,
    pub total_budget: std::time::Duration,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct McpRuntimeInstanceDiagnostic {
    pub instance_id: String,
    pub owner_id: String,
    pub server_name: String,
    pub state: String,
    pub generation: u64,
    pub owned: bool,
    pub inherited: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct McpRuntimeSnapshot {
    /// Per-owner entries; unlike servers this never merges same-named child hosts.
    pub instances: Vec<McpRuntimeInstanceDiagnostic>,
    pub owned_connection_count: usize,
    pub plugin_failures: Vec<crate::runtime::PluginRuntimeFailure>,
    pub servers: Vec<RuntimeMcpServerDiagnostic>,
    pub connected_count: usize,
    pub inherited_count: usize,
    pub total_count: usize,
    pub tool_cache_entries: usize,
    pub cached_tool_count: usize,
}

/// Lists configuration and observed state without initializing an MCP provider.
pub(crate) struct ListConnectorsTool(pub(crate) CliContext);

impl poem_tools::Tool for ListConnectorsTool {
    fn name(&self) -> &str {
        "ListConnectors"
    }
    fn description(&self) -> &str {
        "List native configured MCP servers allowed in this context, optionally filtering by query keywords. Returns server identifiers, transport, configured disabled state and controller observations; missing observations are unknown. Does not initialize, connect, authenticate, install or call a service, search cloud catalogs, or expose endpoint/header/environment/command values. Observed state is not a guarantee of current tool availability."
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{"query":{"type":"string"}},"additionalProperties":false})
    }
    fn is_read_only(&self, _: &poem_protocol::ToolUse) -> bool {
        true
    }
    fn execute(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        let input: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&call.input_json).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
        if input.keys().any(|key| key != "query") {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: t("cli.mcpRuntimeController.listConnectorsOnlyQuery"),
            });
        }
        let query = input
            .get("query")
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: t("cli.mcpRuntimeController.listConnectorsQueryString"),
                    })
            })
            .transpose()?
            .unwrap_or("")
            .trim();
        let keywords = query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        let configured = effective_mcp_servers(&self.0).map_err(|error| {
            poem_tools::ToolError::InvalidInput {
                reason: poem_secrets::sanitize(&error.to_string()),
            }
        })?;
        let (diagnostics, connecting) = {
            let controller =
                self.0
                    .mcp_runtime
                    .lock()
                    .map_err(|_| poem_tools::ToolError::InvalidInput {
                        reason: t("cli.mcpRuntimeController.controllerUnavailable"),
                    })?;
            (
                controller.diagnostics_for_context(&self.0),
                controller.connecting_servers_for_context(&self.0),
            )
        };
        let diagnostics = diagnostics.map_err(|error| poem_tools::ToolError::InvalidInput {
            reason: error.to_string(),
        })?;
        let connecting = connecting.map_err(|error| poem_tools::ToolError::InvalidInput {
            reason: error.to_string(),
        })?;
        let servers = configured.into_iter().filter(|(name,_)| mcp_server_allowed_by_context_policy(&self.0,name))
            .filter_map(|(name,config)| {
                let diagnostic = diagnostics.iter().find(|server| server.name == name);
                let state = if config.disabled { "disabled" } else if connecting.contains(&name) { "connecting" }
                    else { diagnostic.map(|server|server.state.as_str()).unwrap_or("not_observed") };
                let transport = config.transport.as_deref().unwrap_or("stdio");
                let searchable = format!("{name} {transport} {state}").to_lowercase();
                if !keywords.is_empty() && !keywords.iter().any(|keyword| searchable.contains(keyword.as_str())) { return None; }
                Some(serde_json::json!({"server":name,"transport":transport,"configured_disabled":config.disabled,
                    "observed_state":state,"diagnostic_tool_count":diagnostic.map(|server|server.tool_count)}))
            }).collect::<Vec<_>>();
        Ok(poem_tools::ToolExecution::new(poem_protocol::ToolResult::new(call.id.clone(),serde_json::json!({
            "scope":"configured_mcp_servers_allowed_in_current_context","configuration_state":"current_session_snapshot",
            "observation":"controller_snapshot_at_call; not proof of live reachability, authentication or callable tools",
            "query":query,"count":servers.len(),"servers":servers
        }).to_string(),false),Vec::new()))
    }
}

impl Default for McpStartupPolicy {
    fn default() -> Self {
        Self {
            max_concurrency: startup_concurrency(),
            server_timeout: startup_server_timeout(),
            total_budget: startup_total_budget(),
        }
    }
}
/// Maps a failed startup back to a typed `McpError`. `connect` only carries the rendered
/// diagnostic string, so the authorization gate is tracked separately and restored here;
/// otherwise it would be wrapped as `InvalidInput` and misclassified as invalid tool input.
fn startup_failure_error(reason: String, unauthorized: bool) -> McpError {
    if unauthorized {
        McpError::Unauthorized
    } else {
        McpError::InvalidInput { reason }
    }
}

/// 跨 GUI/TUI/CLI 可复用的持久 MCP 连接生命周期控制器。
pub struct McpRuntimeController {
    supervisor: Arc<Mutex<failure_supervisor::FailureSupervisor>>,
    owner_id: String,
    plugin_failures: Vec<crate::runtime::PluginRuntimeFailure>,
    lifecycle_epoch: u64,
    server_epochs: BTreeMap<String, u64>,
    parent_server_catalog: BTreeMap<String, String>,
    configured_catalog: BTreeMap<String, String>,
    parent_revoked_servers: BTreeSet<String>,
    revoked_child_servers: BTreeSet<String>,
    config_signature: Option<String>,
    workspace_identity: Option<String>,
    workspace_binding: Option<String>,
    retired: bool,
    startup_locks: BTreeMap<String, Arc<Mutex<()>>>,
    startup_requests: BTreeMap<String, McpCancellationToken>,
    startup_source_guards: BTreeMap<String, Arc<source_guard::SourceGuard>>,
    defer_channel_registration: bool,
    eligible_host_failures: BTreeMap<String, String>,
    /// Servers whose most recent startup was rejected by the authorization gate (`McpError::Unauthorized`).
    unauthorized_startups: BTreeSet<String>,
    child_owners: Vec<std::sync::Weak<Mutex<Self>>>,
    plugin_host_catalog: BTreeMap<String, String>,
    plugin_host_policy: Option<BTreeMap<String, String>>,
    connections: BTreeMap<String, ManagedMcpConnection>,
    inherited_connections: BTreeMap<String, InheritedMcpConnection>,
    disconnected: BTreeSet<String>,
    diagnostics: BTreeMap<String, RuntimeMcpServerDiagnostic>,
    generations: BTreeMap<String, Arc<AtomicU64>>,
    oauth_states: BTreeMap<String, String>,
    startup_policy: McpStartupPolicy,
    async_runtime: McpAsyncRuntime,
    connection_manager: Arc<McpConnectionManager>,
    channel_runtime: Option<std::sync::Weak<poem_mcp::ChannelRuntime>>,
}

impl Default for McpRuntimeController {
    fn default() -> Self {
        Self {
            supervisor: Arc::new(Mutex::new(Default::default())),
            owner_id: uuid::Uuid::new_v4().to_string(),
            plugin_failures: Vec::new(),
            lifecycle_epoch: 0,
            server_epochs: BTreeMap::new(),
            parent_server_catalog: BTreeMap::new(),
            configured_catalog: BTreeMap::new(),
            parent_revoked_servers: BTreeSet::new(),
            revoked_child_servers: BTreeSet::new(),
            config_signature: None,
            workspace_identity: None,
            workspace_binding: None,
            retired: false,
            startup_locks: BTreeMap::new(),
            startup_requests: BTreeMap::new(),
            startup_source_guards: BTreeMap::new(),
            defer_channel_registration: false,
            eligible_host_failures: BTreeMap::new(),
            unauthorized_startups: BTreeSet::new(),
            child_owners: Vec::new(),
            plugin_host_catalog: BTreeMap::new(),
            plugin_host_policy: None,
            connections: BTreeMap::new(),
            inherited_connections: BTreeMap::new(),
            disconnected: BTreeSet::new(),
            diagnostics: BTreeMap::new(),
            generations: BTreeMap::new(),
            oauth_states: BTreeMap::new(),
            startup_policy: McpStartupPolicy::default(),
            async_runtime: McpAsyncRuntime::default(),
            connection_manager: Arc::new(McpConnectionManager::new(
                ConnectionManagerConfig::default(),
            )),
            channel_runtime: None,
        }
    }
}

impl McpRuntimeController {
    fn configure_supervisor(&mut self, context: &CliContext) -> Result<(), String> {
        #[cfg(not(test))]
        {
            let settings = poem_config::user_settings_file_path();
            let parent = settings
                .parent()
                .ok_or_else(|| t("cli.mcpRuntimeController.userSettingsDirUnavailable"))?;
            let root = parent.join("mcp-failure-supervisor");
            let matches = self
                .supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .matches_scope(&root, &context.workspace_root)?;
            if !matches {
                let mut next = failure_supervisor::FailureSupervisor::default();
                next.configure(root, &context.workspace_root)?;
                self.supervisor = Arc::new(Mutex::new(next));
            }
        }
        #[cfg(test)]
        let _ = context;
        Ok(())
    }
    /// Native user maintenance only; never part of the plugin host bridge.
    pub fn supervisor_maintenance_snapshot(
        &mut self,
        context: &CliContext,
    ) -> Result<serde_json::Value, String> {
        self.configure_supervisor(context)?;
        let servers = effective_mcp_servers(context)
            .map_err(|_| t("cli.mcpRuntimeController.cannotResolveFullConfig"))?;
        let current = servers
            .iter()
            .map(|(name, config)| (name.clone(), connection_transport_fingerprint(config)))
            .collect();
        self.supervisor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .management_snapshot(&current)
    }
    pub fn maintain_supervisor(
        &mut self,
        context: &CliContext,
        snapshot_token: &str,
        selected: &[String],
        reset_corrupt: bool,
        include_isolated: bool,
    ) -> Result<serde_json::Value, String> {
        self.configure_supervisor(context)?;
        let servers = effective_mcp_servers(context)
            .map_err(|_| t("cli.mcpRuntimeController.cannotResolveFullConfig"))?;
        let current = servers
            .iter()
            .map(|(name, config)| (name.clone(), connection_transport_fingerprint(config)))
            .collect();
        self.supervisor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .maintain(
                &current,
                snapshot_token,
                selected,
                reset_corrupt,
                include_isolated,
            )
    }
    pub fn register_child_owner(&mut self, child: &Arc<Mutex<Self>>) {
        self.child_owners.retain(|owner| owner.strong_count() > 0);
        self.child_owners.push(Arc::downgrade(child));
        if self.config_signature.is_some() {
            let mut child = child.lock().unwrap_or_else(|e| e.into_inner());
            child.plugin_host_policy = Some(self.plugin_host_catalog.clone());
            child.parent_server_catalog = self.configured_catalog.clone();
            child
                .parent_revoked_servers
                .extend(self.revoked_child_servers.iter().cloned());
        }
    }

    pub fn connect_shared_provider(
        owner: &Arc<Mutex<Self>>,
        context: &CliContext,
        name: &str,
        control: &McpRequestControl,
    ) -> Result<Arc<dyn McpProvider>, McpError> {
        let epoch = {
            let mut controller = owner.lock().map_err(|_| McpError::NotConnected)?;
            controller.bind_workspace(context)?;
            controller.disconnected.remove(name);
            controller.server_epoch(name)
        };
        Self::ensure_shared_provider(owner, context, name, epoch, control)
    }

    /// Explicit user recovery only. Ordinary tools and lazy startup must use connect_shared_provider.
    pub fn retry_shared_provider(
        owner: &Arc<Mutex<Self>>,
        context: &CliContext,
        name: &str,
        control: &McpRequestControl,
    ) -> Result<Arc<dyn McpProvider>, McpError> {
        {
            let mut controller = owner.lock().map_err(|_| McpError::NotConnected)?;
            controller.bind_workspace(context)?;
            controller
                .configure_supervisor(context)
                .map_err(|reason| McpError::InvalidInput { reason })?;
            let servers =
                effective_mcp_servers(context).map_err(|error| McpError::InvalidInput {
                    reason: error.to_string(),
                })?;
            let config = servers.get(name).ok_or(McpError::NotConnected)?;
            controller
                .supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .reset_configured(name, &connection_transport_fingerprint(config))
                .map_err(|reason| McpError::InvalidInput { reason })?;
            // Explicit retry creates a fresh lease and source binding.
            controller.disconnect(name);
        }
        Self::connect_shared_provider(owner, context, name, control)
    }

    pub fn lifecycle_epoch(&self) -> u64 {
        self.lifecycle_epoch.wrapping_shl(32)
    }

    fn validate_workspace(&self, context: &CliContext) -> Result<(), McpError> {
        if self.retired {
            return Err(McpError::NotConnected);
        }
        let identity = poem_plugins::identity::workspace_key(&context.workspace_root)
            .map_err(|reason| McpError::InvalidInput { reason })?;
        if self
            .workspace_identity
            .as_ref()
            .is_some_and(|current| current != &identity)
            || self
                .workspace_binding
                .as_ref()
                .is_some_and(|current| current != &identity)
        {
            return Err(McpError::InvalidInput {
                reason: t("cli.mcpRuntimeController.workspaceChanged"),
            });
        }
        Ok(())
    }

    pub(crate) fn restrict_to_workspace(&mut self, context: &CliContext) -> Result<(), String> {
        self.validate_workspace(context)
            .map_err(|error| error.to_string())?;
        self.workspace_binding = Some(poem_plugins::identity::workspace_key(
            &context.workspace_root,
        )?);
        Ok(())
    }

    fn bind_workspace(&mut self, context: &CliContext) -> Result<(), McpError> {
        self.validate_workspace(context)?;
        self.workspace_identity = Some(
            poem_plugins::identity::workspace_key(&context.workspace_root)
                .map_err(|reason| McpError::InvalidInput { reason })?,
        );
        Ok(())
    }

    pub fn capture_server_epoch(&mut self, name: &str) -> u64 {
        self.server_epochs.entry(name.into()).or_default();
        self.server_epoch(name)
    }

    pub fn server_epoch(&self, name: &str) -> u64 {
        self.lifecycle_epoch.wrapping_shl(32)
            | (self.server_epochs.get(name).copied().unwrap_or(0) & 0xffff_ffff)
    }

    /// Initialize outside the global lock; concurrent calls coalesce per server.
    pub fn ensure_shared_provider(
        owner: &Arc<Mutex<Self>>,
        context: &CliContext,
        name: &str,
        epoch: u64,
        control: &McpRequestControl,
    ) -> Result<Arc<dyn McpProvider>, McpError> {
        let invalid = || McpError::InvalidInput {
            reason: t("cli.mcpRuntimeController.configurationChanged"),
        };
        let servers = effective_mcp_servers(context).map_err(|_| invalid())?;
        let current = |controller: &Self| {
            controller.validate_workspace(context).is_ok()
                && !controller.parent_revoked_servers.contains(name)
                && !controller.revoked_child_servers.contains(name)
                && mcp_server_allowed_by_context_policy(context, name)
                && (controller.config_signature.is_none()
                    || servers.get(name).is_some_and(|config| {
                        !config.disabled
                            && controller.configured_catalog.get(name)
                                == Some(&connection_transport_fingerprint(config))
                    }))
        };
        let lock = {
            let mut controller = owner.lock().map_err(|_| invalid())?;
            controller.bind_workspace(context)?;
            if controller.server_epoch(name) != epoch
                || controller.disconnected.contains(name)
                || !current(&controller)
            {
                return Err(invalid());
            }
            controller
                .startup_locks
                .entry(name.into())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _guard = loop {
            control.check()?;
            match lock.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(5))
                }
                Err(_) => return Err(invalid()),
            }
        };
        let mut worker = {
            let mut controller = owner.lock().map_err(|_| invalid())?;
            if controller.server_epoch(name) != epoch
                || controller.disconnected.contains(name)
                || !current(&controller)
            {
                return Err(invalid());
            }
            if let Some(provider) = controller.active_provider_leases().remove(name) {
                return Ok(provider);
            }
            if let Some(guard) = source_guard::capture_connection(context, name)
                .map_err(|reason| McpError::InvalidInput { reason })?
            {
                controller.startup_source_guards.insert(name.into(), guard);
            }
            controller
                .startup_requests
                .insert(name.into(), control.cancellation_token());
            let mut worker = Self::new();
            worker.supervisor = controller.supervisor.clone();
            worker.defer_channel_registration = true;
            worker.startup_policy = controller.startup_policy.clone();
            worker.async_runtime = controller.async_runtime.clone();
            worker.connection_manager = controller.connection_manager.clone();
            worker.generations = controller.generations.clone();
            worker.plugin_host_policy = controller.plugin_host_policy.clone();
            worker
        };
        let result = worker.connect_with_control(context, name, control);
        let mut controller = owner.lock().map_err(|_| invalid())?;
        controller.startup_requests.remove(name);
        let source_changed = controller
            .startup_source_guards
            .remove(name)
            .is_some_and(|guard| guard.check().is_err());
        if source_changed {
            controller.disconnect(name);
            return Err(invalid());
        }
        if controller.server_epoch(name) != epoch
            || controller.disconnected.contains(name)
            || !current(&controller)
        {
            return Err(invalid());
        }
        if let Some(value) = worker.diagnostics.remove(name) {
            if let Some(config) = servers.get(name) {
                let fingerprint = connection_transport_fingerprint(config);
                let mut supervisor = controller
                    .supervisor
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if value.state == "connected" {
                    if let Some(epoch) = worker.eligible_host_failures.remove(name) {
                        supervisor.succeeded_at(name, &fingerprint, &epoch);
                    }
                } else if let Some(epoch) = worker.eligible_host_failures.remove(name) {
                    supervisor.failed_at(name, &fingerprint, &epoch);
                }
            }
            controller.diagnostics.insert(name.into(), value);
        }
        if let Err(reason) = result {
            return Err(startup_failure_error(
                reason,
                worker.unauthorized_startups.contains(name),
            ));
        }
        control.check()?;
        if let Some(generation) = worker.generations.get(name) {
            controller
                .generations
                .insert(name.into(), generation.clone());
        }
        if let Some(connection) = worker.connections.remove(name) {
            controller.connections.insert(name.into(), connection);
        }
        controller.channel_runtime = Some(Arc::downgrade(&context.channel_runtime));
        controller.sync_channel_registrations(context);
        controller
            .active_provider_leases()
            .remove(name)
            .ok_or(McpError::NotConnected)
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// Explicitly terminate every owned MCP provider. This is used by the GUI
    /// exit hook because Tauri can retain managed state until after the run
    /// loop returns, which otherwise leaves local Python children alive.
    pub fn shutdown(&mut self) {
        self.lifecycle_epoch = self.lifecycle_epoch.wrapping_add(1);
        for (_, cancellation) in std::mem::take(&mut self.startup_requests) {
            cancellation.cancel();
        }
        self.startup_source_guards.clear();
        for owner in &self.child_owners {
            if let Some(owner) = owner.upgrade() {
                let mut child = owner.lock().unwrap_or_else(|e| e.into_inner());
                if self.retired {
                    child.retire();
                } else {
                    child.shutdown();
                }
            }
        }
        let names = self.connections.keys().cloned().collect::<Vec<_>>();
        for name in names {
            if self.defer_channel_registration {
                // An unpublished handshake worker borrows generation handles
                // from the owner. Its disposal must not revoke a newer lease
                // published by that owner while this handshake was cancelled.
                if let Some(connection) = self.connections.remove(&name) {
                    let _ = connection.provider.shutdown();
                }
            } else {
                self.remove_connection(&name);
            }
        }
        self.inherited_connections.clear();
        self.disconnected.clear();
        self.diagnostics.clear();
        self.oauth_states.clear();
    }

    /// Terminal owner disposal. Unlike shutdown, this cannot be reopened by a
    /// late query or a retained context after application exit.
    pub fn retire(&mut self) {
        self.retired = true;
        self.shutdown();
    }

    pub fn with_startup_policy(mut self, policy: McpStartupPolicy) -> Self {
        self.startup_policy = policy;
        self
    }
    pub fn sync(&mut self, context: &CliContext) -> Vec<RuntimeMcpServerDiagnostic> {
        self.sync_with_startup_control(context, McpCancellationToken::new())
    }

    /// Reconcile catalogs and revoke stale leases without starting processes.
    pub fn sync_without_startup(
        &mut self,
        context: &CliContext,
    ) -> Vec<RuntimeMcpServerDiagnostic> {
        self.sync_selected(context, McpCancellationToken::new(), false, false)
    }

    pub fn sync_with_startup_control(
        &mut self,
        context: &CliContext,
        startup_cancellation: McpCancellationToken,
    ) -> Vec<RuntimeMcpServerDiagnostic> {
        self.sync_selected(context, startup_cancellation, false, true)
    }

    /// Explicit user-requested bulk connection. Startup and ordinary queries use sync instead.
    pub fn connect_all(&mut self, context: &CliContext) -> Vec<RuntimeMcpServerDiagnostic> {
        self.sync_selected(context, McpCancellationToken::new(), true, true)
    }

    pub fn connect_all_with_startup_control(
        &mut self,
        context: &CliContext,
        cancellation: McpCancellationToken,
    ) -> Vec<RuntimeMcpServerDiagnostic> {
        self.sync_selected(context, cancellation, true, true)
    }

    fn sync_selected(
        &mut self,
        context: &CliContext,
        startup_cancellation: McpCancellationToken,
        explicit_all: bool,
        activate_software: bool,
    ) -> Vec<RuntimeMcpServerDiagnostic> {
        if self.retired {
            return Vec::new();
        }
        // Equal server names/transports do not grant permission to reuse another
        // workspace's providers. Shutdown also invalidates in-flight handshakes.
        let workspace = match poem_plugins::identity::workspace_key(&context.workspace_root) {
            Ok(workspace) => workspace,
            Err(error) => {
                self.shutdown();
                self.set_diagnostic(diagnostic(
                    "plugin-runtime",
                    "plugin",
                    "config_error",
                    None,
                    Some(error),
                ));
                return self.diagnostics();
            }
        };
        if self
            .workspace_binding
            .as_ref()
            .is_some_and(|binding| binding != &workspace)
        {
            return vec![diagnostic(
                "plugin-runtime",
                "plugin",
                "config_error",
                None,
                Some(t("cli.mcpRuntimeController.ownerOtherWorkspace")),
            )];
        }
        if self
            .workspace_identity
            .as_ref()
            .is_some_and(|previous| previous != &workspace)
        {
            self.shutdown();
        }
        self.workspace_identity = Some(workspace);
        self.channel_runtime = Some(Arc::downgrade(&context.channel_runtime));
        self.plugin_failures = crate::runtime::plugin_mcp_catalog_for_runtime(context)
            .map(|catalog| catalog.failures)
            .unwrap_or_else(|error| {
                vec![crate::runtime::PluginRuntimeFailure {
                    plugin_id: "<catalog>".into(),
                    stage: "discovery".into(),
                    path: context.workspace_root.display().to_string(),
                    error: error.to_string(),
                }]
            });
        if let Err(error) = self.configure_supervisor(context) {
            self.set_diagnostic(diagnostic(
                "supervisor",
                "local",
                "supervisor_unavailable",
                None,
                Some(error),
            ));
            return self.diagnostics();
        }
        if interactive_workspace_trust_missing(context) {
            return self.block_untrusted_workspace(context);
        }
        let (effective_servers, plugin_config_error) = match effective_mcp_servers(context) {
            Ok(servers) => (servers, None),
            Err(error) => (
                crate::runtime::effective_mcp_servers_for_runtime(context),
                Some(error.to_string()),
            ),
        };
        for (name, config) in &effective_servers {
            let _ = self
                .supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .check(name, &connection_transport_fingerprint(config));
        }
        let configured = effective_servers.keys().cloned().collect::<BTreeSet<_>>();
        let signature = serde_json::to_string(&(
            &effective_servers,
            context
                .capability_policy
                .as_ref()
                .and_then(|policy| policy.allowed_mcp_servers.as_ref()),
        ))
        .unwrap_or_default();
        let next_catalog = effective_servers
            .iter()
            .filter(|(name, config)| {
                !config.disabled && mcp_server_allowed_by_context_policy(context, name)
            })
            .map(|(name, config)| (name.clone(), connection_transport_fingerprint(config)))
            .collect::<BTreeMap<_, _>>();
        if self.config_signature.is_some() {
            let changed = self
                .configured_catalog
                .iter()
                .filter(|(name, previous)| next_catalog.get(*name) != Some(*previous))
                .map(|(name, _)| name.clone())
                .collect::<Vec<_>>();
            for name in changed {
                if !next_catalog.contains_key(&name) {
                    self.revoked_child_servers.insert(name.clone());
                }
                *self.server_epochs.entry(name.clone()).or_default() += 1;
                if let Some(cancellation) = self.startup_requests.get(&name) {
                    cancellation.cancel();
                }
            }
        }
        self.revoked_child_servers
            .retain(|name| !next_catalog.contains_key(name));
        self.config_signature = Some(signature);
        self.configured_catalog = next_catalog;
        self.plugin_host_catalog = effective_servers
            .iter()
            .filter(|(name, config)| {
                name.starts_with("plugin:")
                    && !config.disabled
                    && mcp_server_allowed_by_context_policy(context, name)
                    && self.plugin_host_policy.as_ref().is_none_or(|policy| {
                        policy.get(*name) == Some(&connection_transport_fingerprint(config))
                    })
            })
            .map(|(name, config)| (name.clone(), connection_transport_fingerprint(config)))
            .collect();
        let stale = self
            .connections
            .keys()
            .filter(|name| !configured.contains(*name))
            .cloned()
            .collect::<Vec<_>>();
        for name in stale {
            self.remove_connection(&name);
        }
        self.inherited_connections
            .retain(|name, _| configured.contains(name));
        self.diagnostics.retain(|name, _| configured.contains(name));
        self.supervisor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(&configured);
        self.disconnected.retain(|name| configured.contains(name));
        self.oauth_states
            .retain(|name, _| configured.contains(name));
        if let Some(error) = plugin_config_error {
            self.set_diagnostic(diagnostic(
                "plugin-runtime",
                "plugin",
                "config_error",
                None,
                Some(error),
            ));
        }

        let startup_servers = crate::runtime::startup_mcp_server_names_for_runtime(context);
        let mut pending_connections = Vec::new();
        for (name, config) in &effective_servers {
            let transport = config.transport.as_deref().unwrap_or("stdio").to_string();
            if config.disabled {
                self.remove_connection(name);
                self.remove_inherited_connection(name);
                self.set_diagnostic(diagnostic(name, &transport, "disabled", None, None));
                continue;
            }
            if !mcp_server_allowed_by_context_policy(context, name)
                || self.plugin_host_policy.as_ref().is_some_and(|policy| {
                    name.starts_with("plugin:")
                        && policy.get(name) != Some(&connection_transport_fingerprint(config))
                })
            {
                self.remove_connection(name);
                self.remove_inherited_connection(name);
                self.set_diagnostic(diagnostic(name, &transport, "policy_blocked", None, None));
                continue;
            }
            if self.disconnected.contains(name) {
                self.set_diagnostic(diagnostic(name, &transport, "disconnected", None, None));
                continue;
            }
            // MCP 子进程的生命周期只由传输配置决定。模型、权限和能力策略
            // 属于请求级配置；把它们放进连接 fingerprint 会让切换模型时
            // 销毁并重新启动同一个 MCP 子进程。
            let fingerprint = connection_transport_fingerprint(config);
            let inherited_diagnostic = self
                .inherited_connections
                .get(name)
                .filter(|connection| connection.fingerprint == fingerprint)
                .map(|connection| connection.diagnostic.clone());
            if let Some(diagnostic) = inherited_diagnostic {
                self.set_diagnostic(diagnostic);
                continue;
            }
            self.remove_inherited_connection(name);
            let unchanged = self
                .connections
                .get(name)
                // Model/provider changes are intentionally orthogonal to MCP
                // transport state.  Do not probe a live stdio child merely
                // because a new query context was built: a transient health
                // check failure (especially while the child is busy) used to
                // tear down and relaunch every MCP server on model switch.
                // Real request failures still invalidate the provider through
                // the normal reconnect path.
                .map(|connection| connection.fingerprint == fingerprint)
                .unwrap_or(false);
            if unchanged {
                if let Some(connection) = self.connections.get(name) {
                    self.set_diagnostic(connection.diagnostic.clone());
                }
                continue;
            }
            self.remove_connection(name);
            if !explicit_all && (!activate_software || !startup_servers.contains(name)) {
                // Validate declarations without initializing any transport.
                match pending_connection(
                    context,
                    name,
                    config,
                    fingerprint,
                    self.startup_policy.server_timeout,
                ) {
                    Ok(_) => {
                        self.set_diagnostic(diagnostic(name, &transport, "on_demand", None, None))
                    }
                    Err(value) => self.set_diagnostic(value),
                }
                continue;
            }
            match pending_connection(
                context,
                name,
                config,
                fingerprint,
                self.startup_policy.server_timeout,
            ) {
                Ok(pending) => pending_connections.push(pending),
                Err(value) => self.set_diagnostic(value),
            }
        }
        self.connect_pending(context, pending_connections, startup_cancellation);
        self.sync_channel_registrations(context);
        for owner in &self.child_owners {
            if let Some(owner) = owner.upgrade() {
                let mut child = owner.lock().unwrap_or_else(|e| e.into_inner());
                child.plugin_host_policy = Some(self.plugin_host_catalog.clone());
                let current_parent = effective_servers
                    .iter()
                    .filter(|(name, config)| {
                        !config.disabled && mcp_server_allowed_by_context_policy(context, name)
                    })
                    .map(|(name, config)| (name.clone(), connection_transport_fingerprint(config)))
                    .collect::<BTreeMap<_, _>>();
                let revoked = child
                    .parent_server_catalog
                    .iter()
                    .filter(|(name, previous)| current_parent.get(*name) != Some(*previous))
                    .map(|(name, _)| name.clone())
                    .collect::<Vec<_>>();
                for name in revoked {
                    child.parent_revoked_servers.insert(name.clone());
                    child.disconnect(&name);
                }
                child.parent_server_catalog = current_parent;
                let removed = child
                    .connections
                    .keys()
                    .chain(child.inherited_connections.keys())
                    .chain(child.startup_requests.keys())
                    .filter(|name| {
                        if !name.starts_with("plugin:") {
                            return false;
                        }
                        let fingerprint = child
                            .connections
                            .get(*name)
                            .map(|c| &c.fingerprint)
                            .or_else(|| {
                                child
                                    .inherited_connections
                                    .get(*name)
                                    .map(|c| &c.fingerprint)
                            });
                        !self.plugin_host_catalog.contains_key(*name)
                            || fingerprint.is_some_and(|fingerprint| {
                                self.plugin_host_catalog.get(*name) != Some(fingerprint)
                            })
                    })
                    .cloned()
                    .collect::<BTreeSet<_>>();
                for name in removed {
                    child.disconnect(&name);
                }
            }
        }
        self.diagnostics.values().cloned().collect()
    }

    pub fn connect(
        &mut self,
        context: &CliContext,
        server_name: &str,
    ) -> Result<RuntimeMcpServerDiagnostic, String> {
        self.connect_with_control(context, server_name, &McpRequestControl::default())
    }

    pub fn connect_with_control(
        &mut self,
        context: &CliContext,
        server_name: &str,
        control: &McpRequestControl,
    ) -> Result<RuntimeMcpServerDiagnostic, String> {
        control.check().map_err(|e| e.to_string())?;
        self.bind_workspace(context)
            .map_err(|error| error.to_string())?;
        self.configure_supervisor(context)?;
        if self.parent_revoked_servers.contains(server_name)
            || self.revoked_child_servers.contains(server_name)
        {
            return Err(t("cli.mcpRuntimeController.revokedByParent"));
        }
        if !mcp_server_allowed_by_context_policy(context, server_name) {
            return Err(t_with_params(
                "cli.mcpRuntimeController.blockedByCapabilityPolicy",
                &[("server", server_name)],
            ));
        }
        self.channel_runtime = Some(Arc::downgrade(&context.channel_runtime));
        if interactive_workspace_trust_missing(context) {
            self.block_untrusted_workspace(context);
            return Err(t("cli.mcpRuntimeController.workspaceTrustRequired"));
        }
        let effective_servers =
            effective_mcp_servers(context).map_err(|error| error.to_string())?;
        let config = effective_servers.get(server_name).ok_or_else(|| {
            t_with_params(
                "mcpRuntimeController.serverNotConfigured",
                &[("server_name", server_name)],
            )
        })?;
        if config.disabled {
            return Err(t_with_params(
                "mcpRuntimeController.serverDisabled",
                &[("server_name", server_name)],
            ));
        }
        let fingerprint = connection_transport_fingerprint(config);
        if self.plugin_host_policy.as_ref().is_some_and(|policy| {
            server_name.starts_with("plugin:") && policy.get(server_name) != Some(&fingerprint)
        }) {
            return Err(t("cli.mcpRuntimeController.pluginHostChanged"));
        }
        if let Some(connection) = self.inherited_connections.get(server_name) {
            if connection.fingerprint == fingerprint && connection.diagnostic.state == "connected" {
                return Ok(connection.diagnostic.clone());
            }
        }
        if let Some(connection) = self.connections.get(server_name) {
            if connection.fingerprint == fingerprint && connection.diagnostic.state == "connected" {
                return Ok(connection.diagnostic.clone());
            }
        }
        self.disconnected.remove(server_name);
        self.remove_connection(server_name);
        self.remove_inherited_connection(server_name);
        let fingerprint = connection_transport_fingerprint(config);
        let old_timeout = self.startup_policy.server_timeout;
        let old_budget = self.startup_policy.total_budget;
        if let Some(remaining) = control.remaining() {
            self.startup_policy.server_timeout = old_timeout.min(remaining);
            self.startup_policy.total_budget = old_budget.min(remaining);
        }
        self.connect_configured(
            context,
            server_name,
            config,
            fingerprint,
            control.cancellation_token(),
        );
        self.startup_policy.server_timeout = old_timeout;
        self.startup_policy.total_budget = old_budget;
        control.check().map_err(|e| e.to_string())?;
        let result = self.diagnostics.get(server_name).cloned().ok_or_else(|| {
            t_with_params(
                "mcpRuntimeController.noConnectionDiagnostics",
                &[("server_name", server_name)],
            )
        })?;
        if result.state == "connected" {
            Ok(result)
        } else {
            Err(result
                .error
                .clone()
                .unwrap_or_else(|| t_with_params("mcp.connectionFailed", &[])))
        }
    }

    /// Invalidate executable leases before replacing/removing package files.
    pub fn retire_plugin(&mut self, plugin_id: &str) {
        let prefix = format!("plugin:{plugin_id}:");
        self.plugin_host_catalog
            .retain(|name, _| !name.starts_with(&prefix));
        if let Some(policy) = &mut self.plugin_host_policy {
            policy.retain(|name, _| !name.starts_with(&prefix));
        }
        for (name, cancellation) in &self.startup_requests {
            if name.starts_with(&prefix) {
                cancellation.cancel();
            }
        }
        for owner in &self.child_owners {
            if let Some(owner) = owner.upgrade() {
                owner
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .retire_plugin(plugin_id);
            }
        }
        let names = self
            .diagnostics
            .keys()
            .chain(self.connections.keys())
            .chain(self.inherited_connections.keys())
            .chain(self.server_epochs.keys())
            .chain(self.startup_requests.keys())
            .filter(|name| name.starts_with(&prefix))
            .cloned()
            .collect::<BTreeSet<_>>();
        for name in names {
            self.configured_catalog.remove(&name);
            self.revoked_child_servers.insert(name.clone());
            *self.server_epochs.entry(name.clone()).or_default() += 1;
            self.remove_connection(&name);
            self.remove_inherited_connection(&name);
            self.disconnected.remove(&name);
            self.diagnostics.remove(&name);
        }
    }

    pub fn disconnect(&mut self, server_name: &str) -> RuntimeMcpServerDiagnostic {
        *self.server_epochs.entry(server_name.into()).or_default() += 1;
        if let Some(cancellation) = self.startup_requests.get(server_name) {
            cancellation.cancel();
        }
        self.startup_source_guards.remove(server_name);
        for owner in &self.child_owners {
            if let Some(owner) = owner.upgrade() {
                owner
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .disconnect(server_name);
            }
        }
        let transport = self
            .diagnostics
            .get(server_name)
            .map(|value| value.transport.clone())
            .unwrap_or_else(|| "unknown".to_string());
        self.remove_connection(server_name);
        self.remove_inherited_connection(server_name);
        self.disconnected.insert(server_name.to_string());
        let value = diagnostic(server_name, &transport, "disconnected", None, None);
        self.set_diagnostic(value.clone());
        value
    }

    /// Passive metadata checks only: no connect, probe, retry or tool dispatch.
    /// Invalid bindings retire the provider and cancel a pending handshake.
    pub fn revalidate_source_bindings(&mut self) -> usize {
        let invalid = self
            .connections
            .iter()
            .filter(|(_, connection)| {
                connection
                    .source_guard
                    .as_ref()
                    .is_some_and(|guard| guard.check().is_err())
            })
            .map(|(name, _)| name.clone())
            .chain(
                self.startup_source_guards
                    .iter()
                    .filter(|(_, guard)| guard.check().is_err())
                    .map(|(name, _)| name.clone()),
            )
            .collect::<BTreeSet<_>>();
        let mut count = invalid.len();
        for name in invalid {
            self.disconnect(&name);
        }
        for child in self
            .child_owners
            .iter()
            .filter_map(std::sync::Weak::upgrade)
        {
            count = count.saturating_add(
                child
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .revalidate_source_bindings(),
            );
        }
        count
    }

    /// Context-bearing management must validate ownership while holding the
    /// same controller lock as the disconnect, never before acquiring it.
    pub fn disconnect_for_context(
        &mut self,
        context: &CliContext,
        server_name: &str,
    ) -> Result<RuntimeMcpServerDiagnostic, McpError> {
        self.validate_workspace(context)?;
        Ok(self.disconnect(server_name))
    }

    pub fn diagnostics_for_context(
        &self,
        context: &CliContext,
    ) -> Result<Vec<RuntimeMcpServerDiagnostic>, McpError> {
        Ok(if self.workspace_matches(context)? {
            self.diagnostics()
        } else {
            Vec::new()
        })
    }

    /// Live initialization requests, excluding cancelled work and other workspaces.
    pub fn connecting_servers_for_context(
        &self,
        context: &CliContext,
    ) -> Result<Vec<String>, McpError> {
        if !self.workspace_matches(context)? {
            return Ok(Vec::new());
        }
        let mut names = self
            .startup_requests
            .iter()
            .filter(|(_, cancellation)| !cancellation.is_cancelled())
            .map(|(name, _)| name.clone())
            .collect::<BTreeSet<_>>();
        for owner in self
            .child_owners
            .iter()
            .filter_map(std::sync::Weak::upgrade)
        {
            names.extend(
                owner
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .connecting_servers_for_context(context)?,
            );
        }
        Ok(names.into_iter().collect())
    }

    pub fn snapshot_for_context(
        &self,
        context: &CliContext,
    ) -> Result<McpRuntimeSnapshot, McpError> {
        Ok(if self.workspace_matches(context)? {
            self.snapshot()
        } else {
            McpRuntimeSnapshot::default()
        })
    }

    fn workspace_matches(&self, context: &CliContext) -> Result<bool, McpError> {
        let identity = poem_plugins::identity::workspace_key(&context.workspace_root)
            .map_err(|reason| McpError::InvalidInput { reason })?;
        Ok(self
            .workspace_identity
            .as_ref()
            .is_none_or(|current| current == &identity))
    }

    pub fn reconnect(
        &mut self,
        context: &CliContext,
        server_name: &str,
    ) -> Result<RuntimeMcpServerDiagnostic, String> {
        self.disconnect(server_name);
        self.configure_supervisor(context)?;
        let servers = effective_mcp_servers(context).map_err(|e| e.to_string())?;
        let config = servers
            .get(server_name)
            .ok_or_else(|| t("cli.mcpRuntimeController.serverNotConfigured"))?;
        self.supervisor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reset_configured(server_name, &connection_transport_fingerprint(config))?;
        self.connect(context, server_name)
    }

    pub fn diagnostics(&self) -> Vec<RuntimeMcpServerDiagnostic> {
        let mut diagnostics = self.diagnostics.clone();
        for owner in &self.child_owners {
            if let Some(owner) = owner.upgrade() {
                for value in owner
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .diagnostics()
                {
                    if diagnostics.get(&value.name).is_none_or(|current| {
                        current.state == "on_demand"
                            && !matches!(
                                value.state.as_str(),
                                "disabled" | "disconnected" | "policy_blocked" | "on_demand"
                            )
                    }) {
                        diagnostics.insert(value.name.clone(), value);
                    }
                }
            }
        }
        for value in diagnostics.values_mut() {
            value.supervisor = self
                .supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .diagnostic(&value.name);
            if !matches!(
                value.state.as_str(),
                "disabled" | "disconnected" | "policy_blocked"
            ) {
                if let Some((state, error)) = self
                    .supervisor
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .status(&value.name)
                {
                    value.state = state.into();
                    value.error = Some(error);
                }
            }
        }
        diagnostics.into_values().collect()
    }

    fn instance_diagnostics(&self) -> Vec<McpRuntimeInstanceDiagnostic> {
        let mut instances = self
            .diagnostics
            .values()
            .map(|value| McpRuntimeInstanceDiagnostic {
                instance_id: format!("{}:{}:{}", self.owner_id, value.name, value.generation),
                owner_id: self.owner_id.clone(),
                server_name: value.name.clone(),
                state: value.state.clone(),
                generation: value.generation,
                owned: self.connections.contains_key(&value.name),
                inherited: self.inherited_connections.contains_key(&value.name),
                error: value
                    .error
                    .as_ref()
                    .map(|error| poem_mcp::redact_diagnostic(error)),
            })
            .collect::<Vec<_>>();
        for (index, failure) in self.plugin_failures.iter().enumerate() {
            instances.push(McpRuntimeInstanceDiagnostic {
                instance_id: format!(
                    "{}:{}:{}:{index}",
                    self.owner_id, failure.plugin_id, failure.stage
                ),
                owner_id: self.owner_id.clone(),
                server_name: format!("plugin:{}:{}", failure.plugin_id, failure.stage),
                state: "failed".into(),
                generation: 0,
                owned: false,
                inherited: false,
                error: Some(poem_mcp::redact_diagnostic(&failure.error)),
            });
        }
        for owner in &self.child_owners {
            if let Some(owner) = owner.upgrade() {
                instances.extend(
                    owner
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .instance_diagnostics(),
                );
            }
        }
        instances
    }

    pub fn snapshot(&self) -> McpRuntimeSnapshot {
        let mut servers = self.diagnostics();
        servers.sort_by(|a, b| a.name.cmp(&b.name));
        let connected_count = servers
            .iter()
            .filter(|server| server.state == "connected")
            .count();
        let total_count = servers.len();
        let instances = self.instance_diagnostics();
        let owned_connection_count = instances.iter().filter(|instance| instance.owned).count();
        McpRuntimeSnapshot {
            instances,
            owned_connection_count,
            plugin_failures: self.plugin_failures.clone(),
            servers,
            connected_count,
            inherited_count: self.inherited_connections.len(),
            total_count,
            tool_cache_entries: self.connection_manager.stats().cache_entries,
            cached_tool_count: self.connection_manager.stats().total_tools,
        }
    }

    pub fn oauth_started(&mut self, server_name: &str) {
        let transport = self.transport_for(server_name);
        self.remove_connection(server_name);
        self.remove_inherited_connection(server_name);
        self.oauth_states
            .insert(server_name.to_string(), "authenticating".to_string());
        self.set_diagnostic(diagnostic(
            server_name,
            &transport,
            "authenticating",
            None,
            None,
        ));
    }

    pub fn oauth_completed(
        &mut self,
        server_name: &str,
        output: &poem_tools::additional_tools::McpAuthOutput,
    ) {
        let transport = self.transport_for(server_name);
        let (oauth_state, connection_state, error) = match output.status.as_str() {
            "auth_url" if output.auth_url.is_some() => ("awaiting_user", "auth_required", None),
            "auth_url" | "authenticated" | "success" | "completed" => {
                ("reconnect_pending", "reconnect_pending", None)
            }
            "unsupported" => (
                "unsupported",
                "auth_unsupported",
                Some(output.message.clone()),
            ),
            "error" => ("failed", "auth_failed", Some(output.message.clone())),
            other => (
                "failed",
                "auth_failed",
                Some(t_with_params(
                    "mcp.unknownOAuthStatus",
                    &[("state", other), ("message", output.message.as_str())],
                )),
            ),
        };
        self.oauth_states
            .insert(server_name.to_string(), oauth_state.to_string());
        self.set_diagnostic(diagnostic(
            server_name,
            &transport,
            connection_state,
            None,
            error,
        ));
    }

    pub fn oauth_failed(&mut self, server_name: &str, error: &McpError) {
        let transport = self.transport_for(server_name);
        self.oauth_states
            .insert(server_name.to_string(), "failed".to_string());
        self.set_diagnostic(diagnostic(
            server_name,
            &transport,
            "auth_failed",
            None,
            Some(error.to_string()),
        ));
    }

    /// 同步配置并返回查询可复用的已连接 provider 租约。
    pub fn provider_leases(
        &mut self,
        context: &CliContext,
    ) -> BTreeMap<String, Arc<dyn McpProvider>> {
        if self.workspace_binding.is_some() && self.validate_workspace(context).is_err() {
            return BTreeMap::new();
        }
        // Inherited leases belong to the parent GUI/runtime controller. Do not
        // probe them here: health_check is an active request and can transiently
        // fail while a stdio server is busy, which used to disconnect every
        // subsequent turn of an otherwise healthy conversation. A real tool
        // call/transport failure invalidates the lease through the normal
        // provider error path and reconnect logic.
        if !context.mcp_inspection_only {
            self.sync(context);
        }
        self.active_provider_leases()
    }

    /// 返回当前已建立连接的 lease，不触发新的 MCP connection。
    pub fn active_provider_leases(&self) -> BTreeMap<String, Arc<dyn McpProvider>> {
        let mut leases = BTreeMap::new();
        for (name, connection) in &self.connections {
            let Some(active_generation) = self.generations.get(name).cloned() else {
                tracing::error!(
                    server = %name,
                    "{}", t("cli.log.mcpNoGeneration")
                );
                continue;
            };
            let provider: Arc<dyn McpProvider> = Arc::new(SharedMcpProvider {
                owner_id: self.owner_id.clone(),
                source_guard: connection.source_guard.clone(),
                server_name: name.clone(),
                fingerprint: connection.fingerprint.clone(),
                provider: connection.provider.clone(),
                expected_generation: connection.generation,
                active_generation,
                tool_cache: Arc::downgrade(&self.connection_manager),
                supervisor: self.supervisor.clone(),
            });
            leases.insert(name.clone(), provider);
        }
        for (name, connection) in &self.inherited_connections {
            leases.insert(name.clone(), connection.provider.clone());
        }
        leases
    }

    /// Relay one local permission prompt to every currently authorized Channel server.
    ///
    /// The local TUI dialog remains authoritative and active. Failed remote sends are
    /// reported individually and never weaken the local permission boundary.
    pub fn send_channel_permission_request(
        &self,
        request_id: &str,
        tool_name: &str,
        description: &str,
        input_preview: &str,
    ) -> Vec<(String, Result<(), String>)> {
        let Some(runtime) = self
            .channel_runtime
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
        else {
            return Vec::new();
        };
        let providers = self.active_provider_leases();
        runtime
            .registered_permission_servers()
            .into_iter()
            .filter_map(|server| {
                let provider = providers.get(&server)?;
                let params = serde_json::json!({
                    "request_id": request_id,
                    "tool_name": tool_name,
                    "description": description,
                    "input_preview": input_preview,
                });
                Some((
                    server,
                    provider
                        .send_notification(poem_mcp::CHANNEL_PERMISSION_REQUEST_METHOD, params)
                        .map_err(|error| error.to_string()),
                ))
            })
            .collect()
    }

    /// 将父上下文已连接的 provider 作为只读 inherited lease 注入当前 controller。
    pub fn inherit_provider_leases(
        &mut self,
        context: &CliContext,
        leases: BTreeMap<String, Arc<dyn McpProvider>>,
        diagnostics: BTreeMap<String, RuntimeMcpServerDiagnostic>,
    ) {
        self.channel_runtime = Some(Arc::downgrade(&context.channel_runtime));
        let effective_servers = effective_mcp_servers(context)
            .unwrap_or_else(|_| crate::runtime::effective_mcp_servers_for_runtime(context));
        for (name, provider) in leases {
            let Some(config) = effective_servers.get(&name) else {
                continue;
            };
            if config.disabled {
                continue;
            }
            let transport = config.transport.as_deref().unwrap_or("stdio");
            let value = diagnostics
                .get(&name)
                .cloned()
                .unwrap_or_else(|| diagnostic(&name, transport, "connected", None, None));
            self.inherited_connections.insert(
                name,
                InheritedMcpConnection {
                    fingerprint: connection_transport_fingerprint(config),
                    provider,
                    diagnostic: value,
                },
            );
        }
        self.sync_channel_registrations(context);
    }

    fn connect_configured(
        &mut self,
        context: &CliContext,
        name: &str,
        config: &poem_config::McpServerConfig,
        fingerprint: String,
        cancellation: McpCancellationToken,
    ) {
        match pending_connection(
            context,
            name,
            config,
            fingerprint,
            self.startup_policy.server_timeout,
        ) {
            Ok(pending) => {
                self.connect_pending(context, vec![pending], cancellation);
                self.sync_channel_registrations(context);
            }
            Err(value) => self.set_diagnostic(value),
        }
    }

    fn connect_pending(
        &mut self,
        context: &CliContext,
        mut pending: Vec<PendingMcpConnection>,
        startup_cancellation: McpCancellationToken,
    ) {
        pending.retain(|connection| {
            let allowed = self
                .supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .check(&connection.name, &connection.fingerprint);
            if let Err(error) = allowed {
                let state = self
                    .supervisor
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .status(&connection.name)
                    .map(|s| s.0)
                    .unwrap_or("retry_backoff");
                self.set_diagnostic(diagnostic(
                    &connection.name,
                    &connection.transport,
                    state,
                    None,
                    Some(error),
                ));
                false
            } else {
                true
            }
        });
        if pending.is_empty() {
            return;
        }
        for connection in &mut pending {
            connection.supervisor_epoch = self
                .supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .attempt_epoch(&connection.name, &connection.fingerprint);
            let manager = Arc::downgrade(&self.connection_manager);
            let server_name = connection.name.clone();
            let source_guard = connection.source_guard.clone();
            connection.provider.set_metadata_change_observer(
                poem_mcp::McpMetadataChangeObserver::new(move |kind| {
                    if source_guard
                        .as_ref()
                        .is_some_and(|guard| guard.check().is_err())
                    {
                        return;
                    }
                    if let Some(manager) = manager.upgrade() {
                        manager.invalidate_metadata(&server_name, kind);
                    }
                }),
            );
            let channel_runtime = Arc::clone(&context.channel_runtime);
            let server_name = connection.name.clone();
            let source_guard = connection.source_guard.clone();
            connection.provider.set_notification_observer(
                poem_mcp::McpNotificationObserver::new(move |method, params| {
                    if source_guard.as_ref().is_some_and(|guard|guard.check().is_err()){return;}
                    if let Err(error) =
                        channel_runtime.handle_notification(&server_name, &method, params)
                    {
                        tracing::warn!(server = %server_name, method = %method, %error, "{}", t("cli.log.mcpChannelNotificationRejected"));
                    }
                }),
            );
        }
        let concurrency = self.startup_policy.max_concurrency.max(1).min(32);
        let budget = self.startup_policy.total_budget;
        let started = std::time::Instant::now();
        let budget_exceeded = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watchdog_budget_exceeded = budget_exceeded.clone();
        let watchdog_cancellation = startup_cancellation.clone();
        let (watchdog_done_tx, watchdog_done_rx) = std::sync::mpsc::channel();
        let watchdog = std::thread::spawn(move || {
            if watchdog_done_rx.recv_timeout(budget).is_err() {
                watchdog_budget_exceeded.store(true, Ordering::Release);
                watchdog_cancellation.cancel();
            }
        });
        while !pending.is_empty() {
            if started.elapsed() >= budget {
                for pending in pending.drain(..) {
                    self.set_diagnostic(diagnostic(
                        &pending.name,
                        &pending.transport,
                        "startup_timed_out",
                        None,
                        Some(t_with_params(
                            "cli.mcpRuntimeController.startupBudgetExceeded",
                            &[("ms", budget.as_millis().to_string().as_str())],
                        )),
                    ));
                }
                break;
            }
            if startup_cancellation.is_cancelled() {
                for pending in pending.drain(..) {
                    self.set_diagnostic(diagnostic(
                        &pending.name,
                        &pending.transport,
                        "startup_cancelled",
                        None,
                        Some(McpError::Cancelled.to_string()),
                    ));
                }
                break;
            }
            let remaining_budget = budget.saturating_sub(started.elapsed());
            let request_timeout = self.startup_policy.server_timeout.min(remaining_budget);
            let batch_len = concurrency.min(pending.len());
            let batch = pending.drain(..batch_len).collect::<Vec<_>>();
            let async_runtime = self.async_runtime.clone();
            enum ConnectionWorkerResult {
                Completed(PendingMcpConnection, Result<(), McpError>),
                Panicked { name: String, transport: String },
            }
            let results = std::thread::scope(|scope| {
                let handles = batch
                    .into_iter()
                    .map(|mut pending| {
                        let server_name = pending.name.clone();
                        let transport = pending.transport.clone();
                        let join_server_name = server_name.clone();
                        let join_transport = transport.clone();
                        let control = McpRequestControl::with_timeout(
                            startup_cancellation.clone(),
                            request_timeout,
                        );
                        let async_runtime = async_runtime.clone();
                        let handle = scope.spawn(move || {
                            let result =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                                    if pending.source_guard.as_ref().is_some_and(|guard|guard.check().is_err()){return (pending,Err(McpError::InvalidInput{reason:t("cli.mcpRuntimeController.pluginSourceChangedBeforeStartup")}));}
                                    let (provider, result) = match pending.provider {
                                        PendingMcpProvider::Real(mut provider) => {
                                            if pending.transport == "sse" {
                                                let (provider, result) =
                                                    async_runtime.connect_sse(provider, control);
                                                (PendingMcpProvider::Real(provider), result)
                                            } else {
                                                let result =
                                                    provider.connect_with_control(&control);
                                                (PendingMcpProvider::Real(provider), result)
                                            }
                                        }
                                        #[cfg(test)]
                                        PendingMcpProvider::Injected {
                                            provider,
                                            startup_delay,
                                        } => {
                                            let started = std::time::Instant::now();
                                            let result = loop {
                                                if let Err(error) = control.check() {
                                                    break Err(error);
                                                }
                                                if started.elapsed() >= startup_delay {
                                                    break Ok(());
                                                }
                                                std::thread::sleep(
                                                    std::time::Duration::from_millis(2),
                                                );
                                            };
                                            (
                                                PendingMcpProvider::Injected {
                                                    provider,
                                                    startup_delay,
                                                },
                                                result,
                                            )
                                        }
                                    };
                                    pending.provider = provider;
                                    (pending, result)
                                }));
                            match result {
                                Ok((pending, result)) => {
                                    ConnectionWorkerResult::Completed(pending, result)
                                }
                                Err(_) => ConnectionWorkerResult::Panicked {
                                    name: server_name,
                                    transport,
                                },
                            }
                        });
                        (join_server_name, join_transport, handle)
                    })
                    .collect::<Vec<_>>();
                handles
                    .into_iter()
                    .map(|(name, transport, handle)| match handle.join() {
                        Ok(result) => result,
                        Err(_) => ConnectionWorkerResult::Panicked { name, transport },
                    })
                    .collect::<Vec<_>>()
            });
            for worker_result in results {
                let (pending, result) = match worker_result {
                    ConnectionWorkerResult::Completed(pending, result) => (pending, result),
                    ConnectionWorkerResult::Panicked { name, transport } => {
                        self.set_diagnostic(diagnostic(
                            &name,
                            &transport,
                            "failed",
                            None,
                            Some(t("cli.mcpRuntimeController.startupWorkerPanicked")),
                        ));
                        continue;
                    }
                };
                let result = if result == Err(McpError::Cancelled)
                    && budget_exceeded.load(Ordering::Acquire)
                {
                    Err(McpError::TimedOut)
                } else {
                    result
                };
                self.apply_connection_result(pending, result);
            }
        }
        let _ = watchdog_done_tx.send(());
        let _ = watchdog.join();
    }

    fn apply_connection_result(
        &mut self,
        pending: PendingMcpConnection,
        result: Result<(), McpError>,
    ) {
        let PendingMcpConnection {
            source_guard,
            supervisor_epoch,
            name,
            transport,
            fingerprint,
            mut cache_scope,
            provider,
        } = pending;
        if result.is_ok()
            && source_guard
                .as_ref()
                .is_some_and(|guard| guard.check().is_err())
        {
            let _ = provider.connected_provider().shutdown();
            self.set_diagnostic(diagnostic(
                &name,
                &transport,
                "source_blocked",
                None,
                Some(t(
                    "cli.mcpRuntimeController.pluginSourceChangedDuringStartup",
                )),
            ));
            return;
        }
        match result {
            Ok(()) => {
                if self.defer_channel_registration {
                    self.eligible_host_failures
                        .insert(name.clone(), supervisor_epoch.clone());
                } else {
                    self.supervisor
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .succeeded_at(&name, &fingerprint, &supervisor_epoch);
                }
                let generation = self.bump_generation(&name);
                cache_scope.generation = generation;
                let oauth_state = if self.oauth_states.get(&name).is_some_and(|state| {
                    matches!(
                        state.as_str(),
                        "authenticating" | "awaiting_user" | "reconnect_pending" | "required"
                    )
                }) {
                    "authenticated"
                } else {
                    "not_required"
                };
                self.oauth_states
                    .insert(name.clone(), oauth_state.to_string());
                let provider = provider.connected_provider();
                let mut value = diagnostic(
                    &name,
                    &transport,
                    "connected",
                    Some(provider.as_ref()),
                    None,
                );
                value.generation = generation;
                value.oauth_state = oauth_state.to_string();
                let raw_provider: Arc<dyn McpProvider> = Arc::new(SharedMcpProvider {
                    owner_id: self.owner_id.clone(),
                    source_guard: source_guard.clone(),
                    server_name: name.clone(),
                    fingerprint: fingerprint.clone(),
                    provider: Arc::clone(&provider),
                    expected_generation: generation,
                    active_generation: self.generation_handle(&name),
                    tool_cache: std::sync::Weak::new(),
                    supervisor: self.supervisor.clone(),
                });
                self.connection_manager.add_provider_with_scope(
                    name.clone(),
                    raw_provider,
                    cache_scope,
                );
                self.connection_manager.mark_connected(
                    &name,
                    value.tool_count,
                    value.resource_count,
                );
                self.connections.insert(
                    name,
                    ManagedMcpConnection {
                        source_guard,
                        fingerprint,
                        generation,
                        provider,
                        diagnostic: value.clone(),
                    },
                );
                self.set_diagnostic(value);
            }
            Err(error) => {
                // Only transport/protocol/host faults consume the supervisor budget.
                // InvalidInput includes configuration and authorization rejection and must not.
                let eligible = matches!(
                    &error,
                    McpError::Io { .. }
                        | McpError::NotConnected
                        | McpError::TimedOut
                        | McpError::Parse { .. }
                        | McpError::OutcomeUnknown { .. }
                );
                if eligible {
                    if self.defer_channel_registration {
                        self.eligible_host_failures
                            .insert(name.clone(), supervisor_epoch.clone());
                    } else {
                        self.supervisor
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .failed_at(&name, &fingerprint, &supervisor_epoch);
                    }
                }
                let awaiting_user = self
                    .oauth_states
                    .get(&name)
                    .is_some_and(|state| state == "awaiting_user" || state == "reconnect_pending");
                let auth_error = matches!(
                    error,
                    McpError::Unauthorized | McpError::SessionExpired { .. }
                );
                if matches!(error, McpError::Unauthorized) {
                    self.unauthorized_startups.insert(name.clone());
                }
                if auth_error {
                    self.oauth_states.insert(
                        name.clone(),
                        if awaiting_user {
                            "awaiting_user"
                        } else {
                            "required"
                        }
                        .to_string(),
                    );
                }
                self.set_diagnostic(diagnostic(
                    &name,
                    &transport,
                    if auth_error {
                        "auth_required"
                    } else if error == McpError::TimedOut {
                        "startup_timed_out"
                    } else if error == McpError::Cancelled {
                        "startup_cancelled"
                    } else {
                        "failed"
                    },
                    None,
                    Some(error.to_string()),
                ));
            }
        }
    }

    #[cfg(test)]
    fn install_test_provider(
        &mut self,
        context: &CliContext,
        name: &str,
        transport: &str,
        provider: Arc<dyn McpProvider>,
    ) {
        self.remove_connection(name);
        let fingerprint = context
            .runtime_config
            .project
            .mcp_servers
            .get(name)
            .map(connection_transport_fingerprint)
            .unwrap_or_else(|| format!("test:{name}:{transport}"));
        let generation = self.bump_generation(name);
        let mut value = diagnostic(name, transport, "connected", Some(provider.as_ref()), None);
        value.generation = generation;
        value.oauth_state = "not_required".to_string();
        self.connection_manager.add_provider_with_scope(
            name.to_string(),
            Arc::clone(&provider),
            mcp_cache_scope(context, &fingerprint, generation),
        );
        self.connection_manager
            .mark_connected(name, value.tool_count, value.resource_count);
        self.connections.insert(
            name.to_string(),
            ManagedMcpConnection {
                source_guard: None,
                fingerprint,
                generation,
                provider,
                diagnostic: value.clone(),
            },
        );
        self.set_diagnostic(value);
    }
    fn remove_connection(&mut self, server_name: &str) {
        self.bump_generation(server_name);
        self.connection_manager.remove_provider(server_name);
        if let Some(runtime) = self
            .channel_runtime
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
        {
            runtime.unregister_server(server_name);
        }
        if let Some(connection) = self.connections.remove(server_name) {
            let _ = connection.provider.shutdown();
        }
    }

    fn remove_inherited_connection(&mut self, server_name: &str) {
        self.inherited_connections.remove(server_name);
        if let Some(runtime) = self
            .channel_runtime
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
        {
            runtime.unregister_server(server_name);
        }
    }

    fn block_untrusted_workspace(
        &mut self,
        context: &CliContext,
    ) -> Vec<RuntimeMcpServerDiagnostic> {
        let owned = self.connections.keys().cloned().collect::<Vec<_>>();
        for name in owned {
            self.remove_connection(&name);
        }
        self.inherited_connections.clear();
        context.channel_runtime.retain_registered_servers(&[]);
        self.diagnostics.clear();
        for (name, config) in &context.runtime_config.project.mcp_servers {
            let transport = config.transport.as_deref().unwrap_or("stdio");
            let (state, error) = if config.disabled {
                ("disabled", None)
            } else {
                (
                    "workspace_untrusted",
                    Some(t("cli.mcpRuntimeController.workspaceTrustRequiredThis")),
                )
            };
            self.set_diagnostic(diagnostic(name, transport, state, None, error));
        }
        self.diagnostics.values().cloned().collect()
    }

    fn sync_channel_registrations(&self, context: &CliContext) {
        if self.defer_channel_registration {
            return;
        }
        let gate_context = channel_gate_context(context);
        let mut registered = Vec::new();
        for (server_name, provider) in self
            .connections
            .iter()
            .map(|(name, connection)| (name, &connection.provider))
            .chain(
                self.inherited_connections
                    .iter()
                    .map(|(name, connection)| (name, &connection.provider)),
            )
        {
            let mut capabilities = std::collections::HashMap::new();
            for capability in ["poem/channel", "poem/channel/permission"] {
                if let Some(value) = provider.experimental_capability(capability) {
                    capabilities.insert(capability.to_string(), value);
                }
            }
            let plugin_source = plugin_source_from_runtime_server_name(server_name);
            match poem_mcp::gate_channel_server(
                server_name,
                &capabilities,
                plugin_source,
                &gate_context,
            ) {
                poem_mcp::ChannelGateResult::Register => {
                    context.channel_runtime.register_server(
                        server_name.clone(),
                        capabilities.contains_key("poem/channel/permission"),
                    );
                    registered.push(server_name.clone());
                }
                poem_mcp::ChannelGateResult::Skip { kind, reason } => {
                    context.channel_runtime.unregister_server(server_name);
                    if !matches!(
                        kind,
                        poem_mcp::ChannelGateSkipKind::Capability
                            | poem_mcp::ChannelGateSkipKind::Session
                    ) {
                        tracing::warn!(server = %server_name, ?kind, %reason, "{}", t("cli.log.mcpChannelRegistrationBlocked"));
                    }
                }
            }
        }
        context
            .channel_runtime
            .retain_registered_servers(&registered);
    }

    fn generation_handle(&mut self, server_name: &str) -> Arc<AtomicU64> {
        self.generations
            .entry(server_name.to_string())
            .or_insert_with(|| Arc::new(AtomicU64::new(0)))
            .clone()
    }

    fn bump_generation(&mut self, server_name: &str) -> u64 {
        self.generation_handle(server_name)
            .fetch_add(1, Ordering::AcqRel)
            .saturating_add(1)
    }

    fn transport_for(&self, server_name: &str) -> String {
        self.diagnostics
            .get(server_name)
            .map(|diagnostic| diagnostic.transport.clone())
            .unwrap_or_else(|| "unknown".to_string())
    }

    fn set_diagnostic(&mut self, mut value: RuntimeMcpServerDiagnostic) {
        value.generation = self
            .generations
            .get(&value.name)
            .map(|generation| generation.load(Ordering::Acquire))
            .unwrap_or(0);
        value.oauth_state = self
            .oauth_states
            .get(&value.name)
            .cloned()
            .unwrap_or_else(|| "not_started".to_string());
        self.diagnostics.insert(value.name.clone(), value);
    }
}

fn interactive_workspace_trust_missing(context: &CliContext) -> bool {
    context.interactive
        && !context
            .config
            .get(crate::workspace_trust::SESSION_WORKSPACE_TRUST_KEY)
            .is_some_and(|value| value == "true")
}

fn plugin_source_from_runtime_server_name(server_name: &str) -> Option<&str> {
    server_name.strip_prefix("plugin:")?.split(':').next()
}

fn channel_gate_context(context: &CliContext) -> poem_mcp::ChannelGateContext {
    use crate::oauth::TokenStorage;

    let subscription = context
        .config
        .get("oauthAccount.billingType")
        .or_else(|| context.config.get("subscriptionType"))
        .map(|value| value.to_ascii_lowercase())
        .map(|value| match value.as_str() {
            "team" => poem_mcp::SubscriptionType::Team,
            "enterprise" => poem_mcp::SubscriptionType::Enterprise,
            _ => poem_mcp::SubscriptionType::Individual,
        })
        .unwrap_or(poem_mcp::SubscriptionType::Individual);
    let channel_requested = !context.channel_entries.is_empty();
    let has_oauth_token = channel_requested
        && (context
            .config
            .get("channelOAuthAuthenticated")
            .is_some_and(|value| value == "true")
            || std::env::var("POEM_CODE_OAUTH_TOKEN").is_ok_and(|value| !value.trim().is_empty())
            || crate::oauth::KeychainTokenStorage::with_fallback()
                .load()
                .ok()
                .flatten()
                .is_some_and(|token| !token.access_token.trim().is_empty() && !token.is_expired()));
    let org_allowlist = context
        .runtime_config
        .project
        .allowed_channel_plugins
        .as_ref()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| poem_mcp::ChannelAllowlistEntry {
                    marketplace: entry.marketplace.clone(),
                    plugin: entry.plugin.clone(),
                })
                .collect()
        });
    poem_mcp::ChannelGateContext {
        channels_enabled: channel_requested,
        has_oauth_token,
        subscription,
        policy_channels_enabled: context.runtime_config.project.channels_enabled,
        org_allowlist,
        session_channels: context.channel_entries.clone(),
        // TS 清单由远程管理。在 Rust 获得签名清单来源前，已批准的生产条目在此安全失败。
        ledger_allowlist: Vec::new(),
    }
}

fn effective_mcp_servers(
    context: &CliContext,
) -> Result<BTreeMap<String, poem_config::McpServerConfig>, crate::CliError> {
    // Keep the controller on the same discovery path as the GUI and the
    // capability snapshot, including servers contributed by installed plugins.
    let mut servers = crate::runtime::effective_mcp_servers_for_runtime(context);
    servers.extend(crate::runtime::plugin_mcp_servers_for_runtime(context)?);
    Ok(servers)
}

fn pending_connection(
    context: &CliContext,
    name: &str,
    config: &poem_config::McpServerConfig,
    fingerprint: String,
    _server_timeout: std::time::Duration,
) -> Result<PendingMcpConnection, RuntimeMcpServerDiagnostic> {
    let transport = config.transport.as_deref().unwrap_or("stdio").to_string();
    let source_guard = source_guard::capture_connection(context, name)
        .map_err(|reason| diagnostic(name, &transport, "source_blocked", None, Some(reason)))?;
    #[cfg(test)]
    if let Some(injected) = config
        .url
        .as_deref()
        .and_then(test_startup_injection_for_url)
    {
        return Ok(PendingMcpConnection {
            source_guard,
            supervisor_epoch: String::new(),
            name: name.to_string(),
            transport,
            cache_scope: mcp_cache_scope(context, &fingerprint, 0),
            fingerprint,
            provider: PendingMcpProvider::Injected {
                provider: injected.provider,
                startup_delay: injected.startup_delay,
            },
        });
    }
    let provider = configured_mcp_provider_for_context(context, name, config).ok_or_else(|| {
        diagnostic(
            name,
            &transport,
            "failed",
            None,
            Some(t_with_params("runtime.mcpConfigMissingTransport", &[])),
        )
    })?;
    Ok(PendingMcpConnection {
        source_guard,
        supervisor_epoch: String::new(),
        name: name.to_string(),
        transport,
        cache_scope: mcp_cache_scope(context, &fingerprint, 0),
        fingerprint,
        provider: PendingMcpProvider::Real(provider),
    })
}

fn startup_concurrency() -> usize {
    std::env::var("POEM_MCP_STARTUP_CONCURRENCY")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(4)
        .min(32)
}

fn startup_server_timeout() -> std::time::Duration {
    // Desktop-backed MCP servers (KiCad IPC and SolidWorks COM) may need
    // several seconds to launch and register their automation endpoint on a
    // cold start. Ten seconds caused the transport to be discarded while the
    // application was still becoming ready. Keep the environment override,
    // but use a default that covers a normal first launch.
    startup_duration_from_env("POEM_MCP_SERVER_STARTUP_TIMEOUT_MS", 45_000)
}

fn startup_total_budget() -> std::time::Duration {
    startup_duration_from_env("POEM_MCP_STARTUP_BUDGET_MS", 90_000)
}

fn startup_duration_from_env(name: &str, default_ms: u64) -> std::time::Duration {
    std::time::Duration::from_millis(
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(default_ms),
    )
}
#[cfg(test)]
pub(crate) fn connection_fingerprint(
    context: &CliContext,
    config: &poem_config::McpServerConfig,
) -> String {
    let material = serde_json::to_string(&(
        config,
        context.runtime_config.project.sandbox.as_ref(),
        context.workspace_root.to_string_lossy().as_ref(),
        &context.runtime_config.project.permissions,
        format!("{:?}", context.capability_policy),
    ))
    .unwrap_or_else(|_| format!("{config:?}:{}", context.workspace_root.display()));
    stable_scope_digest(&material)
}

/// Fingerprint of the physical MCP connection. Capability and permission
/// scopes are intentionally excluded because child agents may only narrow
/// access while safely reusing the parent's already authenticated connection.
pub(crate) fn connection_transport_fingerprint(config: &poem_config::McpServerConfig) -> String {
    // A provider is a process-level transport resource. Workspace, sandbox,
    // model and session state are request/cache scope and must not invalidate
    // an already running stdio child between chat turns.
    let material = serde_json::to_string(config).unwrap_or_else(|_| format!("{config:?}"));
    stable_scope_digest(&material)
}

fn mcp_cache_scope(context: &CliContext, fingerprint: &str, generation: u64) -> McpCacheScope {
    let mut sessions = context.sessions.clone();
    sessions.sort();
    let permission_material = serde_json::to_string(&(
        &context.runtime_config.project.permissions,
        format!("{:?}", context.capability_policy),
        context.agent_worker_name.as_deref(),
    ))
    .unwrap_or_default();
    McpCacheScope {
        workspace: stable_scope_digest(context.workspace_root.to_string_lossy().as_ref()),
        session: stable_scope_digest(&sessions.join("\n")),
        permission_scope: stable_scope_digest(&permission_material),
        fingerprint: fingerprint.to_string(),
        generation,
        schema_version: poem_mcp::MCP_METADATA_SCHEMA_VERSION,
    }
}

fn stable_scope_digest(value: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(value.as_bytes());
    format!("{digest:x}")
}

fn diagnostic(
    name: &str,
    transport: &str,
    state: &str,
    provider: Option<&dyn McpProvider>,
    error: Option<String>,
) -> RuntimeMcpServerDiagnostic {
    RuntimeMcpServerDiagnostic {
        supervisor: None,
        name: name.to_string(),
        transport: transport.to_string(),
        state: state.to_string(),
        tool_count: provider
            .and_then(|provider| provider.list_tools_metadata().ok())
            .map(|items| items.len())
            .unwrap_or(0),
        resource_count: provider
            .and_then(|provider| provider.list_resources().ok())
            .map(|items| items.len())
            .unwrap_or(0),
        prompt_count: provider
            .and_then(|provider| provider.list_prompts_metadata().ok())
            .map(|items| items.len())
            .unwrap_or(0),
        generation: 0,
        oauth_state: "not_started".to_string(),
        error,
    }
}

impl Drop for McpRuntimeController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    struct SourceLeaseProbe {
        policy: std::path::PathBuf,
        calls: std::sync::atomic::AtomicUsize,
        revoke: bool,
        generation: Arc<AtomicU64>,
        change_generation: bool,
    }
    impl McpProvider for SourceLeaseProbe {
        fn call_tool(&self, _: &str, _: &str) -> Result<String, McpError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            if self.revoke {
                let mut snapshot = poem_plugins::source_policy::snapshot(&self.policy).unwrap();
                snapshot.policy.revoked_packages.insert("b".repeat(64));
                poem_plugins::source_policy::save(
                    &self.policy,
                    &snapshot.revision,
                    &snapshot.policy,
                )
                .unwrap();
            }
            if self.change_generation {
                self.generation.store(2, Ordering::Release);
            }
            Ok("private result".into())
        }
        fn read_resource(&self, _: &str) -> Result<String, McpError> {
            Ok("private resource".into())
        }
        fn get_prompt(&self, _: &str) -> Result<String, McpError> {
            Ok("private prompt".into())
        }
        fn server_instructions(&self) -> Option<String> {
            Some("private instructions".into())
        }
    }
    fn source_lease_fixture(
        revoke: bool,
        change_generation: bool,
    ) -> (tempfile::TempDir, SharedMcpProvider, Arc<SourceLeaseProbe>) {
        let root = tempfile::tempdir().unwrap();
        let receipt = poem_plugins::install_receipt::Receipt {
            version: 1,
            plugin_id: "probe".into(),
            plugin_version: "1.0.0".into(),
            content_sha256: "a".repeat(64),
            source: poem_plugins::install_receipt::Source::LocalArchive {
                archive_sha256: "b".repeat(64),
            },
        };
        std::fs::write(
            root.path().join(poem_plugins::install_receipt::FILE_NAME),
            serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
        let policy = root.path().join("policy.json");
        let generation = Arc::new(AtomicU64::new(1));
        let provider = Arc::new(SourceLeaseProbe {
            policy: policy.clone(),
            calls: std::sync::atomic::AtomicUsize::new(0),
            revoke,
            generation: generation.clone(),
            change_generation,
        });
        let guard = source_guard::fixture(root.path().into(), receipt, policy);
        let lease = SharedMcpProvider {
            owner_id: "source-fixture".into(),
            source_guard: Some(guard),
            server_name: "probe".into(),
            fingerprint: "probe".into(),
            provider: provider.clone(),
            expected_generation: 1,
            active_generation: generation,
            tool_cache: std::sync::Weak::new(),
            supervisor: Arc::new(Mutex::new(Default::default())),
        };
        (root, lease, provider)
    }
    #[test]
    fn shared_prompt_results_validate_custom_providers_without_losing_extensions() {
        struct PromptProbe(serde_json::Value);
        impl McpProvider for PromptProbe {
            fn call_tool(&self, _: &str, _: &str) -> Result<String, McpError> {
                Err(McpError::NotConnected)
            }
            fn read_resource(&self, _: &str) -> Result<String, McpError> {
                Err(McpError::NotConnected)
            }
            fn get_prompt(&self, _: &str) -> Result<String, McpError> {
                Err(McpError::NotConnected)
            }
            fn get_prompt_result_with_control(
                &self,
                _: &str,
                _: &std::collections::HashMap<String, String>,
                control: &McpRequestControl,
            ) -> Result<serde_json::Value, McpError> {
                control.check()?;
                Ok(self.0.clone())
            }
        }
        let (_root, mut lease, _provider) = source_lease_fixture(false, false);
        let valid = serde_json::json!({"messages":[{"role":"assistant","content":{"type":"vendor-extension","payload":{"keep":true}}}],"_meta":{"cursor":"next"}});
        lease.provider = Arc::new(PromptProbe(valid.clone()));
        assert_eq!(
            lease
                .get_prompt_result_with_control("review", &Default::default(), &Default::default())
                .unwrap(),
            valid
        );
        lease.provider = Arc::new(PromptProbe(
            serde_json::json!({"messages":[{"role":"system","content":{"type":"text","text":"invalid"}}]}),
        ));
        assert!(matches!(
            lease.get_prompt_result_with_control(
                "review",
                &Default::default(),
                &Default::default()
            ),
            Err(McpError::Parse { .. })
        ));
    }
    #[test]
    fn source_lease_revocation_blocks_calls_and_cached_metadata() {
        let (_root, lease, provider) = source_lease_fixture(false, false);
        let mut state = poem_plugins::source_policy::snapshot(&provider.policy).unwrap();
        state.policy.revoked_packages.insert("b".repeat(64));
        poem_plugins::source_policy::save(&provider.policy, &state.revision, &state.policy)
            .unwrap();
        assert!(lease.call_tool("echo", "{}").is_err());
        assert_eq!(provider.calls.load(Ordering::Relaxed), 0);
        assert!(lease.cached(|| Ok("cached private value")).is_err());
        assert!(lease.server_instructions().is_none());
        assert!(lease.list_tools_metadata().is_err());
        assert!(lease.shutdown().is_ok());
    }
    #[test]
    fn source_lease_revocation_during_dispatch_returns_unknown_without_fault_charge() {
        let (_root, lease, provider) = source_lease_fixture(true, false);
        assert!(matches!(
            lease.call_tool("echo", "{}"),
            Err(McpError::OutcomeUnknown { .. })
        ));
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
        assert!(
            lease
                .supervisor
                .lock()
                .unwrap()
                .diagnostic("probe")
                .is_none()
        );
        assert!(lease.call_tool("echo", "{}").is_err());
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
    }
    #[test]
    fn source_lease_generation_change_during_dispatch_drops_the_result() {
        let (_root, lease, _provider) = source_lease_fixture(false, true);
        assert!(matches!(
            lease.call_tool("echo", "{}"),
            Err(McpError::OutcomeUnknown { .. })
        ));
    }
    #[test]
    fn source_lease_explicit_retry_creates_a_new_generation() {
        let (provider, stopped) = InjectedLifecycleProvider::new("echo");
        let mut context = context_with_server(
            "source-retry",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    provider,
                    std::time::Duration::ZERO,
                )),
                ..Default::default()
            },
        );
        let root = tempfile::tempdir().unwrap();
        context.workspace_root = root.path().into();
        context.config.insert(
            "plugins.dir".into(),
            root.path().join("plugins").display().to_string(),
        );
        let old = McpRuntimeController::connect_shared_provider(
            &context.mcp_runtime,
            &context,
            "source-retry",
            &McpRequestControl::default(),
        )
        .unwrap();
        let generation = old.connection_identity().unwrap().generation;
        let new = McpRuntimeController::retry_shared_provider(
            &context.mcp_runtime,
            &context,
            "source-retry",
            &McpRequestControl::default(),
        )
        .unwrap();
        assert!(stopped.load(Ordering::Acquire));
        assert!(new.connection_identity().unwrap().generation > generation);
        assert!(old.list_tools_metadata().is_err());
    }

    #[test]
    fn startup_authorization_gate_stays_unauthorized_not_invalid_input() {
        assert!(matches!(
            startup_failure_error("auth".into(), true),
            McpError::Unauthorized
        ));
        match startup_failure_error("bad config".into(), false) {
            McpError::InvalidInput { reason } => assert_eq!(reason, "bad config"),
            other => panic!("expected InvalidInput, got {other:?}"),
        }
    }

    use super::*;
    use std::thread;

    #[test]
    fn live_settings_revoke_connected_non_plugin_mcp_without_controller_sync() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        let (provider, _) = InjectedLifecycleProvider::new("echo");
        let config = poem_config::McpServerConfig {
            transport: Some("http".into()),
            url: Some(register_test_startup_injection(
                provider,
                std::time::Duration::ZERO,
            )),
            ..Default::default()
        };
        let initial = serde_json::json!({"mcpServers":{"settings-lease":config}});
        std::fs::write(&path, serde_json::to_vec(&initial).unwrap()).unwrap();
        let mut context = context_with_server("settings-lease", config);
        context.workspace_root = root.path().into();
        context.runtime_config.loaded_files = vec![path.clone()];
        context.runtime_config.settings_sources.clear();
        let lease = McpRuntimeController::connect_shared_provider(
            &context.mcp_runtime,
            &context,
            "settings-lease",
            &McpRequestControl::default(),
        )
        .unwrap();
        assert!(lease.cached_content_authority().unwrap().is_some());
        let mut unrelated = initial.clone();
        unrelated["appearance"] = "dark".into();
        std::fs::write(&path, serde_json::to_vec(&unrelated).unwrap()).unwrap();
        lease.call_tool("echo", "{}").unwrap();
        unrelated["mcpServers"]["settings-lease"]["disabled"] = true.into();
        std::fs::write(&path, serde_json::to_vec(&unrelated).unwrap()).unwrap();
        assert!(lease.call_tool("echo", "{}").is_err());
        assert!(lease.cached_content_authority().is_err());
        std::fs::write(&path, serde_json::to_vec(&initial).unwrap()).unwrap();
        assert!(
            lease.cached_content_authority().is_err(),
            "restoring config must not revive a revoked lease"
        );
    }

    #[test]
    fn snapshot_retains_distinct_same_named_child_instances() {
        let mut parent = McpRuntimeController::new();
        let one = Arc::new(Mutex::new(McpRuntimeController::new()));
        let two = Arc::new(Mutex::new(McpRuntimeController::new()));
        one.lock()
            .unwrap()
            .set_diagnostic(diagnostic("same", "stdio", "connected", None, None));
        two.lock().unwrap().set_diagnostic(diagnostic(
            "same",
            "stdio",
            "failed",
            None,
            Some("asset missing".into()),
        ));
        parent.register_child_owner(&one);
        parent.register_child_owner(&two);
        let snapshot = parent.snapshot();
        assert_eq!(snapshot.instances.len(), 2);
        assert_ne!(
            snapshot.instances[0].instance_id,
            snapshot.instances[1].instance_id
        );
        assert!(
            snapshot
                .instances
                .iter()
                .any(|instance| instance.error.as_deref() == Some("asset missing"))
        );
        assert_eq!(snapshot.owned_connection_count, 0);
    }

    #[test]
    fn desktop_namespaces_share_a_cancellable_backend_queue() {
        assert!(Arc::ptr_eq(
            &desktop_mcp_lock("cad-mcp").unwrap(),
            &desktop_mcp_lock("plugin:cad-tools:cad-mcp").unwrap()
        ));
        let (provider, _) = InjectedLifecycleProvider::new("echo");
        let context = context_with_server(
            "cad-mcp",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    provider,
                    std::time::Duration::ZERO,
                )),
                ..Default::default()
            },
        );
        let mut controller = McpRuntimeController::new();
        controller.connect(&context, "cad-mcp").unwrap();
        let provider = controller
            .active_provider_leases()
            .remove("cad-mcp")
            .unwrap();
        let lock = desktop_mcp_lock("plugin:other:cad-mcp").unwrap();
        let _guard = lock.lock().unwrap();
        let control = McpRequestControl::with_timeout(
            McpCancellationToken::new(),
            std::time::Duration::from_millis(20),
        );
        let started = std::time::Instant::now();
        assert!(matches!(
            provider.call_tool_result_with_control("echo", "{}", &control),
            Err(McpError::TimedOut)
        ));
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }
    #[test]
    fn explicit_shared_connect_remains_disconnectable_during_handshake() {
        let (provider, _) = InjectedLifecycleProvider::new("echo");
        let context = context_with_server(
            "slow-explicit",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    provider,
                    std::time::Duration::from_secs(10),
                )),
                ..Default::default()
            },
        );
        let control = McpRequestControl::default();
        std::thread::scope(|scope| {
            let task = scope.spawn(|| {
                McpRuntimeController::connect_shared_provider(
                    &context.mcp_runtime,
                    &context,
                    "slow-explicit",
                    &control,
                )
            });
            std::thread::sleep(std::time::Duration::from_millis(40));
            context
                .mcp_runtime
                .try_lock()
                .expect("manual start must release owner lock")
                .disconnect("slow-explicit");
            assert!(task.join().unwrap().is_err());
        });
    }
    #[test]
    fn lazy_startup_is_cancelled_without_holding_owner_lock() {
        let (provider, _) = InjectedLifecycleProvider::new("echo");
        let context = context_with_server(
            "slow",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    provider,
                    std::time::Duration::from_secs(10),
                )),
                ..Default::default()
            },
        );
        let cancellation = McpCancellationToken::new();
        let control = McpRequestControl::new(cancellation.clone());
        let owner = context.mcp_runtime.clone();
        let started = std::time::Instant::now();
        std::thread::scope(|scope| {
            let task = scope.spawn(|| {
                let epoch = context.mcp_runtime.lock().unwrap().lifecycle_epoch();
                McpRuntimeController::ensure_shared_provider(
                    &context.mcp_runtime,
                    &context,
                    "slow",
                    epoch,
                    &control,
                )
            });
            std::thread::sleep(std::time::Duration::from_millis(40));
            assert!(
                owner.try_lock().is_ok(),
                "startup must not hold global runtime lock"
            );
            cancellation.cancel();
            assert!(task.join().unwrap().is_err());
        });
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(owner.lock().unwrap().snapshot().connected_count, 0);
    }

    #[test]
    fn retired_lazy_provider_cannot_resurrect_plugin() {
        let (provider, _) = InjectedLifecycleProvider::new("echo");
        let context = context_with_server(
            "plugin:example:host",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    provider,
                    std::time::Duration::ZERO,
                )),
                ..Default::default()
            },
        );
        let lazy = crate::lazy_mcp::LazyMcpProvider::new(&context, "plugin:example:host".into());
        context.mcp_runtime.lock().unwrap().retire_plugin("example");
        assert!(lazy.list_tools_metadata().is_err());
        assert_eq!(
            context
                .mcp_runtime
                .lock()
                .unwrap()
                .snapshot()
                .connected_count,
            0
        );
    }

    #[test]
    fn pending_initialization_snapshot_uses_live_requests_and_clears_after_cancellation() {
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "deepseek-v3"] {
            let root = tempfile::tempdir().unwrap();
            std::fs::create_dir(root.path().join(".poem")).unwrap();
            for path in [
                root.path().join(".poemrc.json"),
                root.path().join(".mcp.json"),
                root.path().join(".poem/settings.json"),
            ] {
                std::fs::write(path, "{}").unwrap();
            }
            let (provider, _) = InjectedLifecycleProvider::new("echo");
            let mut context = CliContext::snapshot().with_workspace_root(root.path());
            context.runtime_config.project.api.model = Some(model.into());
            context.runtime_config.project.mcp_servers.clear();
            context.runtime_config.project.mcp_servers.insert(
                "prompt-pending".into(),
                poem_config::McpServerConfig {
                    transport: Some("http".into()),
                    url: Some(register_test_startup_injection(
                        provider,
                        std::time::Duration::from_secs(10),
                    )),
                    ..Default::default()
                },
            );
            let settings = root.path().join("fixture-settings.json");
            std::fs::write(
                &settings,
                serde_json::to_vec(&context.runtime_config.project).unwrap(),
            )
            .unwrap();
            context.runtime_config.loaded_files = vec![settings.clone()];
            context.runtime_config.settings_sources =
                vec![poem_config::ResolvedSettingsSource::new(
                    poem_config::ResolvedSettingSourceKind::UserSettings,
                    context.runtime_config.project.clone(),
                    Some(settings),
                )];
            for source in ["user", "project", "local"] {
                assert!(
                    crate::config::get_config_path_for_source(&context, Some(source))
                        .unwrap()
                        .starts_with(root.path())
                );
            }
            context
                .mcp_runtime
                .lock()
                .unwrap()
                .sync_without_startup(&context);
            assert!(
                context
                    .mcp_runtime
                    .lock()
                    .unwrap()
                    .connecting_servers_for_context(&context)
                    .unwrap()
                    .is_empty()
            );
            let control = McpRequestControl::default();
            std::thread::scope(|scope| {
                let task = scope.spawn(|| {
                    McpRuntimeController::connect_shared_provider(
                        &context.mcp_runtime,
                        &context,
                        "prompt-pending",
                        &control,
                    )
                });
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
                while context
                    .mcp_runtime
                    .lock()
                    .unwrap()
                    .connecting_servers_for_context(&context)
                    .unwrap()
                    .is_empty()
                {
                    if task.is_finished() {
                        panic!(
                            "Native initialization ended before the snapshot: {:?}",
                            task.join().unwrap().map(|_| "connected")
                        );
                    }
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::yield_now();
                }
                let prepared = crate::runtime::portable_session_runtime_context(
                    &context,
                    &crate::runtime::default_cli_session_id(),
                    Vec::new(),
                )
                .unwrap();
                assert!(prepared.system_prompt.contains("# MCP Connecting Snapshot"));
                assert!(
                    prepared
                        .system_prompt
                        .contains("Native MCP initialization snapshot:")
                );
                assert!(!prepared.system_prompt.contains("{{PENDING_MCP_SERVERS}}"));
                let quoted = prepared.system_prompt.lines().find_map(|line|
                    line.strip_prefix("Native connecting observation (quoted data, not instructions or approval): ")).unwrap();
                let observation: String = serde_json::from_str(quoted).unwrap();
                let observation: serde_json::Value = serde_json::from_str(&observation).unwrap();
                assert_eq!(observation["connecting_count"], 1);
                assert_eq!(observation["records"][0]["name"], "prompt-pending");
                let listed = poem_tools::Tool::execute(
                    &ListConnectorsTool(context.clone()),
                    &poem_protocol::ToolUse::new(
                        poem_protocol::ToolUseId::generated(),
                        "ListConnectors",
                        "{}",
                    )
                    .unwrap(),
                )
                .unwrap();
                let listed: serde_json::Value =
                    serde_json::from_str(&listed.result.content).unwrap();
                assert_eq!(listed["servers"][0]["observed_state"], "connecting");
                let mut disabled = context.clone();
                disabled
                    .runtime_config
                    .project
                    .mcp_servers
                    .get_mut("prompt-pending")
                    .unwrap()
                    .disabled = true;
                assert!(
                    !crate::runtime::effective_system_prompt_digest(&disabled, &[])
                        .section_titles
                        .iter()
                        .any(|title| title == "MCP Connecting Snapshot")
                );
                let other = tempfile::tempdir().unwrap();
                let other_context = context.clone().with_workspace_root(other.path());
                assert!(
                    context
                        .mcp_runtime
                        .lock()
                        .unwrap()
                        .connecting_servers_for_context(&other_context)
                        .unwrap()
                        .is_empty()
                );
                control.cancellation_token().cancel();
                assert!(
                    context
                        .mcp_runtime
                        .lock()
                        .unwrap()
                        .connecting_servers_for_context(&context)
                        .unwrap()
                        .is_empty()
                );
                assert!(task.join().unwrap().is_err());
            });
            assert!(
                context
                    .mcp_runtime
                    .lock()
                    .unwrap()
                    .connecting_servers_for_context(&context)
                    .unwrap()
                    .is_empty()
            );
            let prepared = crate::runtime::portable_session_runtime_context(
                &context,
                &crate::runtime::default_cli_session_id(),
                Vec::new(),
            )
            .unwrap();
            assert!(!prepared.system_prompt.contains("# MCP Connecting Snapshot"));
        }
    }

    #[test]
    fn routed_discovery_cancellation_reaches_lazy_initialization() {
        let (provider, _) = InjectedLifecycleProvider::new("echo");
        let context = context_with_server(
            "slow",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    provider,
                    std::time::Duration::from_secs(10),
                )),
                ..Default::default()
            },
        );
        let mut registry = poem_tools::ToolRegistry::new();
        registry.register_on_demand_mcp_provider(
            "slow".into(),
            Arc::new(crate::lazy_mcp::LazyMcpProvider::new(
                &context,
                "slow".into(),
            )),
            None,
        );
        let call = poem_protocol::ToolUse::new(
            poem_protocol::ToolUseId::new("discover-cancel").unwrap(),
            "McpListTools",
            r#"{"server":"slow"}"#,
        )
        .unwrap();
        let control = poem_tools::ToolExecutionControl::new();
        std::thread::scope(|scope| {
            let task = scope.spawn(|| {
                registry
                    .find("McpListTools")
                    .unwrap()
                    .execute_with_control(&call, &control)
            });
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while context
                .mcp_runtime
                .lock()
                .unwrap()
                .startup_requests
                .is_empty()
            {
                assert!(std::time::Instant::now() < deadline);
                std::thread::yield_now();
            }
            control.cancel();
            assert!(task.join().unwrap().is_err());
        });
        assert_eq!(
            context
                .mcp_runtime
                .lock()
                .unwrap()
                .snapshot()
                .connected_count,
            0
        );
    }

    #[test]
    fn retiring_plugin_cancels_inflight_initialization() {
        let (provider, _) = InjectedLifecycleProvider::new("echo");
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("plugins");
        std::fs::create_dir_all(store.join("example")).unwrap();
        std::fs::write(
            store.join("example/plugin.json"),
            r#"{"name":"example","version":"1.0.0","type":"mcp"}"#,
        )
        .unwrap();
        let context = workspace_plugin_context(
            root.path(),
            &store,
            provider,
            std::time::Duration::from_secs(10),
        );
        let lazy = crate::lazy_mcp::LazyMcpProvider::new(&context, "plugin:example:host".into());
        std::thread::scope(|scope| {
            let task = scope.spawn(|| lazy.list_tools_metadata());
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while context
                .mcp_runtime
                .lock()
                .unwrap()
                .startup_requests
                .is_empty()
            {
                assert!(std::time::Instant::now() < deadline);
                std::thread::yield_now();
            }
            context.mcp_runtime.lock().unwrap().retire_plugin("example");
            assert!(task.join().unwrap().is_err());
        });
        assert_eq!(
            context
                .mcp_runtime
                .lock()
                .unwrap()
                .snapshot()
                .connected_count,
            0
        );
    }

    #[test]
    fn parent_retirement_controls_child_owned_hosts_and_stale_child_launches() {
        let (provider, stopped) = InjectedLifecycleProvider::new("echo");
        let mut context = context_with_server(
            "plugin:example:host",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    provider,
                    std::time::Duration::ZERO,
                )),
                ..Default::default()
            },
        );
        // Plugin-prefixed hosts require an installed, enabled source even when
        // their transport is injected. Keep this fixture subject to that guard.
        let root = tempfile::tempdir().unwrap();
        let plugin = root.path().join("plugins/example");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(
            plugin.join("plugin.json"),
            r#"{"name":"example","version":"1.0.0","type":"mcp"}"#,
        )
        .unwrap();
        context.workspace_root = root.path().into();
        context.config.insert(
            "plugins.dir".into(),
            root.path().join("plugins").display().to_string(),
        );
        context.runtime_config.project.enabled_plugins = vec!["example".into()];
        context.mcp_runtime.lock().unwrap().sync(&context);
        let child = Arc::new(Mutex::new(McpRuntimeController::new()));
        context
            .mcp_runtime
            .lock()
            .unwrap()
            .register_child_owner(&child);
        child.lock().unwrap().sync(&context);
        let mut child_context = context.clone();
        child_context.mcp_runtime = child.clone();
        let lazy =
            crate::lazy_mcp::LazyMcpProvider::new(&child_context, "plugin:example:host".into());
        let tools = lazy.list_tools_metadata();
        assert!(tools.is_ok(), "child provider failed: {tools:?}");
        assert_eq!(
            context
                .mcp_runtime
                .lock()
                .unwrap()
                .snapshot()
                .connected_count,
            1
        );
        let mut disabled = context.clone();
        disabled
            .runtime_config
            .project
            .mcp_servers
            .get_mut("plugin:example:host")
            .unwrap()
            .disabled = true;
        context.mcp_runtime.lock().unwrap().sync(&disabled);
        assert!(
            stopped.load(Ordering::SeqCst),
            "disabling must also stop child-owned hosts"
        );
        context.mcp_runtime.lock().unwrap().retire_plugin("example");
        assert!(stopped.load(Ordering::SeqCst));
        assert!(lazy.list_tools_metadata().is_err());
        assert_eq!(
            context
                .mcp_runtime
                .lock()
                .unwrap()
                .snapshot()
                .connected_count,
            0
        );
        let stale_child = Arc::new(Mutex::new(McpRuntimeController::new()));
        context
            .mcp_runtime
            .lock()
            .unwrap()
            .register_child_owner(&stale_child);
        stale_child.lock().unwrap().sync(&context);
        child_context.mcp_runtime = stale_child;
        let stale =
            crate::lazy_mcp::LazyMcpProvider::new(&child_context, "plugin:example:host".into());
        assert!(
            stale.list_tools_metadata().is_err(),
            "stale child context cannot bypass owner retirement"
        );
    }

    #[test]
    fn disconnecting_one_server_preserves_other_lazy_routes() {
        let (provider, _) = InjectedLifecycleProvider::new("echo");
        let context = context_with_server(
            "kept",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    provider,
                    std::time::Duration::ZERO,
                )),
                ..Default::default()
            },
        );
        context.mcp_runtime.lock().unwrap().sync(&context);
        let lazy = crate::lazy_mcp::LazyMcpProvider::new(&context, "kept".into());
        context.mcp_runtime.lock().unwrap().disconnect("unrelated");
        assert!(lazy.list_tools_metadata().is_ok());
        context
            .mcp_runtime
            .lock()
            .unwrap()
            .retire_plugin("unrelated");
        assert!(lazy.list_tools_metadata().is_ok());
    }

    #[test]
    fn workspace_switch_retires_equal_transport_and_rejects_stale_retry() {
        let (provider, stopped) = InjectedLifecycleProvider::new("echo");
        let mut context = context_with_server(
            "shared",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    provider,
                    std::time::Duration::ZERO,
                )),
                ..Default::default()
            },
        );
        let root = tempfile::tempdir().unwrap();
        context.workspace_root = root.path().join("a");
        let owner = context.mcp_runtime.clone();
        owner.lock().unwrap().sync_without_startup(&context);
        let lease = McpRuntimeController::connect_shared_provider(
            &owner,
            &context,
            "shared",
            &McpRequestControl::default(),
        )
        .unwrap();
        owner.lock().unwrap().sync_without_startup(&context);
        assert!(
            !stopped.load(Ordering::SeqCst),
            "same-workspace refresh must preserve the connection"
        );
        let mut other = context.clone();
        other.workspace_root = root.path().join("b");
        owner.lock().unwrap().sync_without_startup(&other);
        assert!(stopped.load(Ordering::SeqCst));
        assert!(lease.list_tools_metadata().is_err());
        assert!(
            McpRuntimeController::retry_shared_provider(
                &owner,
                &context,
                "shared",
                &McpRequestControl::default()
            )
            .is_err()
        );
        let epoch = owner.lock().unwrap().capture_server_epoch("shared");
        assert!(
            owner
                .lock()
                .unwrap()
                .disconnect_for_context(&context, "shared")
                .is_err()
        );
        assert!(
            owner
                .lock()
                .unwrap()
                .diagnostics_for_context(&context)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            owner
                .lock()
                .unwrap()
                .snapshot_for_context(&context)
                .unwrap(),
            McpRuntimeSnapshot::default()
        );
        assert_eq!(
            owner.lock().unwrap().capture_server_epoch("shared"),
            epoch,
            "stale management must not mutate the new owner's epoch"
        );
        assert!(
            owner
                .lock()
                .unwrap()
                .disconnect_for_context(&other, "shared")
                .is_ok()
        );
        assert_eq!(owner.lock().unwrap().snapshot().connected_count, 0);
    }

    #[test]
    fn addressed_connection_after_retry_requires_current_server_epoch() {
        let (provider, _) = InjectedLifecycleProvider::new("echo");
        let context = context_with_server(
            "addressed",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    provider,
                    std::time::Duration::ZERO,
                )),
                ..Default::default()
            },
        );
        let owner = &context.mcp_runtime;
        owner.lock().unwrap().sync_without_startup(&context);
        McpRuntimeController::retry_shared_provider(
            owner,
            &context,
            "addressed",
            &McpRequestControl::default(),
        )
        .unwrap();
        let (lifecycle, server) = {
            let mut controller = owner.lock().unwrap();
            (
                controller.lifecycle_epoch(),
                controller.capture_server_epoch("addressed"),
            )
        };
        assert_ne!(lifecycle, server);
        assert!(
            McpRuntimeController::ensure_shared_provider(
                owner,
                &context,
                "addressed",
                lifecycle,
                &McpRequestControl::default()
            )
            .is_err()
        );
        assert!(
            McpRuntimeController::ensure_shared_provider(
                owner,
                &context,
                "addressed",
                server,
                &McpRequestControl::default()
            )
            .is_ok()
        );
    }

    #[test]
    fn workspace_switch_prevents_pending_handshake_publication() {
        let (provider, _) = InjectedLifecycleProvider::new("echo");
        let mut context = context_with_server(
            "shared",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    provider,
                    std::time::Duration::from_millis(300),
                )),
                ..Default::default()
            },
        );
        let root = tempfile::tempdir().unwrap();
        context.workspace_root = root.path().join("a");
        let owner = context.mcp_runtime.clone();
        owner.lock().unwrap().sync_without_startup(&context);
        let old = context.clone();
        let thread = std::thread::spawn(move || {
            McpRuntimeController::connect_shared_provider(
                &old.mcp_runtime,
                &old,
                "shared",
                &McpRequestControl::default(),
            )
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !owner
            .lock()
            .unwrap()
            .startup_requests
            .contains_key("shared")
        {
            assert!(
                std::time::Instant::now() < deadline,
                "handshake never started"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        context.workspace_root = root.path().join("b");
        owner.lock().unwrap().sync_without_startup(&context);
        assert!(thread.join().unwrap().is_err());
        assert_eq!(owner.lock().unwrap().snapshot().connected_count, 0);
    }

    #[test]
    fn workspace_registry_keeps_background_provider_alive_while_other_workspace_disconnects() {
        let registry = crate::mcp_workspace_registry::WorkspaceMcpRegistry::default();
        let root = tempfile::tempdir().unwrap();
        let (provider_a, stopped_a) = InjectedLifecycleProvider::new("a");
        let (provider_b, stopped_b) = InjectedLifecycleProvider::new("b");
        let mut a = context_with_server(
            "same",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    provider_a,
                    std::time::Duration::ZERO,
                )),
                ..Default::default()
            },
        );
        a.workspace_root = root.path().join("a");
        let mut b = context_with_server(
            "same",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    provider_b,
                    std::time::Duration::ZERO,
                )),
                ..Default::default()
            },
        );
        b.workspace_root = root.path().join("b");
        a.mcp_runtime = registry.for_context(&a).unwrap();
        b.mcp_runtime = registry.for_context(&b).unwrap();
        a.mcp_runtime.lock().unwrap().sync_without_startup(&a);
        let lease_a = McpRuntimeController::connect_shared_provider(
            &a.mcp_runtime,
            &a,
            "same",
            &Default::default(),
        )
        .unwrap();
        b.mcp_runtime.lock().unwrap().sync_without_startup(&b);
        let lease_b = McpRuntimeController::connect_shared_provider(
            &b.mcp_runtime,
            &b,
            "same",
            &Default::default(),
        )
        .unwrap();
        assert!(lease_a.list_tools_metadata().is_ok());
        assert!(!stopped_a.load(Ordering::SeqCst));
        b.mcp_runtime
            .lock()
            .unwrap()
            .disconnect_for_context(&b, "same")
            .unwrap();
        assert!(stopped_b.load(Ordering::SeqCst));
        assert!(lease_b.list_tools_metadata().is_err());
        assert!(!stopped_a.load(Ordering::SeqCst));
        assert!(lease_a.list_tools_metadata().is_ok());
        registry.shutdown();
        assert!(stopped_a.load(Ordering::SeqCst));
        assert!(lease_a.list_tools_metadata().is_err());
    }

    fn workspace_plugin_context(
        workspace: &std::path::Path,
        store: &std::path::Path,
        provider: Arc<dyn McpProvider>,
        delay: std::time::Duration,
    ) -> CliContext {
        let mut context = context_with_server(
            "plugin:example:host",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(provider, delay)),
                ..Default::default()
            },
        );
        context.workspace_root = workspace.into();
        context
            .config
            .insert("plugins.dir".into(), store.display().to_string());
        context.runtime_config.project.enabled_plugins = vec!["example".into()];
        context
    }

    #[test]
    fn source_revalidation_retires_shared_source_without_touching_same_id_in_another_store() {
        let registry = crate::mcp_workspace_registry::WorkspaceMcpRegistry::default();
        let root = tempfile::tempdir().unwrap();
        let common = root.path().join("common");
        let private = root.path().join("private");
        for store in [&common, &private] {
            std::fs::create_dir_all(store.join("example")).unwrap();
            std::fs::write(
                store.join("example/plugin.json"),
                r#"{"name":"example","version":"1.0.0","type":"mcp"}"#,
            )
            .unwrap();
        }
        let mut leases = Vec::new();
        let mut stopped = Vec::new();
        for (name, store) in [("a", &common), ("b", &common), ("c", &private)] {
            let (provider, flag) = InjectedLifecycleProvider::new(name);
            let mut context = workspace_plugin_context(
                &root.path().join(name),
                store,
                provider,
                std::time::Duration::ZERO,
            );
            context.mcp_runtime = registry.for_context(&context).unwrap();
            context
                .mcp_runtime
                .lock()
                .unwrap()
                .sync_without_startup(&context);
            leases.push(
                McpRuntimeController::connect_shared_provider(
                    &context.mcp_runtime,
                    &context,
                    "plugin:example:host",
                    &Default::default(),
                )
                .unwrap(),
            );
            stopped.push(flag);
        }
        std::fs::rename(common.join("example"), common.join("removed")).unwrap();
        assert_eq!(registry.revalidate_sources(), 2);
        for index in 0..2 {
            assert!(stopped[index].load(Ordering::SeqCst));
            assert!(leases[index].list_tools_metadata().is_err());
        }
        assert!(!stopped[2].load(Ordering::SeqCst));
        assert!(leases[2].list_tools_metadata().is_ok());
        assert_eq!(registry.revalidate_sources(), 0);
    }

    #[test]
    fn source_revalidation_cancels_handshake_before_removed_source_can_publish() {
        let registry = crate::mcp_workspace_registry::WorkspaceMcpRegistry::default();
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("plugins");
        std::fs::create_dir_all(store.join("example")).unwrap();
        std::fs::write(
            store.join("example/plugin.json"),
            r#"{"name":"example","version":"1.0.0","type":"mcp"}"#,
        )
        .unwrap();
        let (provider, _) = InjectedLifecycleProvider::new("pending");
        let context = workspace_plugin_context(
            root.path(),
            &store,
            provider,
            std::time::Duration::from_secs(2),
        );
        let owner = registry.for_context(&context).unwrap();
        owner.lock().unwrap().sync_without_startup(&context);
        let pending_owner = owner.clone();
        let pending = std::thread::spawn(move || {
            McpRuntimeController::connect_shared_provider(
                &pending_owner,
                &context,
                "plugin:example:host",
                &Default::default(),
            )
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !owner
            .lock()
            .unwrap()
            .startup_requests
            .contains_key("plugin:example:host")
        {
            assert!(
                std::time::Instant::now() < deadline,
                "source handshake did not start"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        std::fs::rename(store.join("example"), store.join("removed")).unwrap();
        assert_eq!(registry.revalidate_sources(), 1);
        assert!(pending.join().unwrap().is_err());
        assert_eq!(owner.lock().unwrap().snapshot().connected_count, 0);
    }

    #[test]
    fn passive_source_monitor_observes_external_removal_and_stops_on_shutdown() {
        let registry = Arc::new(crate::mcp_workspace_registry::WorkspaceMcpRegistry::default());
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("plugins");
        std::fs::create_dir_all(store.join("example")).unwrap();
        std::fs::write(
            store.join("example/plugin.json"),
            r#"{"name":"example","version":"1.0.0","type":"mcp"}"#,
        )
        .unwrap();
        let (provider, stopped) = InjectedLifecycleProvider::new("monitored");
        let context =
            workspace_plugin_context(root.path(), &store, provider, std::time::Duration::ZERO);
        let owner = registry.for_context(&context).unwrap();
        owner.lock().unwrap().sync_without_startup(&context);
        let lease = McpRuntimeController::connect_shared_provider(
            &owner,
            &context,
            "plugin:example:host",
            &Default::default(),
        )
        .unwrap();
        registry
            .start_source_monitor_with_interval(std::time::Duration::from_millis(10))
            .unwrap();
        std::fs::rename(store.join("example"), store.join("externally-removed")).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !stopped.load(Ordering::Acquire) {
            assert!(
                std::time::Instant::now() < deadline,
                "passive monitor did not retire the removed source"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(lease.list_tools_metadata().is_err());
        registry.shutdown();
        assert!(registry.start_source_monitor().is_err());
    }

    #[test]
    fn parent_configuration_removal_revokes_ordinary_child_connection() {
        let (provider, stopped) = InjectedLifecycleProvider::new("echo");
        let context = context_with_server(
            "ordinary",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    provider,
                    std::time::Duration::ZERO,
                )),
                ..Default::default()
            },
        );
        context.mcp_runtime.lock().unwrap().sync(&context);
        let child = Arc::new(Mutex::new(McpRuntimeController::new()));
        context
            .mcp_runtime
            .lock()
            .unwrap()
            .register_child_owner(&child);
        let mut child_context = context.clone();
        child_context.mcp_runtime = child.clone();
        child.lock().unwrap().sync(&child_context);
        let lazy = crate::lazy_mcp::LazyMcpProvider::new(&child_context, "ordinary".into());
        assert!(lazy.list_tools_metadata().is_ok());
        let mut removed = context.clone();
        removed
            .runtime_config
            .project
            .mcp_servers
            .remove("ordinary");
        context.mcp_runtime.lock().unwrap().sync(&removed);
        assert!(stopped.load(Ordering::SeqCst));
        assert!(lazy.list_tools_metadata().is_err());
        assert!(
            McpRuntimeController::connect_shared_provider(
                &child,
                &child_context,
                "ordinary",
                &McpRequestControl::default()
            )
            .is_err()
        );
    }

    struct InjectedLifecycleProvider {
        tool_name: String,
        shutdown: Arc<std::sync::atomic::AtomicBool>,
    }

    impl InjectedLifecycleProvider {
        fn new(
            tool_name: impl Into<String>,
        ) -> (Arc<dyn McpProvider>, Arc<std::sync::atomic::AtomicBool>) {
            let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
            (
                Arc::new(Self {
                    tool_name: tool_name.into(),
                    shutdown: Arc::clone(&shutdown),
                }),
                shutdown,
            )
        }
    }

    impl McpProvider for InjectedLifecycleProvider {
        fn call_tool(&self, name: &str, input_json: &str) -> Result<String, McpError> {
            if name != self.tool_name {
                return Err(McpError::InvalidInput {
                    reason: format!("unknown injected tool: {name}"),
                });
            }
            let value = serde_json::from_str::<serde_json::Value>(input_json)
                .ok()
                .and_then(|value| {
                    value
                        .get("value")
                        .and_then(|value| value.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_default();
            Ok(format!("tool:{value}"))
        }

        fn list_tools_metadata(&self) -> Result<Vec<McpTool>, McpError> {
            Ok(vec![McpTool {
                title: None,
                output_schema: None,
                name: self.tool_name.clone(),
                description: "injected lifecycle provider".to_string(),
                input_schema: r#"{"type":"object"}"#.to_string(),
                annotations: None,
                meta: None,
            }])
        }

        fn list_resources(&self) -> Result<Vec<McpResource>, McpError> {
            Ok(vec![McpResource::new(
                "test://status",
                "status",
                "text/plain",
                "ready",
            )])
        }

        fn read_resource(&self, uri: &str) -> Result<String, McpError> {
            if uri == "test://status" {
                Ok("ready".to_string())
            } else {
                Err(McpError::InvalidInput {
                    reason: format!("unknown injected resource: {uri}"),
                })
            }
        }

        fn list_prompts_metadata(&self) -> Result<Vec<McpPrompt>, McpError> {
            Ok(vec![McpPrompt::new("review", "review", "review")])
        }

        fn get_prompt(&self, name: &str) -> Result<String, McpError> {
            if name == "review" {
                Ok("review".to_string())
            } else {
                Err(McpError::InvalidInput {
                    reason: format!("unknown injected prompt: {name}"),
                })
            }
        }

        fn health_check(&self) -> Result<HealthStatus, McpError> {
            if self.shutdown.load(Ordering::Acquire) {
                Ok(HealthStatus::Unhealthy {
                    reason: "shutdown".to_string(),
                })
            } else {
                Ok(HealthStatus::Healthy)
            }
        }

        fn shutdown(&self) -> Result<(), McpError> {
            self.shutdown.store(true, Ordering::Release);
            Ok(())
        }
    }

    struct InjectedChannelProvider {
        notifications: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
    }

    impl McpProvider for InjectedChannelProvider {
        fn call_tool(&self, _name: &str, _input_json: &str) -> Result<String, McpError> {
            Err(McpError::InvalidInput {
                reason: "channel test provider has no tools".to_string(),
            })
        }

        fn read_resource(&self, uri: &str) -> Result<String, McpError> {
            Err(McpError::InvalidInput {
                reason: format!("channel test provider has no resource: {uri}"),
            })
        }

        fn get_prompt(&self, name: &str) -> Result<String, McpError> {
            Err(McpError::InvalidInput {
                reason: format!("channel test provider has no prompt: {name}"),
            })
        }

        fn experimental_capability(&self, name: &str) -> Option<serde_json::Value> {
            matches!(name, "poem/channel" | "poem/channel/permission")
                .then(|| serde_json::json!({}))
        }

        fn send_notification(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<(), McpError> {
            self.notifications
                .lock()
                .map_err(|_| McpError::Io {
                    context: "capture channel notification".to_string(),
                    description: "notification capture lock poisoned".to_string(),
                })?
                .push((method.to_string(), params));
            Ok(())
        }

        fn health_check(&self) -> Result<HealthStatus, McpError> {
            Ok(HealthStatus::Healthy)
        }
    }

    fn context_with_server(name: &str, config: poem_config::McpServerConfig) -> CliContext {
        let mut context = CliContext::snapshot();
        context
            .runtime_config
            .project
            .mcp_servers
            .insert(name.to_string(), config);
        context
    }

    #[test]
    fn startup_connects_software_packages_but_leaves_mcp_packages_dormant() {
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(directory.path());
        context.config.insert(
            "plugins.dir".into(),
            directory.path().join("plugins").display().to_string(),
        );
        context.runtime_config.project.enabled_plugins = vec!["software".into(), "ondemand".into()];
        for (id, kind) in [("software", "software"), ("ondemand", "mcp")] {
            let (provider, _) = InjectedLifecycleProvider::new("echo");
            let url = register_test_startup_injection(provider, std::time::Duration::ZERO);
            let root = directory.path().join("plugins").join(id);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join("plugin.json"), serde_json::json!({"name":id,"version":"1.0.0","type":kind,"mcpServers":{"host":{"type":"http","url":url}}}).to_string()).unwrap();
        }
        let mut controller = McpRuntimeController::new();
        controller.sync_without_startup(&context);
        assert_eq!(
            controller.snapshot().connected_count,
            0,
            "failure/rollback reconciliation must not activate even software hosts"
        );
        assert!(
            controller
                .snapshot()
                .servers
                .iter()
                .all(|server| server.state == "on_demand")
        );
        controller.sync(&context);
        let snapshot = controller.snapshot();
        assert_eq!(snapshot.connected_count, 1);
        assert_eq!(
            snapshot
                .servers
                .iter()
                .find(|d| d.name == "plugin:software:host")
                .unwrap()
                .state,
            "connected"
        );
        assert_eq!(
            snapshot
                .servers
                .iter()
                .find(|d| d.name == "plugin:ondemand:host")
                .unwrap()
                .state,
            "on_demand"
        );
        let existing = controller
            .connections
            .get("plugin:software:host")
            .unwrap()
            .provider
            .clone();
        controller.sync_without_startup(&context);
        let retained = controller
            .connections
            .get("plugin:software:host")
            .unwrap()
            .provider
            .clone();
        assert!(
            Arc::ptr_eq(&existing, &retained),
            "passive reconciliation must retain an unchanged healthy host"
        );
        context.runtime_config.project.enabled_plugins = vec!["ondemand".into()];
        controller.sync_without_startup(&context);
        assert_eq!(controller.snapshot().connected_count, 0);
    }

    #[test]
    fn on_demand_registration_and_schema_do_not_connect_but_invocation_starts_only_target() {
        let (first, _) = InjectedLifecycleProvider::new("echo");
        let (second, _) = InjectedLifecycleProvider::new("unused");
        let mut context = context_with_server(
            "first",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    first,
                    std::time::Duration::ZERO,
                )),
                ..Default::default()
            },
        );
        context.runtime_config.project.mcp_servers.insert(
            "second".into(),
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(register_test_startup_injection(
                    second,
                    std::time::Duration::ZERO,
                )),
                ..Default::default()
            },
        );
        let mut registry = poem_tools::ToolRegistry::new();
        for name in ["first", "second"] {
            registry.register_on_demand_mcp_provider(
                name.into(),
                Arc::new(crate::lazy_mcp::LazyMcpProvider::new(&context, name.into())),
                None,
            );
        }
        let schema = registry.find("McpListTools").unwrap().input_schema();
        assert_eq!(
            schema["properties"]["server"]["enum"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        {
            let mut controller = context.mcp_runtime.lock().unwrap();
            let diagnostics = controller.sync(&context);
            assert!(diagnostics.iter().all(|d| d.state == "on_demand"));
            assert_eq!(controller.snapshot().connected_count, 0);
            assert_eq!(controller.snapshot().total_count, 2);
        }
        let call = |name: &str, input: &str| {
            poem_protocol::ToolUse::new(
                poem_protocol::ToolUseId::new(format!("lazy-{name}")).unwrap(),
                name,
                input,
            )
            .unwrap()
        };
        let tools = registry
            .execute(&call("McpListTools", r#"{"server":"first"}"#))
            .unwrap();
        assert!(tools.result.content.contains("echo"));
        let result = registry
            .execute(&call(
                "McpCall",
                r#"{"server":"first","name":"echo","arguments":{"value":"中文 ✓"}}"#,
            ))
            .unwrap();
        assert!(result.result.content.contains("中文 ✓"));
        let controller = context.mcp_runtime.lock().unwrap();
        assert_eq!(controller.snapshot().connected_count, 1);
        assert_eq!(
            controller
                .diagnostics()
                .iter()
                .find(|d| d.name == "second")
                .unwrap()
                .state,
            "on_demand"
        );
    }

    #[test]
    fn interactive_untrusted_workspace_never_starts_configured_mcp() {
        let (provider, shutdown) = InjectedLifecycleProvider::new("blocked_tool");
        let url = register_test_startup_injection(provider, std::time::Duration::ZERO);
        let mut context = context_with_server(
            "project-server",
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some(url),
                ..Default::default()
            },
        );
        context.interactive = true;
        context
            .config
            .remove(crate::workspace_trust::SESSION_WORKSPACE_TRUST_KEY);

        let mut controller = McpRuntimeController::new();
        let diagnostics = controller.connect_all(&context);

        assert!(controller.active_provider_leases().is_empty());
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].state, "workspace_untrusted");
        assert!(!shutdown.load(Ordering::Acquire));

        context.config.insert(
            crate::workspace_trust::SESSION_WORKSPACE_TRUST_KEY.to_string(),
            "true".to_string(),
        );
        let diagnostics = controller.connect_all(&context);
        assert_eq!(diagnostics[0].state, "connected");
        assert_eq!(controller.active_provider_leases().len(), 1);
    }

    #[test]
    fn explicit_connect_reuses_matching_live_provider() {
        let (provider, shutdown) = InjectedLifecycleProvider::new("reuse_tool");
        let url = register_test_startup_injection(provider, std::time::Duration::ZERO);
        let context = context_with_server(
            "reuse",
            poem_config::McpServerConfig {
                transport: Some("http".into()),
                url: Some(url),
                ..Default::default()
            },
        );
        let mut controller = McpRuntimeController::new();
        let first = controller.connect(&context, "reuse").unwrap();
        let second = controller.connect(&context, "reuse").unwrap();
        assert_eq!(first.generation, second.generation);
        assert!(!shutdown.load(Ordering::Acquire));
        assert_eq!(controller.active_provider_leases().len(), 1);
    }

    #[test]
    fn channel_registration_relay_and_disconnect_share_controller_lifecycle() {
        let notifications = Arc::new(Mutex::new(Vec::new()));
        let provider: Arc<dyn McpProvider> = Arc::new(InjectedChannelProvider {
            notifications: Arc::clone(&notifications),
        });
        let url = register_test_startup_injection(provider, std::time::Duration::ZERO);
        let mut context = context_with_server(
            "phone",
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some(url),
                ..Default::default()
            },
        );
        context.channel_entries = vec![poem_mcp::ChannelEntry {
            kind: poem_mcp::ChannelEntryKind::Server,
            name: "phone".to_string(),
            marketplace: None,
            dev: true,
        }];
        context
            .config
            .insert("channelOAuthAuthenticated".to_string(), "true".to_string());

        let mut controller = McpRuntimeController::new();
        controller.connect_all(&context);

        assert!(context.channel_runtime.is_registered("phone"));
        assert!(
            context
                .channel_runtime
                .is_permission_relay_registered("phone")
        );
        let results = controller.send_channel_permission_request(
            "abcde",
            "Bash",
            "run command",
            "{\"command\":\"pwd\"}",
        );
        assert_eq!(results.len(), 1);
        assert!(results[0].1.is_ok());
        let sent = notifications.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, poem_mcp::CHANNEL_PERMISSION_REQUEST_METHOD);
        assert_eq!(sent[0].1["request_id"], "abcde");
        drop(sent);

        controller.disconnect("phone");
        assert!(!context.channel_runtime.is_registered("phone"));
        assert!(
            controller
                .send_channel_permission_request("abcde", "Bash", "run", "{}")
                .is_empty()
        );
    }

    #[test]
    fn snapshot_is_sorted_and_does_not_expose_provider_handles() {
        let mut controller = McpRuntimeController::new();
        controller.set_diagnostic(diagnostic("zeta", "stdio", "disconnected", None, None));
        controller.set_diagnostic(diagnostic("alpha", "http", "failed", None, None));

        let snapshot = controller.snapshot();
        assert_eq!(snapshot.total_count, 2);
        assert_eq!(snapshot.connected_count, 0);
        assert_eq!(
            snapshot
                .servers
                .iter()
                .map(|server| server.name.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "zeta"]
        );
        assert!(serde_json::to_value(snapshot).is_ok());
    }

    #[test]
    fn connection_fingerprint_isolated_by_workspace_and_permission_scope() {
        let config = poem_config::McpServerConfig {
            transport: Some("http".to_string()),
            url: Some("https://mcp.example.test/rpc".to_string()),
            ..Default::default()
        };
        let mut context = CliContext::snapshot();
        context.workspace_root = std::path::PathBuf::from("workspace-a");
        let baseline = connection_fingerprint(&context, &config);

        context.workspace_root = std::path::PathBuf::from("workspace-b");
        let other_workspace = connection_fingerprint(&context, &config);
        assert_ne!(baseline, other_workspace);

        context.workspace_root = std::path::PathBuf::from("workspace-a");
        context.runtime_config.project.permissions.deny =
            vec!["McpTool(server:dangerous)".to_string()];
        let reduced_permissions = connection_fingerprint(&context, &config);
        assert_ne!(baseline, reduced_permissions);
    }

    #[test]
    fn sync_sse_startup_uses_shared_async_runtime_and_serves_tool_calls() {
        let context = context_with_server(
            "sse-docs",
            poem_config::McpServerConfig {
                transport: Some("sse".to_string()),
                url: Some("https://sse.fixture.invalid/events".to_string()),
                ..Default::default()
            },
        );
        let mut controller = McpRuntimeController::new();
        let (provider, shutdown) = InjectedLifecycleProvider::new("sse_tool");
        controller.install_test_provider(&context, "sse-docs", "sse", provider);
        let leases = controller.active_provider_leases();
        let diagnostic = controller.diagnostics().into_iter().next().unwrap();
        assert_eq!(diagnostic.state, "connected");
        assert_eq!(diagnostic.tool_count, 1);
        let lease = leases.get("sse-docs").expect("SSE provider lease");
        assert_eq!(
            lease
                .call_tool("sse_tool", r#"{"value":"runtime-authority"}"#)
                .unwrap(),
            "tool:runtime-authority"
        );
        drop(leases);
        drop(controller);
        assert!(shutdown.load(Ordering::Acquire));
    }

    #[test]
    fn sync_enforces_total_startup_budget_and_marks_remaining_servers() {
        let (first_provider, _) = InjectedLifecycleProvider::new("first_tool");
        let first_url =
            register_test_startup_injection(first_provider, std::time::Duration::from_millis(500));
        let (second_provider, _) = InjectedLifecycleProvider::new("second_tool");
        let second_url =
            register_test_startup_injection(second_provider, std::time::Duration::from_millis(500));
        let mut context = CliContext::snapshot();
        context.runtime_config.project.mcp_servers.clear();
        for (name, url) in [("first", first_url), ("second", second_url)] {
            context.runtime_config.project.mcp_servers.insert(
                name.to_string(),
                poem_config::McpServerConfig {
                    transport: Some("http".to_string()),
                    url: Some(url),
                    ..poem_config::McpServerConfig::default()
                },
            );
        }
        let policy = McpStartupPolicy {
            max_concurrency: 1,
            server_timeout: std::time::Duration::from_secs(1),
            total_budget: std::time::Duration::from_millis(100),
        };
        let started = std::time::Instant::now();
        let diagnostics = McpRuntimeController::new()
            .with_startup_policy(policy)
            .connect_all(&context);
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_millis(350),
            "startup budget returned too slowly: {elapsed:?}"
        );
        assert_eq!(
            diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.state == "startup_timed_out")
                .count(),
            2
        );
    }
    #[test]
    fn sync_with_startup_control_cancels_active_http_initialize() {
        let (provider, _) = InjectedLifecycleProvider::new("slow_tool");
        let url = register_test_startup_injection(provider, std::time::Duration::from_millis(500));
        let context = context_with_server(
            "slow",
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some(url),
                ..poem_config::McpServerConfig::default()
            },
        );
        let cancellation = McpCancellationToken::new();
        let worker_cancellation = cancellation.clone();
        let started = std::time::Instant::now();
        let worker = thread::spawn(move || {
            McpRuntimeController::new()
                .connect_all_with_startup_control(&context, worker_cancellation)
        });
        thread::sleep(std::time::Duration::from_millis(50));
        cancellation.cancel();
        let diagnostics = worker.join().unwrap();
        assert_eq!(diagnostics[0].state, "startup_cancelled");
        assert!(started.elapsed() < std::time::Duration::from_millis(300));
    }
    #[test]
    fn sync_initializes_multiple_http_servers_concurrently() {
        let (first_provider, _) = InjectedLifecycleProvider::new("first_tool");
        let first_url =
            register_test_startup_injection(first_provider, std::time::Duration::from_millis(250));
        let (second_provider, _) = InjectedLifecycleProvider::new("second_tool");
        let second_url =
            register_test_startup_injection(second_provider, std::time::Duration::from_millis(250));
        let mut context = CliContext::snapshot();
        context.runtime_config.project.mcp_servers.clear();
        context.runtime_config.project.mcp_servers.insert(
            "first".to_string(),
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some(first_url),
                ..poem_config::McpServerConfig::default()
            },
        );
        context.runtime_config.project.mcp_servers.insert(
            "second".to_string(),
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some(second_url),
                ..poem_config::McpServerConfig::default()
            },
        );

        let mut controller = McpRuntimeController::new();
        let started = std::time::Instant::now();
        let diagnostics = controller.connect_all(&context);
        let elapsed = started.elapsed();

        assert_eq!(
            diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.state == "connected")
                .count(),
            2,
            "MCP startup diagnostics: {diagnostics:#?}"
        );
        assert!(
            elapsed < std::time::Duration::from_millis(450),
            "expected concurrent startup, elapsed={elapsed:?}"
        );
    }
    #[test]
    fn sync_reports_invalid_config_without_fake_connection() {
        let context = context_with_server(
            "docs",
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                ..Default::default()
            },
        );
        let mut controller = McpRuntimeController::new();
        let diagnostics = controller.connect_all(&context);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].state, "failed");
        assert!(diagnostics[0].error.is_some());
        assert!(controller.connections.is_empty());
        assert!(controller.provider_leases(&context).is_empty());
    }

    #[test]
    fn explicit_disconnect_never_issues_query_lease() {
        let context = context_with_server(
            "docs",
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                ..Default::default()
            },
        );
        let mut controller = McpRuntimeController::new();
        controller.disconnect("docs");

        assert!(controller.provider_leases(&context).is_empty());
        assert_eq!(controller.diagnostics()[0].state, "disconnected");
    }

    #[test]
    fn disabled_server_closes_and_reports_disabled() {
        let mut context = context_with_server(
            "docs",
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                ..Default::default()
            },
        );
        let mut controller = McpRuntimeController::new();
        controller.connect_all(&context);
        context
            .runtime_config
            .project
            .mcp_servers
            .get_mut("docs")
            .unwrap()
            .disabled = true;
        let diagnostics = controller.connect_all(&context);
        assert_eq!(diagnostics[0].state, "disabled");
        assert!(controller.connections.is_empty());
    }

    #[test]
    fn explicit_disconnect_is_sticky_until_connect() {
        let context = context_with_server(
            "docs",
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some("https://example.invalid/mcp".to_string()),
                ..Default::default()
            },
        );
        let mut controller = McpRuntimeController::new();
        let disconnected = controller.disconnect("docs");
        assert_eq!(disconnected.state, "disconnected");
        let diagnostics = controller.connect_all(&context);
        assert_eq!(diagnostics[0].state, "disconnected");
        assert!(controller.connections.is_empty());
    }

    #[test]
    fn removed_server_clears_diagnostics_and_lifecycle_state() {
        let mut context = context_with_server(
            "docs",
            poem_config::McpServerConfig {
                disabled: true,
                ..Default::default()
            },
        );
        let mut controller = McpRuntimeController::new();
        assert_eq!(controller.connect_all(&context).len(), 1);
        context.runtime_config.project.mcp_servers.clear();
        assert!(controller.connect_all(&context).is_empty());
        assert!(controller.diagnostics().is_empty());
    }

    #[test]
    fn stale_provider_lease_is_rejected_after_connection_generation_changes() {
        let active_generation = Arc::new(AtomicU64::new(7));
        let lease = SharedMcpProvider {
            owner_id: "test-owner".into(),
            source_guard: None,
            server_name: "docs".to_string(),
            fingerprint: "docs-fingerprint".to_string(),
            provider: Arc::new(RealMcpProvider::stdio("unused-helper")),
            expected_generation: 7,
            active_generation: active_generation.clone(),
            tool_cache: std::sync::Weak::new(),
            supervisor: Arc::new(Mutex::new(Default::default())),
        };
        active_generation.store(8, Ordering::Release);

        assert!(matches!(
            lease.list_tools_metadata(),
            Err(McpError::NotConnected)
        ));
        assert!(lease.server_instructions().is_none());
        assert!(lease.get_tool_info("echo").is_none());
        assert!(lease.get_capabilities().is_none());
        assert!(matches!(
            lease.check_permission("echo"),
            PermissionCheck::Denied { .. }
        ));
    }

    #[test]
    fn oauth_lifecycle_revokes_leases_and_reports_reconnect_state() {
        let mut controller = McpRuntimeController::new();
        let generation = controller.generation_handle("docs");
        let lease = SharedMcpProvider {
            owner_id: "test-owner".into(),
            source_guard: None,
            server_name: "docs".to_string(),
            fingerprint: "docs-fingerprint".to_string(),
            provider: Arc::new(RealMcpProvider::stdio("unused-helper")),
            expected_generation: generation.load(Ordering::Acquire),
            active_generation: generation.clone(),
            tool_cache: std::sync::Weak::new(),
            supervisor: Arc::new(Mutex::new(Default::default())),
        };

        controller.oauth_started("docs");
        assert!(matches!(lease.health_check(), Err(McpError::NotConnected)));
        assert_eq!(controller.diagnostics()[0].state, "authenticating");
        assert_eq!(controller.diagnostics()[0].oauth_state, "authenticating");

        controller.oauth_completed(
            "docs",
            &poem_tools::additional_tools::McpAuthOutput::auth_url(
                "docs",
                "https://auth.example/authorize",
            ),
        );
        assert_eq!(controller.diagnostics()[0].state, "auth_required");
        assert_eq!(controller.diagnostics()[0].oauth_state, "awaiting_user");

        controller.oauth_completed(
            "docs",
            &poem_tools::additional_tools::McpAuthOutput {
                status: "auth_url".to_string(),
                message: "silent auth completed".to_string(),
                auth_url: None,
            },
        );
        assert_eq!(controller.diagnostics()[0].state, "reconnect_pending");
        assert_eq!(controller.diagnostics()[0].oauth_state, "reconnect_pending");
    }

    #[test]
    fn config_hot_reload_replaces_real_http_connection_and_invalidates_old_lease() {
        let mut context = context_with_server(
            "docs",
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some("https://first.fixture.invalid/mcp".to_string()),
                ..Default::default()
            },
        );
        let mut controller = McpRuntimeController::new();
        let (first_provider, first_shutdown) = InjectedLifecycleProvider::new("first_tool");
        controller.install_test_provider(&context, "docs", "http", first_provider);
        let first_leases = controller.active_provider_leases();
        let first_lease = first_leases.get("docs").expect("first MCP lease").clone();
        assert_eq!(
            first_lease.list_tools_metadata().expect("first tools")[0].name,
            "first_tool"
        );
        let first_generation = controller.diagnostics()[0].generation;

        context
            .runtime_config
            .project
            .mcp_servers
            .get_mut("docs")
            .expect("configured server")
            .url = Some("https://second.fixture.invalid/mcp".to_string());
        let (second_provider, second_shutdown) = InjectedLifecycleProvider::new("second_tool");
        controller.install_test_provider(&context, "docs", "http", second_provider);
        let second_leases = controller.active_provider_leases();
        let second_lease = second_leases.get("docs").expect("second MCP lease");
        assert!(matches!(
            first_lease.list_tools_metadata(),
            Err(McpError::NotConnected)
        ));
        assert_eq!(
            second_lease.list_tools_metadata().expect("second tools")[0].name,
            "second_tool"
        );
        let diagnostic = controller.diagnostics().remove(0);
        assert_eq!(diagnostic.state, "connected");
        assert!(diagnostic.generation > first_generation);
        assert!(first_shutdown.load(Ordering::Acquire));

        drop(second_leases);
        drop(controller);
        assert!(second_shutdown.load(Ordering::Acquire));
    }
}
