//! WASM 插件支持。
//!
//! 使用 wasmtime 提供基于 WebAssembly 的沙箱插件执行。
//!
//! 本模块实现安全的 WASM 运行时，使插件能够在隔离环境中执行，并可配置资源限制。
//!
//! ## WASI 支持
//!
//! WASM 插件可通过 WASI（WebAssembly 系统接口）使用：
//! - 文件系统访问（通过预打开目录）
//! - 环境变量
//! - 命令行参数
//! - 标准输入输出

use crate::error::PluginError;
use crate::host::HostCapabilityPolicy;
#[cfg(feature = "wasmtime")]
use crate::host::{
    HOST_ERROR_BUFFER_TOO_SMALL, HOST_MODULE, HOST_REQUEST_IMPORT, HOST_REQUIRED_CAPACITY_IMPORT,
};
use crate::plugin_trait::{PermissionRequest, Plugin, ToolDeclaration, ToolExecutionResult};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

/// WASM 插件配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WasmPluginConfig {
    /// 最大内存（字节）。
    pub max_memory: usize,
    /// 最大执行时间（毫秒）。
    pub max_execution_time: u64,
    /// 允许的主机函数。
    pub allowed_host_functions: Vec<String>,
    /// 要暴露的环境变量。
    pub env_vars: std::collections::HashMap<String, String>,
    /// 要暴露的命令行参数。
    pub args: Vec<String>,
    /// 预打开目录。
    pub preopened_dirs: Vec<PreopenedDir>,
    /// 网络策略（替代 allow_network: bool）。
    pub network_policy: NetworkPolicy,
    /// 是否允许文件系统访问。
    pub allow_fs: bool,
}

impl Default for WasmPluginConfig {
    fn default() -> Self {
        Self {
            max_memory: 16 * 1024 * 1024, // 16 MB
            max_execution_time: 5000,     // 5 seconds
            allowed_host_functions: vec![],
            env_vars: std::collections::HashMap::new(),
            args: Vec::new(),
            preopened_dirs: vec![],
            network_policy: NetworkPolicy::default(),
            allow_fs: false,
        }
    }
}

impl WasmPluginConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_memory(mut self, max_memory: usize) -> Self {
        self.max_memory = max_memory;
        self
    }

    pub fn with_timeout(mut self, timeout_ms: u64) -> Self {
        self.max_execution_time = timeout_ms;
        self
    }

    /// 设置网络策略。
    pub fn with_network_policy(mut self, policy: NetworkPolicy) -> Self {
        self.network_policy = policy;
        self
    }

    /// 允许所有网络访问的便捷方法（向后兼容）。
    #[deprecated(note = "Use with_network_policy(NetworkPolicy::allow_all()) instead")]
    pub fn allow_network(mut self, allow: bool) -> Self {
        self.network_policy = if allow {
            NetworkPolicy::allow_all()
        } else {
            NetworkPolicy::default()
        };
        self
    }

    pub fn allow_fs(mut self, allow: bool) -> Self {
        self.allow_fs = allow;
        self
    }

    /// 此配置是否授予任何网络访问权限。
    ///
    /// 当网络策略中至少存在一个域名模式时返回 `true`。
    /// `permissions()` 据此决定加载时是否请求 `net.http` 权限。
    pub fn has_network(&self) -> bool {
        !self.network_policy.allowed_domains.is_empty()
    }

    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env_vars.insert(key.into(), value.into());
        self
    }

    pub fn preopen_dir(
        mut self,
        host_path: impl Into<String>,
        guest_path: impl Into<String>,
    ) -> Self {
        self.preopened_dirs.push(PreopenedDir {
            host_path: host_path.into(),
            guest_path: guest_path.into(),
            read_only: false,
        });
        self
    }
}

/// WASM 沙箱的预打开目录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreopenedDir {
    /// 主机文件系统路径。
    pub host_path: String,
    /// WASM 模块可见的路径。
    pub guest_path: String,
    /// 目录是否只读。
    pub read_only: bool,
}

/// WASM 插件的网络策略。
///
/// 为 WASM 模块提供细粒度的网络访问控制。
/// 支持域名白名单和端口限制。
///
/// # Example
///
/// ```rust
/// use poem_plugins::wasm::NetworkPolicy;
///
/// let policy = NetworkPolicy {
///     allowed_domains: vec!["api.openai.com".to_string(), "*.github.com".to_string()],
///     allowed_ports: vec![443, 80],
///     allow_loopback: false,
///     allow_private_ip: false,
/// };
/// ```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkPolicy {
    /// 允许的域名模式（支持通配符：*.example.com）。
    pub allowed_domains: Vec<String>,
    /// 允许的端口（为空表示允许所有端口）。
    pub allowed_ports: Vec<u16>,
    /// 是否允许访问回环地址（127.0.0.1）。
    pub allow_loopback: bool,
    /// 是否允许访问私有 IP（10.x、172.16.x、192.168.x）。
    pub allow_private_ip: bool,
}

impl Default for NetworkPolicy {
    fn default() -> Self {
        Self {
            allowed_domains: Vec::new(),
            allowed_ports: Vec::new(),
            allow_loopback: false,
            allow_private_ip: false,
        }
    }
}

impl NetworkPolicy {
    /// 创建不允许任何访问的新网络策略。
    pub fn new() -> Self {
        Self::default()
    }

    /// 允许指定域名。
    pub fn allow_domains(mut self, domains: Vec<String>) -> Self {
        self.allowed_domains = domains;
        self
    }

    /// 允许指定端口。
    pub fn allow_ports(mut self, ports: Vec<u16>) -> Self {
        self.allowed_ports = ports;
        self
    }

    /// 允许回环访问。
    pub fn allow_loopback(mut self, allow: bool) -> Self {
        self.allow_loopback = allow;
        self
    }

    /// 允许私有 IP 访问。
    pub fn allow_private_ip(mut self, allow: bool) -> Self {
        self.allow_private_ip = allow;
        self
    }

    /// 检查域名是否被允许。
    ///
    /// 支持通配符匹配：
    /// - `*.example.com` matches `api.example.com`, `www.example.com`
    /// - `example.com` matches exactly `example.com`
    pub fn is_domain_allowed(&self, domain: &str) -> bool {
        // 未指定域名时，检查是否完全启用了网络访问
        if self.allowed_domains.is_empty() {
            return false;
        }

        for pattern in &self.allowed_domains {
            if Self::domain_matches_pattern(domain, pattern) {
                return true;
            }
        }
        false
    }

    /// 检查端口是否被允许。
    pub fn is_port_allowed(&self, port: u16) -> bool {
        // 未指定端口时，对允许的域名放行所有端口
        if self.allowed_ports.is_empty() {
            return true;
        }
        self.allowed_ports.contains(&port)
    }

    /// 将域名与模式匹配（支持 * 通配符）。
    fn domain_matches_pattern(domain: &str, pattern: &str) -> bool {
        // 精确匹配
        if pattern == domain {
            return true;
        }

        // 通配符匹配（*.example.com）
        if pattern.starts_with("*.") {
            let suffix = &pattern[2..]; // Skip "*."
            if domain.ends_with(suffix) {
                // 确保这是子域名匹配（例如 *.example.com 匹配 api.example.com）
                let prefix_len = domain.len() - suffix.len();
                if prefix_len > 0 && domain.as_bytes()[prefix_len - 1] == b'.' {
                    return true;
                }
            }
        }

        false
    }

    /// 创建允许所有网络访问的策略。
    pub fn allow_all() -> Self {
        Self {
            allowed_domains: vec!["*".to_string()],
            allowed_ports: vec![],
            allow_loopback: true,
            allow_private_ip: true,
        }
    }
}

/// WASI environment configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WasiConfig {
    /// Command-line arguments.
    pub args: Vec<String>,
    /// Environment variables.
    pub env: std::collections::HashMap<String, String>,
    /// Pre-opened directories.
    pub preopened_dirs: Vec<PreopenedDir>,
    /// Capture stdout.
    pub capture_stdout: bool,
    /// Capture stderr.
    pub capture_stderr: bool,
}

impl Default for WasiConfig {
    fn default() -> Self {
        Self {
            args: vec![],
            env: std::collections::HashMap::new(),
            preopened_dirs: vec![],
            capture_stdout: true,
            capture_stderr: true,
        }
    }
}

impl WasiConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_args(mut self, args: impl IntoIterator<Item = String>) -> Self {
        self.args.extend(args);
        self
    }

    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    pub fn preopen_dir(
        mut self,
        host_path: impl Into<String>,
        guest_path: impl Into<String>,
        read_only: bool,
    ) -> Self {
        self.preopened_dirs.push(PreopenedDir {
            host_path: host_path.into(),
            guest_path: guest_path.into(),
            read_only,
        });
        self
    }

    pub fn capture_stdio(mut self, stdout: bool, stderr: bool) -> Self {
        self.capture_stdout = stdout;
        self.capture_stderr = stderr;
        self
    }

    pub fn from_plugin_config(plugin_config: &WasmPluginConfig) -> Self {
        let mut env = std::collections::HashMap::new();

        // Add plugin-specific environment variables
        for (key, value) in &plugin_config.env_vars {
            env.insert(key.clone(), value.clone());
        }

        Self {
            args: plugin_config.args.clone(),
            env,
            preopened_dirs: plugin_config.preopened_dirs.clone(),
            capture_stdout: true,
            capture_stderr: true,
        }
    }
}

/// WASI preview feature flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WasiFeature {
    /// File system access.
    FileSystem,
    /// Thread support.
    Threads,
    /// Signal handling.
    Signals,
    /// Wall and monotonic clocks.
    Clocks,
    /// Random number generation.
    Random,
    /// Environment variables.
    EnvVars,
    /// Command line arguments.
    Args,
    /// Stdio (stdin/stdout/stderr).
    Stdio,
    /// Network access.
    Network,
    /// All features.
    All,
}

/// WASM plugin instance.
pub struct WasmPlugin {
    /// Plugin ID.
    id: String,
    /// WASM module path.
    module_path: PathBuf,
    /// Plugin configuration.
    config: WasmPluginConfig,
    /// WASI configuration.
    wasi_config: WasiConfig,
    /// Plugin version.
    version: String,
    /// Tool declarations.
    tools: Vec<ToolDeclaration>,
    /// Whether the plugin is loaded.
    loaded: bool,
    /// Enabled WASI features.
    wasi_features: Vec<WasiFeature>,
    /// Host capability policy.
    host_policy: HostCapabilityPolicy,
    #[cfg(feature = "wasmtime")]
    engine: Option<wasmtime::Engine>,
    #[cfg(feature = "wasmtime")]
    module: Option<wasmtime::Module>,
}

impl WasmPlugin {
    /// Create a new WASM plugin.
    pub fn new(id: impl Into<String>, module_path: PathBuf, config: WasmPluginConfig) -> Self {
        let wasi_config = WasiConfig::from_plugin_config(&config);

        Self {
            id: id.into(),
            module_path,
            config,
            wasi_config,
            version: "0.1.0".to_string(),
            tools: Vec::new(),
            loaded: false,
            wasi_features: Vec::new(),
            host_policy: HostCapabilityPolicy::default(),
            #[cfg(feature = "wasmtime")]
            engine: None,
            #[cfg(feature = "wasmtime")]
            module: None,
        }
    }

    /// Enable specific WASI features.
    pub fn with_wasi_features(mut self, features: impl IntoIterator<Item = WasiFeature>) -> Self {
        self.wasi_features.extend(features);
        self
    }

    /// Set custom WASI configuration.
    pub fn with_wasi_config(mut self, config: WasiConfig) -> Self {
        self.wasi_config = config;
        self
    }

    /// Set the host capability policy.
    pub fn with_host_policy(mut self, policy: HostCapabilityPolicy) -> Self {
        self.host_policy = policy;
        self
    }

    /// Load the WASM module.
    pub fn load(&mut self) -> Result<(), PluginError> {
        if !self.module_path.exists() {
            return Err(PluginError::LoadFailed {
                reason: format!("WASM module not found: {:?}", self.module_path),
            });
        }
        self.compile_and_validate_module()?;

        self.loaded = true;
        Ok(())
    }

    #[cfg(feature = "wasmtime")]
    fn compile_and_validate_module(&mut self) -> Result<(), PluginError> {
        use wasmtime::{Config, Engine, ExternType, Module, ValType};

        let config = Config::new();
        let engine = Engine::new(&config).map_err(|error| PluginError::WasmContextFailed {
            reason: format!("Failed to create validation engine: {error}"),
        })?;
        let module = Module::from_file(&engine, &self.module_path).map_err(|error| {
            PluginError::WasmModuleLoadFailed {
                reason: format!("Failed to compile module: {error}"),
            }
        })?;
        for import in module.imports() {
            self.validate_import(import.module(), import.name(), &import.ty())?;
        }
        let memory_exported = module.exports().any(|export| {
            export.name() == "memory" && matches!(export.ty(), ExternType::Memory(_))
        });
        if !memory_exported {
            return Err(PluginError::WasmMemoryError {
                reason: "WASM plugin must export linear memory as `memory`".to_string(),
            });
        }
        for tool in &self.tools {
            let export = module
                .exports()
                .find(|export| export.name() == tool.name)
                .ok_or_else(|| PluginError::WasmExecutionError {
                    tool: tool.name.clone(),
                    reason: "declared tool export is missing".to_string(),
                })?;
            let ExternType::Func(function) = export.ty() else {
                return Err(PluginError::WasmExecutionError {
                    tool: tool.name.clone(),
                    reason: "declared tool export is not a function".to_string(),
                });
            };
            let parameters = function.params().collect::<Vec<_>>();
            let results = function.results().collect::<Vec<_>>();
            if !matches!(parameters.as_slice(), [ValType::I32, ValType::I32])
                || !matches!(results.as_slice(), [ValType::I32, ValType::I32])
            {
                return Err(PluginError::WasmExecutionError {
                    tool: tool.name.clone(),
                    reason: "tool export must use ABI (i32, i32) -> (i32, i32)".to_string(),
                });
            }
        }
        self.engine = Some(engine);
        self.module = Some(module);
        Ok(())
    }

    #[cfg(not(feature = "wasmtime"))]
    fn compile_and_validate_module(&mut self) -> Result<(), PluginError> {
        Err(PluginError::LoadFailed {
            reason: "embedded wasmtime runtime is disabled in this build".to_string(),
        })
    }

    #[cfg(feature = "wasmtime")]
    fn validate_import(
        &self,
        module: &str,
        name: &str,
        import_type: &wasmtime::ExternType,
    ) -> Result<(), PluginError> {
        use wasmtime::{ExternType, ValType};

        if module == "wasi_snapshot_preview1" {
            if !self.wasi_import_allowed(name) {
                return Err(PluginError::PermissionDenied);
            }
            if !matches!(import_type, ExternType::Func(_)) {
                return Err(PluginError::WasmInstantiationFailed {
                    reason: format!("WASI import is not a function: {module}::{name}"),
                });
            }
            return Ok(());
        }
        if module == HOST_MODULE {
            if !self.host_policy.has_network_access() {
                return Err(PluginError::PermissionDenied);
            }
            let ExternType::Func(function) = import_type else {
                return Err(PluginError::WasmInstantiationFailed {
                    reason: format!("host import is not a function: {module}::{name}"),
                });
            };
            let parameters = function.params().collect::<Vec<_>>();
            let results = function.results().collect::<Vec<_>>();
            let valid = match name {
                HOST_REQUEST_IMPORT => {
                    matches!(
                        parameters.as_slice(),
                        [ValType::I32, ValType::I32, ValType::I32, ValType::I32]
                    ) && matches!(results.as_slice(), [ValType::I32])
                }
                HOST_REQUIRED_CAPACITY_IMPORT => {
                    parameters.is_empty() && matches!(results.as_slice(), [ValType::I32])
                }
                _ => false,
            };
            if valid {
                return Ok(());
            }
            return Err(PluginError::WasmInstantiationFailed {
                reason: format!("unsupported host ABI import: {module}::{name}"),
            });
        }
        Err(PluginError::WasmInstantiationFailed {
            reason: format!("unsupported WASM import: {module}::{name}"),
        })
    }

    fn wasi_import_allowed(&self, name: &str) -> bool {
        let enabled = |feature| {
            self.wasi_features.contains(&WasiFeature::All) || self.wasi_features.contains(&feature)
        };
        match name {
            "args_get" | "args_sizes_get" => enabled(WasiFeature::Args),
            "environ_get" | "environ_sizes_get" => enabled(WasiFeature::EnvVars),
            "clock_res_get" | "clock_time_get" | "poll_oneoff" => enabled(WasiFeature::Clocks),
            "random_get" => enabled(WasiFeature::Random),
            "proc_exit" | "proc_raise" => enabled(WasiFeature::Signals),
            "sched_yield" => enabled(WasiFeature::Threads),
            "sock_accept" | "sock_recv" | "sock_send" | "sock_shutdown" => {
                enabled(WasiFeature::Network)
            }
            name if name.starts_with("path_") => enabled(WasiFeature::FileSystem),
            name if name.starts_with("fd_") => {
                enabled(WasiFeature::FileSystem) || enabled(WasiFeature::Stdio)
            }
            _ => false,
        }
    }

    /// Unload the WASM module.
    pub fn unload(&mut self) -> Result<(), PluginError> {
        self.loaded = false;
        #[cfg(feature = "wasmtime")]
        {
            self.engine = None;
            self.module = None;
        }
        Ok(())
    }

    /// Check if the plugin is loaded.
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// Get the plugin configuration.
    pub fn config(&self) -> &WasmPluginConfig {
        &self.config
    }

    /// Get the WASI configuration.
    pub fn wasi_config(&self) -> &WasiConfig {
        &self.wasi_config
    }

    /// Get enabled WASI features.
    pub fn wasi_features(&self) -> &[WasiFeature] {
        &self.wasi_features
    }

    /// Get the module path.
    pub fn module_path(&self) -> &PathBuf {
        &self.module_path
    }

    /// Build WASI context for execution.
    ///
    /// Creates a WASI context with configured pre-opened directories,
    /// environment variables, and network settings.
    fn build_wasi_context(&self) -> Result<WasiContext, PluginError> {
        let mut context = WasiContext::new();

        // Add pre-opened directories
        for dir in &self.wasi_config.preopened_dirs {
            context.preopened_dirs.push(PreopenedDir {
                host_path: dir.host_path.clone(),
                guest_path: dir.guest_path.clone(),
                read_only: dir.read_only,
            });
        }

        // Add environment variables
        for (key, value) in &self.wasi_config.env {
            context.env_vars.insert(key.clone(), value.clone());
        }

        // Add command-line arguments
        for arg in &self.wasi_config.args {
            context.args.push(arg.clone());
        }

        // Configure network
        context.network_policy = self.config.network_policy.clone();

        Ok(context)
    }

    #[cfg(feature = "wasmtime")]
    fn build_wasi_p1_context(
        &self,
        context: &WasiContext,
    ) -> Result<wasmtime_wasi::preview1::WasiP1Ctx, PluginError> {
        use wasmtime_wasi::{DirPerms, FilePerms, WasiCtxBuilder};

        let mut builder = WasiCtxBuilder::new();
        if self.wasi_features.contains(&WasiFeature::Stdio)
            || self.wasi_features.contains(&WasiFeature::All)
        {
            if self.wasi_config.capture_stdout {
                builder.stdout(wasmtime_wasi::pipe::MemoryOutputPipe::new(1024 * 1024));
            } else {
                builder.inherit_stdout();
            }
            if self.wasi_config.capture_stderr {
                builder.stderr(wasmtime_wasi::pipe::MemoryOutputPipe::new(1024 * 1024));
            } else {
                builder.inherit_stderr();
            }
        }
        if self.wasi_features.contains(&WasiFeature::EnvVars)
            || self.wasi_features.contains(&WasiFeature::All)
        {
            for (key, value) in &context.env_vars {
                builder.env(key, value);
            }
        }
        if self.wasi_features.contains(&WasiFeature::Args)
            || self.wasi_features.contains(&WasiFeature::All)
        {
            builder.args(&context.args);
        }
        if self.wasi_features.contains(&WasiFeature::FileSystem)
            || self.wasi_features.contains(&WasiFeature::All)
        {
            for directory in &context.preopened_dirs {
                let metadata = std::fs::metadata(&directory.host_path).map_err(|error| {
                    PluginError::WasmContextFailed {
                        reason: format!(
                            "failed to inspect preopened directory {}: {error}",
                            directory.host_path
                        ),
                    }
                })?;
                if !metadata.is_dir() {
                    return Err(PluginError::WasmContextFailed {
                        reason: format!(
                            "preopened path is not a directory: {}",
                            directory.host_path
                        ),
                    });
                }
                let (dir_perms, file_perms) = if directory.read_only {
                    (DirPerms::READ, FilePerms::READ)
                } else {
                    (DirPerms::all(), FilePerms::all())
                };
                builder
                    .preopened_dir(
                        &directory.host_path,
                        &directory.guest_path,
                        dir_perms,
                        file_perms,
                    )
                    .map_err(|error| PluginError::WasmContextFailed {
                        reason: format!(
                            "failed to preopen {} as {}: {error}",
                            directory.host_path, directory.guest_path
                        ),
                    })?;
            }
        }
        if self.wasi_features.contains(&WasiFeature::Network)
            || self.wasi_features.contains(&WasiFeature::All)
        {
            let policy = self.host_policy.clone();
            builder.socket_addr_check(move |address, _use_| {
                let allowed = policy.authorize_socket(address);
                Box::pin(async move { allowed })
            });
            builder.allow_ip_name_lookup(false);
        }
        Ok(builder.build_p1())
    }

    /// Real WASM execution using wasmtime.
    ///
    /// This implementation uses wasmtime to:
    /// 1. Create an Engine with memory limits
    /// 2. Load and compile the Module
    /// 3. Create a Store with WASI context
    /// 4. Instantiate and call the exported function
    fn execute_wasm_real(
        &self,
        tool_name: &str,
        args_json: &str,
        wasi_context: &WasiContext,
    ) -> Result<ToolExecutionResult, PluginError> {
        if !self.config.allow_fs && !wasi_context.preopened_dirs.is_empty() {
            return Err(PluginError::PermissionDenied);
        }
        // Network policy check: if plugin attempts network but no domains are allowed, deny
        // (network_policy.allowed_domains being empty means no network access)
        // The actual per-domain enforcement happens in the network interceptor
        #[cfg(feature = "wasmtime")]
        {
            let (host_policy, _authorization_lease) =
                self.host_policy.worker_snapshot().map_err(|reason| {
                    PluginError::ExecutionFailed {
                        reason: format!("Cannot bind live worker network authority: {reason}"),
                    }
                })?;
            execute_wasm_in_worker(
                self.module_path.clone(),
                self.config.clone(),
                self.wasi_config.clone(),
                self.wasi_features.clone(),
                host_policy,
                tool_name.to_string(),
                args_json.as_bytes().to_vec(),
            )
        }
        #[cfg(not(feature = "wasmtime"))]
        {
            let _ = (args_json, wasi_context);
            Err(PluginError::WasmExecutionError {
                tool: tool_name.to_string(),
                reason: "embedded wasmtime runtime is disabled in this build".to_string(),
            })
        }
    }
}

#[cfg(feature = "wasmtime")]
fn execute_wasm_in_worker(
    module_path: PathBuf,
    config: WasmPluginConfig,
    wasi_config: WasiConfig,
    wasi_features: Vec<WasiFeature>,
    host_policy: crate::host::HostCapabilitySnapshot,
    tool_name: String,
    args_bytes: Vec<u8>,
) -> Result<ToolExecutionResult, PluginError> {
    use std::io::Write as _;
    use std::process::{Command, Stdio};
    #[cfg(not(windows))]
    use wait_timeout::ChildExt as _;

    let timeout_policy = crate::timeout_executor::WasmTimeoutConfig::from_plugin_config(&config);
    let timeout = timeout_policy.normalized_timeout(None);
    // The Windows worker has no network, including loopback access to the
    // authorization broker. Preserve import declarations but remove the broker
    // capability so network calls fail closed immediately instead of hanging.
    #[cfg(windows)]
    let host_policy = HostCapabilityPolicy::from_snapshot(host_policy).snapshot();
    let request = PluginWorkerRequest {
        module_path,
        config,
        wasi_config,
        wasi_features,
        host_policy,
        tool_name,
        args_bytes,
    };
    #[cfg(windows)]
    let filesystem = {
        let mut filesystem = poem_sandbox::FsPolicy {
            level: poem_sandbox::FsAccessLevel::ReadWrite,
            readable_roots: vec![request.module_path.to_string_lossy().into_owned()],
            writable_roots: vec![],
        };
        for directory in &request.wasi_config.preopened_dirs {
            let roots = if directory.read_only {
                &mut filesystem.readable_roots
            } else {
                &mut filesystem.writable_roots
            };
            roots.push(directory.host_path.clone());
        }
        filesystem
    };
    let request_bytes =
        encode_plugin_worker_message(&PluginWorkerEnvelope::new(request), "request")
            .map_err(|reason| PluginError::ExecutionFailed { reason })?;
    let worker_workspace = tempfile::tempdir().map_err(|error| PluginError::ExecutionFailed {
        reason: error.to_string(),
    })?;
    let mut request_file =
        tempfile::NamedTempFile::new_in(worker_workspace.path()).map_err(|error| {
            PluginError::ExecutionFailed {
                reason: format!("failed to create plugin worker request file: {error}"),
            }
        })?;
    request_file
        .write_all(&request_bytes)
        .map_err(|error| PluginError::ExecutionFailed {
            reason: format!("failed to encode plugin worker request: {error}"),
        })?;
    request_file
        .flush()
        .map_err(|error| PluginError::ExecutionFailed {
            reason: format!("failed to flush plugin worker request: {error}"),
        })?;
    let response_file =
        tempfile::NamedTempFile::new_in(worker_workspace.path()).map_err(|error| {
            PluginError::ExecutionFailed {
                reason: format!("failed to create plugin worker response file: {error}"),
            }
        })?;
    let (executable, worker_mode) = plugin_host_command()?;
    let mut command = Command::new(&executable);
    match worker_mode {
        PluginHostMode::DedicatedBinary => {}
        PluginHostMode::ApplicationWorker => {
            command.arg("--poem-plugin-host-worker");
        }
        PluginHostMode::UnitTestWorker => {
            command.args([
                "--exact",
                "wasm::tests::plugin_host_worker_entry",
                "--nocapture",
            ]);
        }
    }
    if !matches!(worker_mode, PluginHostMode::UnitTestWorker) {
        command
            .arg("--request")
            .arg(request_file.path())
            .arg("--response")
            .arg(response_file.path());
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_clear();
    configure_plugin_worker_environment(&mut command);
    if matches!(worker_mode, PluginHostMode::UnitTestWorker) {
        command
            .env("POEM_PLUGIN_TEST_REQUEST", request_file.path())
            .env("POEM_PLUGIN_TEST_RESPONSE", response_file.path());
    }
    #[cfg(windows)]
    let mut child = {
        let mut filesystem = filesystem;
        let worker_root = worker_workspace.path().to_string_lossy().into_owned();
        filesystem.readable_roots.push(worker_root.clone());
        filesystem.writable_roots.push(worker_root);
        let mut launch = poem_sandbox::WindowsLaunchRequest::new(&executable)
            .with_args(command.get_args())
            .with_cwd(worker_workspace.path())
            .with_inherit_environment(false)
            .with_env(
                command
                    .get_envs()
                    .filter_map(|(name, value)| value.map(|value| (name, value))),
            );
        launch.max_job_memory_bytes = 0;
        launch.cpu_time_limit_ms = 0;
        let mut child =
            poem_sandbox::windows_stdio_sandbox::WindowsWorkspaceProcess::spawn(launch, filesystem)
                .map_err(|reason| PluginError::ExecutionFailed { reason })?;
        for mut stream in [child.stdout.take(), child.stderr.take()]
            .into_iter()
            .flatten()
        {
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut stream, &mut std::io::sink());
            });
        }
        child
    };
    #[cfg(not(windows))]
    let mut child = command
        .spawn()
        .map_err(|error| PluginError::ExecutionFailed {
            reason: format!(
                "failed to start plugin host {}: {error}",
                executable.display()
            ),
        })?;
    let waited = child.wait_timeout(timeout);
    // Enforce the timeout on the entire worker tree, including descendants
    // that inherited handles after the primary worker exited.
    let status = finish_plugin_host_wait(&mut child, waited)?;
    if !status.success() {
        return Err(PluginError::ExecutionFailed {
            reason: format!("plugin host terminated abnormally: {status}"),
        });
    }
    let response_reader = std::fs::File::open(response_file.path()).map_err(|error| {
        PluginError::ExecutionFailed {
            reason: format!("failed to read plugin worker response: {error}"),
        }
    })?;
    let response_bytes = read_plugin_worker_message(response_reader, "response")
        .map_err(|reason| PluginError::ExecutionFailed { reason })?;
    let response: PluginWorkerResponse =
        serde_json::from_slice(&response_bytes).map_err(|error| PluginError::ExecutionFailed {
            reason: format!("failed to decode plugin worker response: {error}"),
        })?;
    if response.protocol_version != 2 {
        return Err(PluginError::ExecutionFailed {
            reason: "Plugin worker response protocol does not match the host".into(),
        });
    }
    response.result
}

#[cfg(all(feature = "wasmtime", windows))]
fn configure_plugin_worker_environment(command: &mut std::process::Command) {
    for name in ["SystemRoot", "WINDIR"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
}

#[cfg(feature = "wasmtime")]
fn finish_plugin_host_wait(
    #[cfg(not(windows))] child: &mut std::process::Child,
    #[cfg(windows)] child: &mut poem_sandbox::windows_stdio_sandbox::WindowsWorkspaceProcess,
    waited: std::io::Result<Option<std::process::ExitStatus>>,
) -> Result<std::process::ExitStatus, PluginError> {
    match waited {
        Ok(Some(status)) => Ok(status),
        failure => {
            // Dropping std::process::Child does not terminate the worker.
            // Reap it on wait errors as well as the normal timeout path.
            let _ = child.kill();
            #[cfg(not(windows))]
            let _ = child.wait();
            #[cfg(windows)]
            let _ = child.wait_blocking();
            match failure {
                Ok(None) => Err(PluginError::TimedOut),
                Err(error) => Err(PluginError::ExecutionFailed {
                    reason: format!("failed to wait for plugin host: {error}"),
                }),
                Ok(Some(_)) => unreachable!(),
            }
        }
    }
}

#[cfg(all(feature = "wasmtime", not(windows)))]
fn configure_plugin_worker_environment(_command: &mut std::process::Command) {}

#[cfg(feature = "wasmtime")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PluginHostMode {
    DedicatedBinary,
    ApplicationWorker,
    UnitTestWorker,
}

#[cfg(feature = "wasmtime")]
fn plugin_host_command() -> Result<(PathBuf, PluginHostMode), PluginError> {
    let binary_name = if cfg!(windows) {
        "poem-plugin-host.exe"
    } else {
        "poem-plugin-host"
    };
    let mut candidates = Vec::new();
    if let Some(cargo_binary) = std::env::var_os("CARGO_BIN_EXE_poem-plugin-host") {
        candidates.push(PathBuf::from(cargo_binary));
    }
    let current_executable = std::env::current_exe().ok();
    // Unit tests must exercise their freshly compiled worker implementation,
    // never an unrelated or stale dedicated host found beside the target dir.
    #[cfg(test)]
    if let Some(current) = current_executable.as_ref()
        && current
            .file_stem()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("poem_plugins-"))
    {
        return Ok((current.clone(), PluginHostMode::UnitTestWorker));
    }
    if let Some(current) = current_executable.as_ref()
        && let Some(directory) = current.parent()
    {
        candidates.push(directory.join(binary_name));
        if let Some(parent) = directory.parent() {
            candidates.push(parent.join(binary_name));
        }
    }
    candidates
        .into_iter()
        .find(|candidate| candidate.is_file())
        .map(|path| (path, PluginHostMode::DedicatedBinary))
        .or_else(|| {
            current_executable.map(|path| {
                let is_unit_test = path
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("poem_plugins-"));
                (
                    path,
                    if is_unit_test {
                        PluginHostMode::UnitTestWorker
                    } else {
                        PluginHostMode::ApplicationWorker
                    },
                )
            })
        })
        .ok_or_else(|| PluginError::ExecutionFailed {
            reason: "failed to locate the plugin host executable".to_string(),
        })
}

#[cfg(feature = "wasmtime")]
#[derive(Serialize, Deserialize)]
struct PluginWorkerRequest {
    module_path: PathBuf,
    config: WasmPluginConfig,
    wasi_config: WasiConfig,
    wasi_features: Vec<WasiFeature>,
    host_policy: crate::host::HostCapabilitySnapshot,
    tool_name: String,
    args_bytes: Vec<u8>,
}

/// The nested shape deliberately cannot be parsed by the old worker request
/// schema. Merely adding an optional field would let old workers silently drop
/// the live authorization broker and execute with historical static authority.
#[cfg(feature = "wasmtime")]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PluginWorkerEnvelope {
    protocol_version: u32,
    request: PluginWorkerRequest,
}
#[cfg(feature = "wasmtime")]
impl PluginWorkerEnvelope {
    fn new(request: PluginWorkerRequest) -> Self {
        Self {
            protocol_version: 2,
            request,
        }
    }
}

#[cfg(feature = "wasmtime")]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PluginWorkerResponse {
    protocol_version: u32,
    result: Result<ToolExecutionResult, PluginError>,
}

#[cfg(feature = "wasmtime")]
fn read_plugin_worker_request(reader: impl std::io::Read) -> Result<Vec<u8>, String> {
    read_plugin_worker_message(reader, "request")
}

#[cfg(feature = "wasmtime")]
fn read_plugin_worker_message(reader: impl std::io::Read, kind: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    const LIMIT: u64 = 4 * 1024 * 1024;
    let mut bytes = Vec::new();
    reader
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err(format!("plugin worker {kind} exceeds 4 MiB"));
    }
    Ok(bytes)
}

#[cfg(feature = "wasmtime")]
fn encode_plugin_worker_response(value: &impl Serialize) -> Result<Vec<u8>, String> {
    encode_plugin_worker_message(value, "response")
}

#[cfg(feature = "wasmtime")]
fn encode_plugin_worker_message(
    value: &impl Serialize,
    kind: &'static str,
) -> Result<Vec<u8>, String> {
    struct BoundedJson {
        bytes: Vec<u8>,
        kind: &'static str,
    }
    impl std::io::Write for BoundedJson {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > (4 * 1024 * 1024usize).saturating_sub(self.bytes.len()) {
                return Err(std::io::Error::other(format!(
                    "plugin worker {} exceeds 4 MiB",
                    self.kind
                )));
            }
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut output = BoundedJson {
        bytes: Vec::new(),
        kind,
    };
    serde_json::to_writer(&mut output, value).map_err(|error| error.to_string())?;
    Ok(output.bytes)
}

#[cfg(feature = "wasmtime")]
pub fn run_plugin_host_worker(
    request_path: &PathBuf,
    response_path: &PathBuf,
) -> Result<(), String> {
    let request_bytes = read_plugin_worker_request(
        std::fs::File::open(request_path).map_err(|error| error.to_string())?,
    )?;
    let envelope: PluginWorkerEnvelope =
        serde_json::from_slice(&request_bytes).map_err(|error| error.to_string())?;
    if envelope.protocol_version != 2 {
        return Err("Unsupported plugin worker protocol; rebuild the matching plugin host".into());
    }
    let response = PluginWorkerResponse {
        protocol_version: 2,
        result: execute_wasm_worker_request(envelope.request),
    };
    let response = encode_plugin_worker_response(&response)?;
    std::fs::write(response_path, response).map_err(|error| error.to_string())
}

#[cfg(feature = "wasmtime")]
pub fn run_plugin_host_worker_from_process_args() -> Option<Result<(), String>> {
    let mut arguments = std::env::args_os().skip(1);
    if arguments.next()?.to_string_lossy() != "--poem-plugin-host-worker" {
        return None;
    }
    let mut request = None;
    let mut response = None;
    while let Some(argument) = arguments.next() {
        match argument.to_string_lossy().as_ref() {
            "--request" => request = arguments.next().map(PathBuf::from),
            "--response" => response = arguments.next().map(PathBuf::from),
            other => return Some(Err(format!("invalid plugin host argument: {other}"))),
        }
    }
    Some(match (request, response) {
        (Some(request), Some(response)) => run_plugin_host_worker(&request, &response),
        _ => Err("plugin host worker requires --request and --response".to_string()),
    })
}

#[cfg(feature = "wasmtime")]
fn execute_wasm_worker_request(
    request: PluginWorkerRequest,
) -> Result<ToolExecutionResult, PluginError> {
    use wasmtime::{Config, Engine, Linker, Module, Store, StoreLimitsBuilder};
    use wasmtime_wasi::preview1;

    let engine = Engine::new(&Config::new()).map_err(|error| PluginError::WasmContextFailed {
        reason: format!("failed to create worker engine: {error}"),
    })?;
    let module = Module::from_file(&engine, &request.module_path).map_err(|error| {
        PluginError::WasmModuleLoadFailed {
            reason: format!("failed to compile worker module: {error}"),
        }
    })?;
    let plugin = WasmPlugin::new(
        "isolated-worker",
        request.module_path,
        request.config.clone(),
    )
    .with_wasi_config(request.wasi_config)
    .with_wasi_features(request.wasi_features)
    .with_host_policy(HostCapabilityPolicy::from_snapshot(request.host_policy));
    let wasi_context = plugin.build_wasi_context()?;
    let wasi = plugin.build_wasi_p1_context(&wasi_context)?;
    let timeout_policy =
        crate::timeout_executor::WasmTimeoutConfig::from_plugin_config(&request.config);
    let memory_limit =
        timeout_policy
            .enforced_memory_limit()
            .ok_or_else(|| PluginError::WasmContextFailed {
                reason: "WASM worker memory enforcement cannot be disabled".to_string(),
            })?;
    let limits = StoreLimitsBuilder::new()
        .memory_size(memory_limit)
        .table_elements(10_000)
        .instances(1)
        .tables(4)
        .memories(2)
        .build();
    let mut store = Store::new(
        &engine,
        PluginStoreState {
            wasi,
            limits,
            host_policy: plugin.host_policy,
            required_capacity: 0,
        },
    );
    store.limiter(|state| &mut state.limits);
    let mut linker = Linker::new(&engine);
    preview1::add_to_linker_sync(&mut linker, |state: &mut PluginStoreState| &mut state.wasi)
        .map_err(|error| PluginError::WasmContextFailed {
            reason: format!("failed to link worker WASI Preview1: {error}"),
        })?;
    add_poem_host_functions(&mut linker)?;
    let instance = linker.instantiate(&mut store, &module).map_err(|error| {
        PluginError::WasmInstantiationFailed {
            reason: format!("failed to instantiate worker module: {error}"),
        }
    })?;
    let func = instance
        .get_func(&mut store, &request.tool_name)
        .ok_or_else(|| PluginError::WasmExecutionError {
            tool: request.tool_name.clone(),
            reason: format!("Function '{}' not found in module", request.tool_name),
        })?;
    let memory =
        instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| PluginError::WasmMemoryError {
                reason: "No exported memory".to_string(),
            })?;
    let args_len =
        u32::try_from(request.args_bytes.len()).map_err(|_| PluginError::InvalidInput {
            reason: "plugin arguments exceed the WASM ABI length limit".to_string(),
        })?;
    if request.args_bytes.len() > memory.data_size(&store) {
        let missing = request.args_bytes.len() - memory.data_size(&store);
        memory
            .grow(&mut store, missing.div_ceil(65_536) as u64)
            .map_err(|error| PluginError::WasmMemoryError {
                reason: format!("failed to grow worker memory: {error}"),
            })?;
    }
    memory
        .write(&mut store, 0, &request.args_bytes)
        .map_err(|error| PluginError::WasmMemoryError {
            reason: format!("failed to write worker arguments: {error}"),
        })?;
    let func = func
        .typed::<(i32, i32), (i32, i32)>(&store)
        .map_err(|error| PluginError::WasmExecutionError {
            tool: request.tool_name.clone(),
            reason: format!("invalid worker tool ABI: {error}"),
        })?;
    let (result_ptr, result_len) =
        func.call(&mut store, (0, args_len as i32))
            .map_err(|error| PluginError::WasmExecutionError {
                tool: request.tool_name.clone(),
                reason: format!("worker execution failed: {error}"),
            })?;
    if result_ptr < 0 || result_len < 0 {
        return Err(PluginError::WasmMemoryError {
            reason: "Tool returned a negative result pointer or length".to_string(),
        });
    }
    let start = result_ptr as usize;
    let end =
        start
            .checked_add(result_len as usize)
            .ok_or_else(|| PluginError::WasmMemoryError {
                reason: "Tool result range overflow".to_string(),
            })?;
    let result_bytes =
        memory
            .data(&store)
            .get(start..end)
            .ok_or_else(|| PluginError::WasmMemoryError {
                reason: "Tool result points outside exported memory".to_string(),
            })?;
    let result =
        std::str::from_utf8(result_bytes).map_err(|error| PluginError::WasmExecutionError {
            tool: request.tool_name,
            reason: format!("Tool result is not valid UTF-8: {error}"),
        })?;
    Ok(ToolExecutionResult::ok(result.to_string()))
}

#[cfg(feature = "wasmtime")]
struct PluginStoreState {
    wasi: wasmtime_wasi::preview1::WasiP1Ctx,
    limits: wasmtime::StoreLimits,
    host_policy: HostCapabilityPolicy,
    required_capacity: usize,
}

#[cfg(feature = "wasmtime")]
fn add_poem_host_functions(
    linker: &mut wasmtime::Linker<PluginStoreState>,
) -> Result<(), PluginError> {
    use wasmtime::{Caller, Extern};

    linker
        .func_wrap(
            HOST_MODULE,
            HOST_REQUEST_IMPORT,
            |mut caller: Caller<'_, PluginStoreState>,
             request_ptr: i32,
             request_len: i32,
             response_ptr: i32,
             response_capacity: i32|
             -> i32 {
                if request_ptr < 0 || request_len < 0 || response_ptr < 0 || response_capacity < 0 {
                    return crate::host::HOST_ERROR_INVALID_REQUEST;
                }
                let Some(Extern::Memory(memory)) = caller.get_export("memory") else {
                    return crate::host::HOST_ERROR_EXECUTION;
                };
                let request_start = request_ptr as usize;
                let Some(request_end) = request_start.checked_add(request_len as usize) else {
                    return crate::host::HOST_ERROR_INVALID_REQUEST;
                };
                let request = match memory.data(&caller).get(request_start..request_end) {
                    Some(request) => request.to_vec(),
                    None => return crate::host::HOST_ERROR_INVALID_REQUEST,
                };
                let policy = caller.data().host_policy.clone();
                let (return_code, response) = match policy.execute_request(&request) {
                    Ok(response) => {
                        let length = i32::try_from(response.len())
                            .unwrap_or(crate::host::HOST_ERROR_EXECUTION);
                        (length, response)
                    }
                    Err(error) => (error.return_code(), error.response_bytes()),
                };
                caller.data_mut().required_capacity = response.len();
                if response.len() > response_capacity as usize {
                    return HOST_ERROR_BUFFER_TOO_SMALL;
                }
                if memory
                    .write(&mut caller, response_ptr as usize, &response)
                    .is_err()
                {
                    return crate::host::HOST_ERROR_EXECUTION;
                }
                return_code
            },
        )
        .map_err(|error| PluginError::WasmContextFailed {
            reason: format!("failed to link {HOST_MODULE}::{HOST_REQUEST_IMPORT}: {error}"),
        })?;
    linker
        .func_wrap(
            HOST_MODULE,
            HOST_REQUIRED_CAPACITY_IMPORT,
            |caller: Caller<'_, PluginStoreState>| -> i32 {
                i32::try_from(caller.data().required_capacity).unwrap_or(i32::MAX)
            },
        )
        .map_err(|error| PluginError::WasmContextFailed {
            reason: format!(
                "failed to link {HOST_MODULE}::{HOST_REQUIRED_CAPACITY_IMPORT}: {error}"
            ),
        })?;
    Ok(())
}

/// WASI context for execution.
#[derive(Debug, Clone)]
struct WasiContext {
    /// Pre-opened directories.
    preopened_dirs: Vec<PreopenedDir>,
    /// Environment variables.
    env_vars: std::collections::HashMap<String, String>,
    /// Command-line arguments.
    args: Vec<String>,
    /// Network policy.
    network_policy: NetworkPolicy,
}

impl WasiContext {
    fn new() -> Self {
        Self {
            preopened_dirs: Vec::new(),
            env_vars: std::collections::HashMap::new(),
            args: Vec::new(),
            network_policy: NetworkPolicy::default(),
        }
    }

    /// Check if network access is allowed at all.
    #[allow(dead_code)]
    fn is_network_allowed(&self) -> bool {
        !self.network_policy.allowed_domains.is_empty()
    }
}

impl Plugin for WasmPlugin {
    fn name(&self) -> &str {
        &self.id
    }

    fn version(&self) -> &str {
        &self.version
    }

    fn tools(&self) -> Vec<ToolDeclaration> {
        self.tools.clone()
    }

    fn permissions(&self) -> Vec<PermissionRequest> {
        let mut perms = vec![PermissionRequest::new(
            "wasm.runtime",
            "WASM plugin runtime access",
            false,
        )];

        // Add WASI feature permissions
        for feature in &self.wasi_features {
            match feature {
                WasiFeature::FileSystem => {
                    perms.push(PermissionRequest::new(
                        "wasi.fs",
                        "WASI file system access",
                        true,
                    ));
                }
                WasiFeature::EnvVars => {
                    perms.push(PermissionRequest::new(
                        "wasi.env",
                        "WASI environment variables",
                        false,
                    ));
                }
                WasiFeature::Args => {
                    perms.push(PermissionRequest::new(
                        "wasi.args",
                        "WASI command line arguments",
                        false,
                    ));
                }
                WasiFeature::Stdio => {
                    perms.push(PermissionRequest::new(
                        "wasi.stdio",
                        "WASI standard I/O",
                        false,
                    ));
                }
                WasiFeature::Network => {
                    perms.push(PermissionRequest::new(
                        "wasi.network",
                        "WASI network access",
                        true,
                    ));
                }
                WasiFeature::Clocks => {
                    perms.push(PermissionRequest::new(
                        "wasi.clocks",
                        "WASI clock access",
                        false,
                    ));
                }
                _ => {}
            }
        }

        if self.config.has_network() {
            perms.push(PermissionRequest::new(
                "net.http",
                "Network HTTP access",
                true,
            ));
        }

        if self.config.allow_fs {
            perms.push(PermissionRequest::new(
                "fs.read",
                "File system read access",
                true,
            ));
            perms.push(PermissionRequest::new(
                "fs.write",
                "File system write access",
                true,
            ));
        }

        perms
    }

    fn on_load(&mut self) -> Result<(), PluginError> {
        self.load()
    }

    fn on_unload(&mut self) -> Result<(), PluginError> {
        self.unload()
    }

    fn execute_tool(
        &self,
        tool_name: &str,
        arguments: &BTreeMap<String, String>,
    ) -> Result<ToolExecutionResult, PluginError> {
        if !self.loaded {
            return Err(PluginError::ExecutionFailed {
                reason: format!("Plugin {} not loaded", self.id),
            });
        }

        // Build WASI context
        let wasi_context = self.build_wasi_context()?;

        // Serialize arguments to JSON
        let args_json =
            serde_json::to_string(arguments).map_err(|e| PluginError::ExecutionFailed {
                reason: format!("Failed to serialize arguments: {}", e),
            })?;

        // Execute WASM module with the tool
        // Check module exists
        if !self.module_path.exists() {
            return Err(PluginError::WasmModuleLoadFailed {
                reason: format!("Module not found: {}", self.module_path.display()),
            });
        }

        // 检查工具是否已声明
        let tool_declared = self.tools.iter().any(|t| t.name == tool_name);
        if !tool_declared {
            return Err(PluginError::WasmExecutionError {
                tool: tool_name.to_string(),
                reason: format!("Tool '{}' not declared in plugin", tool_name),
            });
        }

        // Execute WASM using real implementation
        let result = self.execute_wasm_real(tool_name, &args_json, &wasi_context)?;

        Ok(result)
    }
}

/// WASM plugin builder.
pub struct WasmPluginBuilder {
    id: String,
    module_path: Option<PathBuf>,
    config: WasmPluginConfig,
    version: Option<String>,
    tools: Vec<ToolDeclaration>,
    wasi_features: Vec<WasiFeature>,
    host_policy: HostCapabilityPolicy,
}

impl WasmPluginBuilder {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            module_path: None,
            config: WasmPluginConfig::default(),
            version: None,
            tools: Vec::new(),
            wasi_features: Vec::new(),
            host_policy: HostCapabilityPolicy::default(),
        }
    }

    pub fn module(mut self, path: impl Into<PathBuf>) -> Self {
        self.module_path = Some(path.into());
        self
    }

    pub fn config(mut self, config: WasmPluginConfig) -> Self {
        self.config = config;
        self
    }

    pub fn version(mut self, version: impl Into<String>) -> Self {
        self.version = Some(version.into());
        self
    }

    pub fn tool(mut self, tool: ToolDeclaration) -> Self {
        self.tools.push(tool);
        self
    }

    pub fn wasi_features(mut self, features: impl IntoIterator<Item = WasiFeature>) -> Self {
        self.wasi_features.extend(features);
        self
    }

    pub fn host_policy(mut self, policy: HostCapabilityPolicy) -> Self {
        self.host_policy = policy;
        self
    }

    pub fn build(self) -> Result<WasmPlugin, PluginError> {
        let module_path = self.module_path.ok_or_else(|| PluginError::InvalidInput {
            reason: "Module path not specified".to_string(),
        })?;

        let mut plugin = WasmPlugin::new(&self.id, module_path, self.config);

        if let Some(version) = self.version {
            plugin.version = version;
        }

        plugin.tools = self.tools;
        plugin.wasi_features.extend(self.wasi_features);
        plugin.host_policy = self.host_policy;

        Ok(plugin)
    }
}

/// WASM runtime for managing multiple plugins.
pub struct WasmRuntime {
    /// Loaded plugins.
    plugins: Arc<
        std::sync::RwLock<std::collections::HashMap<String, Arc<std::sync::Mutex<WasmPlugin>>>>,
    >,
    /// Default configuration.
    default_config: WasmPluginConfig,
}

impl WasmRuntime {
    /// Create a new WASM runtime.
    pub fn new() -> Result<Self, PluginError> {
        Ok(Self {
            plugins: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
            default_config: WasmPluginConfig::default(),
        })
    }

    /// Set default configuration.
    pub fn with_default_config(mut self, config: WasmPluginConfig) -> Self {
        self.default_config = config;
        self
    }

    /// Load a WASM plugin.
    pub fn load_plugin(
        &self,
        id: impl Into<String>,
        path: PathBuf,
    ) -> Result<Arc<std::sync::Mutex<WasmPlugin>>, PluginError> {
        let id = id.into();
        let mut plugin = WasmPlugin::new(&id, path, self.default_config.clone());
        plugin.load()?;

        let plugin = Arc::new(std::sync::Mutex::new(plugin));

        let mut plugins = self.plugins.write().map_err(|_| PluginError::LoadFailed {
            reason: "Failed to acquire write lock".to_string(),
        })?;
        plugins.insert(id, plugin.clone());

        Ok(plugin)
    }

    /// Unload a WASM plugin.
    pub fn unload_plugin(&self, id: &str) -> Result<(), PluginError> {
        let mut plugins = self.plugins.write().map_err(|_| PluginError::LoadFailed {
            reason: "Failed to acquire write lock".to_string(),
        })?;

        if let Some(plugin) = plugins.remove(id) {
            let mut plugin = plugin.lock().map_err(|_| PluginError::LoadFailed {
                reason: "Failed to lock plugin".to_string(),
            })?;
            plugin.unload()?;
        }

        Ok(())
    }

    /// Get a loaded plugin.
    pub fn get_plugin(&self, id: &str) -> Option<Arc<std::sync::Mutex<WasmPlugin>>> {
        let plugins = self.plugins.read().ok()?;
        plugins.get(id).cloned()
    }

    /// List all loaded plugins.
    pub fn list_plugins(&self) -> Vec<String> {
        let plugins = self.plugins.read().ok();
        plugins
            .map(|p| p.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// Execute a tool in a plugin.
    pub fn execute_tool(
        &self,
        plugin_id: &str,
        tool_name: &str,
        arguments: &BTreeMap<String, String>,
    ) -> Result<ToolExecutionResult, PluginError> {
        let plugins = self
            .plugins
            .read()
            .map_err(|_| PluginError::ExecutionFailed {
                reason: "Failed to acquire read lock".to_string(),
            })?;

        let plugin = plugins
            .get(plugin_id)
            .ok_or_else(|| PluginError::NotFound {
                plugin_id: plugin_id.to_string(),
            })?;

        let plugin = plugin.lock().map_err(|_| PluginError::ExecutionFailed {
            reason: "Failed to lock plugin".to_string(),
        })?;

        plugin.execute_tool(tool_name, arguments)
    }
}

impl Default for WasmRuntime {
    fn default() -> Self {
        Self {
            plugins: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
            default_config: WasmPluginConfig::default(),
        }
    }
}

#[cfg(all(test, feature = "wasmtime"))]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};
    use std::net::{SocketAddr, TcpListener};

    #[cfg(windows)]
    fn execute_guest_with_host_network(plugin: &WasmPlugin, tool: &str) -> ToolExecutionResult {
        // Exercise the host ABI and its live authority separately from the
        // Windows worker's default zero-network process boundary.
        let (host_policy, _lease) = plugin.host_policy.worker_snapshot().unwrap();
        execute_wasm_worker_request(PluginWorkerRequest {
            module_path: plugin.module_path.clone(),
            config: plugin.config.clone(),
            wasi_config: plugin.wasi_config.clone(),
            wasi_features: plugin.wasi_features.clone(),
            host_policy,
            tool_name: tool.into(),
            args_bytes: b"{}".to_vec(),
        })
        .unwrap()
    }

    #[test]
    fn worker_protocol_cannot_silently_fall_back_to_legacy_static_authority() {
        let request = PluginWorkerRequest {
            module_path: PathBuf::from("must-not-execute.wasm"),
            config: WasmPluginConfig::default(),
            wasi_config: WasiConfig::default(),
            wasi_features: vec![],
            host_policy: HostCapabilityPolicy::default().snapshot(),
            tool_name: "unused".into(),
            args_bytes: vec![],
        };
        let raw_legacy = serde_json::to_vec(&request).unwrap();
        let envelope = serde_json::to_vec(&PluginWorkerEnvelope::new(request)).unwrap();
        // Historical binaries expect the bare request and must fail before
        // dispatch rather than ignore fields that carry live host authority.
        assert!(serde_json::from_slice::<PluginWorkerRequest>(&envelope).is_err());
        assert!(serde_json::from_slice::<PluginWorkerEnvelope>(&raw_legacy).is_err());
        let mut old_response = serde_json::to_value(PluginWorkerResponse {
            protocol_version: 2,
            result: Err(PluginError::Cancelled),
        })
        .unwrap();
        old_response
            .as_object_mut()
            .unwrap()
            .remove("protocolVersion");
        assert!(serde_json::from_value::<PluginWorkerResponse>(old_response).is_err());
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("legacy.json");
        let output = directory.path().join("response.json");
        std::fs::write(&input, raw_legacy).unwrap();
        assert!(run_plugin_host_worker(&input, &output).is_err());
        assert!(!output.exists());
        let (_, mode) = plugin_host_command().unwrap();
        assert_eq!(mode, PluginHostMode::UnitTestWorker);
    }

    #[test]
    #[ignore = "set POEM_GUI_WORKER_TEST_EXE to a built GUI executable with its runtime DLLs"]
    fn gui_executable_dispatches_wasm_worker_without_starting_tauri() {
        let executable = std::env::var_os("POEM_GUI_WORKER_TEST_EXE").expect("GUI executable path");
        let directory = tempfile::tempdir().unwrap();
        let module = write_wat(
            &directory,
            "gui-echo.wasm",
            r#"(module (memory (export "memory") 1)
            (func (export "echo") (param $ptr i32) (param $len i32) (result i32 i32)
            local.get $ptr local.get $len))"#,
        );
        let request = PluginWorkerRequest {
            module_path: module,
            config: WasmPluginConfig::default(),
            wasi_config: WasiConfig::default(),
            wasi_features: Vec::new(),
            host_policy: HostCapabilityPolicy::default().snapshot(),
            tool_name: "echo".into(),
            args_bytes: br#"{"text":"gui-worker-echo"}"#.to_vec(),
        };
        let input = directory.path().join("request.json");
        let output = directory.path().join("response.json");
        std::fs::write(
            &input,
            serde_json::to_vec(&PluginWorkerEnvelope::new(request)).unwrap(),
        )
        .unwrap();
        let mut command = std::process::Command::new(executable);
        command
            .args(["--poem-plugin-host-worker", "--request"])
            .arg(&input)
            .arg("--response")
            .arg(&output);
        configure_plugin_worker_environment(&mut command);
        let mut child = command.spawn().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("GUI executable did not dispatch the WASM worker");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert!(status.success());
        let response: PluginWorkerResponse =
            serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap();
        assert_eq!(response.protocol_version, 2);
        let result = response.result.unwrap();
        assert!(result.success);
        assert!(result.output.contains("gui-worker-echo"));
    }

    #[test]
    fn plugin_host_wait_cleanup_fixture() {
        if std::env::var_os("POEM_PLUGIN_WAIT_CLEANUP_FIXTURE").is_some() {
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
    }

    #[test]
    fn plugin_host_wait_failure_and_timeout_reap_the_worker() {
        for timed_out in [false, true] {
            #[cfg(windows)]
            let workspace = tempfile::tempdir().unwrap();
            #[cfg(windows)]
            let mut child = poem_sandbox::windows_stdio_sandbox::WindowsWorkspaceProcess::spawn(
                poem_sandbox::WindowsLaunchRequest::new(std::env::current_exe().unwrap())
                    .with_args(["--exact", "wasm::tests::plugin_host_wait_cleanup_fixture"])
                    .with_env([("POEM_PLUGIN_WAIT_CLEANUP_FIXTURE", "1")])
                    .with_cwd(workspace.path()),
                poem_sandbox::FsPolicy {
                    level: poem_sandbox::FsAccessLevel::ReadWrite,
                    readable_roots: vec![],
                    writable_roots: vec![],
                },
            )
            .unwrap();
            #[cfg(not(windows))]
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "wasm::tests::plugin_host_wait_cleanup_fixture"])
                .env("POEM_PLUGIN_WAIT_CLEANUP_FIXTURE", "1")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let waited = if timed_out {
                Ok(None)
            } else {
                Err(std::io::Error::other("fixture wait failure"))
            };
            let error = finish_plugin_host_wait(&mut child, waited).unwrap_err();
            if timed_out {
                assert!(matches!(error, PluginError::TimedOut));
            } else {
                assert!(error.to_string().contains("fixture wait failure"));
            }
            assert!(child.try_wait().unwrap().is_some(), "worker was not reaped");
        }
    }

    #[test]
    fn plugin_worker_response_encoding_budget_counts_json_escaping() {
        let limit = 4 * 1024 * 1024;
        let exact = "x".repeat(limit - 2);
        assert_eq!(encode_plugin_worker_response(&exact).unwrap().len(), limit);
        assert!(
            encode_plugin_worker_response(&"x".repeat(limit - 1))
                .unwrap_err()
                .contains("4 MiB")
        );
        // A small guest string can expand sixfold when encoded as JSON.
        assert!(
            encode_plugin_worker_response(&"\0".repeat(1024 * 1024))
                .unwrap_err()
                .contains("4 MiB")
        );
        let result = PluginWorkerResponse {
            protocol_version: 2,
            result: Ok(ToolExecutionResult::ok("echo")),
        };
        let bytes = encode_plugin_worker_response(&result).unwrap();
        let decoded: PluginWorkerResponse = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded.result.unwrap().output, "echo");
        // Requests encode raw argument bytes as a JSON array, expanding input.
        let arguments = vec![255u8; 1100 * 1024];
        assert!(
            encode_plugin_worker_message(&arguments, "request")
                .unwrap_err()
                .contains("plugin worker request exceeds 4 MiB")
        );
        assert_eq!(
            encode_plugin_worker_message(&exact, "request")
                .unwrap()
                .len(),
            limit
        );
    }

    #[test]
    fn plugin_worker_request_budget_limits_actual_reads() {
        struct Endless {
            read: usize,
        }
        impl std::io::Read for Endless {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                buffer.fill(b'x');
                self.read += buffer.len();
                Ok(buffer.len())
            }
        }
        let mut reader = Endless { read: 0 };
        assert!(
            read_plugin_worker_request(&mut reader)
                .unwrap_err()
                .contains("4 MiB")
        );
        assert_eq!(reader.read, 4 * 1024 * 1024 + 1);
        let boundary = vec![b'x'; 4 * 1024 * 1024];
        assert_eq!(
            read_plugin_worker_request(boundary.as_slice()).unwrap(),
            boundary
        );
        assert!(
            read_plugin_worker_request(std::io::empty())
                .unwrap()
                .is_empty()
        );
        let mut response = Endless { read: 0 };
        assert_eq!(
            read_plugin_worker_message(&mut response, "response").unwrap_err(),
            "plugin worker response exceeds 4 MiB"
        );
        assert_eq!(response.read, 4 * 1024 * 1024 + 1);
        assert_eq!(
            read_plugin_worker_message(boundary.as_slice(), "response").unwrap(),
            boundary
        );
    }

    #[test]
    fn plugin_host_worker_entry() {
        let (Some(request), Some(response)) = (
            std::env::var_os("POEM_PLUGIN_TEST_REQUEST"),
            std::env::var_os("POEM_PLUGIN_TEST_RESPONSE"),
        ) else {
            return;
        };
        run_plugin_host_worker(&PathBuf::from(request), &PathBuf::from(response))
            .expect("unit-test plugin worker must complete");
    }

    #[derive(Debug)]
    struct AllowAllNetworkAuthorizer;

    impl crate::HostNetworkAuthorizer for AllowAllNetworkAuthorizer {
        fn authorize(&self, _url: &url::Url) -> Result<(), String> {
            Ok(())
        }

        fn authorize_socket(&self, _host: &str, _address: SocketAddr) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn test_wasm_config_builder() {
        let config = WasmPluginConfig::new()
            .with_memory(32 * 1024 * 1024)
            .with_timeout(10000)
            .with_network_policy(NetworkPolicy::allow_all());

        assert_eq!(config.max_memory, 32 * 1024 * 1024);
        assert!(!config.network_policy.allowed_domains.is_empty());
    }

    #[test]
    fn test_wasm_plugin_builder() {
        let result = WasmPluginBuilder::new("test-plugin")
            .module(PathBuf::from("/tmp/test.wasm"))
            .build();

        assert!(result.is_ok());
    }

    #[test]
    fn test_wasm_runtime_creation() {
        let runtime = WasmRuntime::new();
        assert!(runtime.is_ok());

        let runtime = runtime.unwrap();
        let plugins = runtime.list_plugins();
        assert!(plugins.is_empty());
    }

    #[test]
    fn test_wasm_plugin_permissions() {
        let config = WasmPluginConfig::new()
            .with_network_policy(NetworkPolicy::allow_all())
            .allow_fs(true);

        let plugin = WasmPlugin::new("test", PathBuf::from("/tmp/test.wasm"), config);
        let permissions = plugin.permissions();

        assert!(permissions.len() >= 4);
        assert!(permissions.iter().any(|p| p.name == "wasm.runtime"));
        assert!(permissions.iter().any(|p| p.name == "net.http"));
        assert!(permissions.iter().any(|p| p.name == "fs.read"));
        assert!(permissions.iter().any(|p| p.name == "fs.write"));
    }

    #[test]
    fn test_preopened_dir() {
        let config = WasmPluginConfig::new().preopen_dir("/host/path", "/guest/path");

        assert_eq!(config.preopened_dirs.len(), 1);
        assert_eq!(config.preopened_dirs[0].host_path, "/host/path");
        assert_eq!(config.preopened_dirs[0].guest_path, "/guest/path");
    }

    fn write_wat(directory: &tempfile::TempDir, name: &str, source: &str) -> PathBuf {
        let path = directory.path().join(name);
        std::fs::write(&path, wat::parse_str(source).unwrap()).unwrap();
        path
    }

    #[test]
    fn wasi_imports_require_the_corresponding_feature() {
        let directory = tempfile::tempdir().unwrap();
        let module = write_wat(
            &directory,
            "random.wasm",
            r#"(module
                (import "wasi_snapshot_preview1" "random_get"
                    (func $random_get (param i32 i32) (result i32)))
                (memory (export "memory") 1))"#,
        );
        let mut denied = WasmPlugin::new("denied", module.clone(), WasmPluginConfig::default());
        assert!(matches!(denied.load(), Err(PluginError::PermissionDenied)));
        let mut allowed = WasmPlugin::new("allowed", module, WasmPluginConfig::default())
            .with_wasi_features([WasiFeature::Random]);
        allowed.load().unwrap();
        assert!(allowed.is_loaded());
    }

    #[test]
    fn wasi_preview1_random_get_runs_in_the_isolated_worker() {
        let directory = tempfile::tempdir().unwrap();
        let module = write_wat(
            &directory,
            "worker-random.wasm",
            r#"(module
                (import "wasi_snapshot_preview1" "random_get"
                    (func $random_get (param i32 i32) (result i32)))
                (memory (export "memory") 1)
                (data (i32.const 64) "0123456789abcdef")
                (func (export "random_hex") (param i32 i32) (result i32 i32)
                    (local $i i32) (local $byte i32)
                    i32.const 256 i32.const 32 call $random_get
                    if unreachable end
                    (loop $encode
                        i32.const 256 local.get $i i32.add i32.load8_u local.set $byte
                        i32.const 128 local.get $i i32.const 2 i32.mul i32.add
                        i32.const 64 local.get $byte i32.const 4 i32.shr_u i32.add
                        i32.load8_u i32.store8
                        i32.const 129 local.get $i i32.const 2 i32.mul i32.add
                        i32.const 64 local.get $byte i32.const 15 i32.and i32.add
                        i32.load8_u i32.store8
                        local.get $i i32.const 1 i32.add local.tee $i
                        i32.const 32 i32.lt_u br_if $encode)
                    i32.const 128 i32.const 64))"#,
        );
        let mut plugin = WasmPluginBuilder::new("worker-random")
            .module(module)
            .wasi_features([WasiFeature::Random])
            .tool(ToolDeclaration::new(
                "random_hex",
                "Generate random bytes",
                vec![],
            ))
            .build()
            .unwrap();
        plugin.load().unwrap();
        let first = plugin
            .execute_tool("random_hex", &BTreeMap::new())
            .unwrap()
            .output;
        let second = plugin
            .execute_tool("random_hex", &BTreeMap::new())
            .unwrap()
            .output;
        for output in [&first, &second] {
            assert_eq!(output.len(), 64, "{output}");
            assert!(output.bytes().all(|byte| byte.is_ascii_hexdigit()));
            assert_ne!(output, &"0".repeat(64));
        }
        assert_ne!(
            first, second,
            "independent workers must receive fresh random bytes"
        );
    }

    #[test]
    fn wasi_preopens_use_real_capability_directories() {
        let directory = tempfile::tempdir().unwrap();
        let config = WasmPluginConfig::default()
            .allow_fs(true)
            .preopen_dir(directory.path().to_string_lossy(), "/data");
        let plugin = WasmPlugin::new("preopen", directory.path().join("unused.wasm"), config)
            .with_wasi_features([WasiFeature::FileSystem]);
        let context = plugin.build_wasi_context().unwrap();
        plugin.build_wasi_p1_context(&context).unwrap();
    }

    #[test]
    fn poem_host_imports_require_network_policy_and_exact_abi() {
        let directory = tempfile::tempdir().unwrap();
        let module = write_wat(
            &directory,
            "host.wasm",
            r#"(module
                (import "poem_host" "request"
                    (func $request (param i32 i32 i32 i32) (result i32)))
                (import "poem_host" "required_capacity"
                    (func $required_capacity (result i32)))
                (memory (export "memory") 1))"#,
        );
        let mut denied = WasmPlugin::new("denied", module.clone(), WasmPluginConfig::default());
        assert!(matches!(denied.load(), Err(PluginError::PermissionDenied)));
        let mut policy = HostCapabilityPolicy::default();
        policy.network_rules = vec![crate::NetworkRule {
            scheme: crate::NetworkScheme::Https,
            host: "example.com".to_string(),
            port: 443,
            allow_private: false,
            proxy_url: None,
        }];
        let mut allowed = WasmPlugin::new("allowed", module, WasmPluginConfig::default())
            .with_host_policy(policy);
        allowed.load().unwrap();
    }

    #[test]
    fn poem_host_http_request_executes_through_the_real_guest_abi() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let count = stream.read(&mut request).unwrap();
            assert!(String::from_utf8_lossy(&request[..count]).starts_with("GET /abi HTTP/1.1"));
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabi",
                )
                .unwrap();
        });
        let request = serde_json::json!({
            "operation": "http",
            "method": "GET",
            "url": format!("http://127.0.0.1:{}/abi", address.port()),
            "headers": {}
        })
        .to_string();
        let wat_data = request
            .as_bytes()
            .iter()
            .map(|byte| format!("\\{byte:02x}"))
            .collect::<String>();
        let source = format!(
            r#"(module
                (import "poem_host" "request"
                    (func $request (param i32 i32 i32 i32) (result i32)))
                (import "poem_host" "required_capacity"
                    (func $required_capacity (result i32)))
                (memory (export "memory") 1)
                (data (i32.const 1024) "{wat_data}")
                (func (export "fetch") (param i32 i32) (result i32 i32)
                    (local $length i32)
                    i32.const 1024
                    i32.const {request_length}
                    i32.const 2048
                    i32.const 4096
                    call $request
                    local.set $length
                    i32.const 2048
                    local.get $length
                    i32.const 0
                    i32.lt_s
                    if (result i32)
                        call $required_capacity
                    else
                        local.get $length
                    end))"#,
            request_length = request.len(),
        );
        let directory = tempfile::tempdir().unwrap();
        let module = write_wat(&directory, "host-abi.wasm", &source);
        let mut policy = HostCapabilityPolicy::default();
        policy.network_rules = vec![crate::NetworkRule {
            scheme: crate::NetworkScheme::Http,
            host: "127.0.0.1".to_string(),
            port: address.port(),
            allow_private: true,
            proxy_url: None,
        }];
        policy.authorizer = Arc::new(AllowAllNetworkAuthorizer);
        let mut plugin = WasmPluginBuilder::new("host-abi")
            .module(module)
            .config(WasmPluginConfig::default().with_network_policy(NetworkPolicy::allow_all()))
            .host_policy(policy)
            .tool(ToolDeclaration::new(
                "fetch",
                "Fetch through host ABI",
                vec![],
            ))
            .build()
            .unwrap();
        plugin.load().unwrap();
        #[cfg(windows)]
        {
            let isolated = plugin.execute_tool("fetch", &BTreeMap::new()).unwrap();
            let response: serde_json::Value = serde_json::from_str(&isolated.output).unwrap();
            assert_eq!(
                response["ok"], false,
                "default worker connected: {response}"
            );
            assert_eq!(response["code"], "permission_denied", "{response}");
        }
        #[cfg(windows)]
        let output = execute_guest_with_host_network(&plugin, "fetch");
        #[cfg(not(windows))]
        let output = plugin.execute_tool("fetch", &BTreeMap::new()).unwrap();
        let response: serde_json::Value = serde_json::from_str(&output.output).unwrap();
        assert_eq!(response["ok"], true, "{response}");
        assert_eq!(response["value"]["bodyText"], "abi");
        server.join().unwrap();
    }

    #[test]
    fn guest_rechecks_host_source_policy_between_network_calls() {
        struct LivePolicyAuthorizer {
            path: PathBuf,
        }
        impl crate::HostNetworkAuthorizer for LivePolicyAuthorizer {
            fn authorize(&self, _: &url::Url) -> Result<(), String> {
                crate::source_policy::snapshot(&self.path)?
                    .policy
                    .check_package(&"a".repeat(64))
            }
            fn authorize_socket(&self, _: &str, _: SocketAddr) -> Result<(), String> {
                self.authorize(&url::Url::parse("https://example.org").unwrap())
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let policy_path = directory.path().join("policy.json");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let revocation_path = policy_path.clone();
        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline =>
                    {
                        std::thread::sleep(std::time::Duration::from_millis(5))
                    }
                    Err(error) => {
                        panic!("Guest did not make its first authorized network request: {error}")
                    }
                }
            };
            // Windows may inherit nonblocking mode from the listener. The
            // following bounded read must wait for the guest's request bytes.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                .unwrap();
            let mut request = [0u8; 4096];
            assert!(stream.read(&mut request).unwrap() > 0);
            let mut source = crate::source_policy::Policy::default();
            source.revoked_packages.insert("a".repeat(64));
            std::fs::write(revocation_path, serde_json::to_vec(&source).unwrap()).unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .unwrap();
        });
        let request = serde_json::json!({ "operation":"http", "method":"GET", "url":format!("http://127.0.0.1:{}/lease", address.port()), "headers":{} }).to_string();
        let data = request
            .as_bytes()
            .iter()
            .map(|byte| format!("\\{byte:02x}"))
            .collect::<String>();
        let source = format!(
            r#"(module
            (import "poem_host" "request" (func $request (param i32 i32 i32 i32) (result i32)))
            (import "poem_host" "required_capacity" (func $capacity (result i32)))
            (memory (export "memory") 1)
            (data (i32.const 1024) "{data}")
            (func (export "fetch_twice") (param i32 i32) (result i32 i32)
                i32.const 1024 i32.const {length} i32.const 2048 i32.const 4096 call $request drop
                i32.const 1024 i32.const {length} i32.const 2048 i32.const 4096 call $request drop
                i32.const 2048 call $capacity))"#,
            length = request.len()
        );
        let module = write_wat(&directory, "live-source-network.wasm", &source);
        let mut policy = HostCapabilityPolicy::default();
        policy.network_rules.push(crate::NetworkRule {
            scheme: crate::NetworkScheme::Http,
            host: "127.0.0.1".into(),
            port: address.port(),
            allow_private: true,
            proxy_url: None,
        });
        policy.authorizer = Arc::new(LivePolicyAuthorizer { path: policy_path });
        let mut plugin = WasmPluginBuilder::new("live-source-network")
            .module(module)
            .config(WasmPluginConfig::default().with_network_policy(NetworkPolicy::allow_all()))
            .host_policy(policy)
            .tool(ToolDeclaration::new("fetch_twice", "Fetch twice", vec![]))
            .build()
            .unwrap();
        plugin.load().unwrap();
        #[cfg(windows)]
        let output = execute_guest_with_host_network(&plugin, "fetch_twice");
        #[cfg(not(windows))]
        let output = plugin
            .execute_tool("fetch_twice", &BTreeMap::new())
            .unwrap();
        let response: serde_json::Value = serde_json::from_str(&output.output).unwrap();
        assert_eq!(response["ok"], false, "{response}");
        assert_eq!(response["code"], "permission_denied", "{response}");
        server.join().unwrap();
    }

    #[test]
    fn wasi_preview1_reads_from_a_real_read_only_preopen() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("hello.txt"), "hello").unwrap();
        let module = write_wat(
            &directory,
            "wasi-read.wasm",
            r#"(module
                (import "wasi_snapshot_preview1" "path_open"
                    (func $path_open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
                (import "wasi_snapshot_preview1" "fd_read"
                    (func $fd_read (param i32 i32 i32 i32) (result i32)))
                (memory (export "memory") 1)
                (data (i32.const 128) "hello.txt")
                (func (export "read_file") (param i32 i32) (result i32 i32)
                    i32.const 3
                    i32.const 0
                    i32.const 128
                    i32.const 9
                    i32.const 0
                    i64.const 2
                    i64.const 0
                    i32.const 0
                    i32.const 224
                    call $path_open
                    if
                        unreachable
                    end
                    i32.const 256
                    i32.const 320
                    i32.store
                    i32.const 260
                    i32.const 32
                    i32.store
                    i32.const 224
                    i32.load
                    i32.const 256
                    i32.const 1
                    i32.const 264
                    call $fd_read
                    drop
                    i32.const 320
                    i32.const 264
                    i32.load))"#,
        );
        let config = WasmPluginConfig::default()
            .allow_fs(true)
            .preopen_dir(directory.path().to_string_lossy(), "/data");
        let mut plugin = WasmPluginBuilder::new("wasi-read")
            .module(module)
            .config(config)
            .wasi_features([WasiFeature::FileSystem])
            .tool(ToolDeclaration::new("read_file", "Read a file", vec![]))
            .build()
            .unwrap();
        plugin.wasi_config.preopened_dirs[0].read_only = true;
        plugin.load().unwrap();
        let output = plugin.execute_tool("read_file", &BTreeMap::new()).unwrap();
        assert_eq!(output.output, "hello");
    }

    #[test]
    fn wasi_preview1_read_only_preopen_denies_file_creation() {
        let directory = tempfile::tempdir().unwrap();
        let module = write_wat(
            &directory,
            "wasi-deny-write.wasm",
            r#"(module
                (import "wasi_snapshot_preview1" "path_open"
                    (func $path_open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
                (memory (export "memory") 1)
                (data (i32.const 128) "new.txt")
                (data (i32.const 320) "bad")
                (data (i32.const 336) "denied")
                (func (export "try_write") (param i32 i32) (result i32 i32)
                    (local $errno i32)
                    i32.const 3
                    i32.const 0
                    i32.const 128
                    i32.const 7
                    i32.const 1
                    i64.const 64
                    i64.const 0
                    i32.const 0
                    i32.const 224
                    call $path_open
                    local.set $errno
                    local.get $errno
                    i32.eqz
                    if (result i32 i32)
                        i32.const 320
                        i32.const 3
                    else
                        i32.const 336
                        i32.const 6
                    end))"#,
        );
        let mut config = WasmPluginConfig::default()
            .allow_fs(true)
            .preopen_dir(directory.path().to_string_lossy(), "/data");
        config.preopened_dirs[0].read_only = true;
        let mut plugin = WasmPluginBuilder::new("wasi-deny-write")
            .module(module)
            .config(config)
            .wasi_features([WasiFeature::FileSystem])
            .tool(ToolDeclaration::new("try_write", "Try to write", vec![]))
            .build()
            .unwrap();
        plugin.load().unwrap();
        let output = plugin.execute_tool("try_write", &BTreeMap::new()).unwrap();
        assert_eq!(output.output, "denied");
        assert!(!directory.path().join("new.txt").exists());
    }

    #[test]
    fn wasm_execution_enforces_wall_clock_and_fuel_timeouts() {
        let directory = tempfile::tempdir().unwrap();
        let module = write_wat(
            &directory,
            "timeout.wasm",
            r#"(module
                (memory (export "memory") 1)
                (func (export "loop_forever") (param i32 i32) (result i32 i32)
                    (loop $again
                        br $again)
                    unreachable))"#,
        );
        let mut plugin = WasmPluginBuilder::new("timeout")
            .module(module)
            .config(WasmPluginConfig::default().with_timeout(10))
            .tool(ToolDeclaration::new(
                "loop_forever",
                "Never returns",
                vec![],
            ))
            .build()
            .unwrap();
        plugin.load().unwrap();
        let result = plugin.execute_tool("loop_forever", &BTreeMap::new());
        assert!(
            matches!(result, Err(PluginError::TimedOut)),
            "unexpected infinite-loop result: {result:?}"
        );
    }

    #[test]
    fn test_wasm_plugin_not_loaded() {
        let config = WasmPluginConfig::default();
        let plugin = WasmPlugin::new("test", PathBuf::from("/tmp/test.wasm"), config);

        // 应该失败，因为插件未加载
        assert!(!plugin.is_loaded());

        let args = BTreeMap::new();
        let result = plugin.execute_tool("test", &args);
        assert!(result.is_err());
    }

    #[test]
    fn test_wasm_plugin_metadata() {
        let config = WasmPluginConfig::new()
            .with_memory(64 * 1024 * 1024)
            .with_timeout(30000);

        let plugin = WasmPlugin::new("metadata-test", PathBuf::from("/tmp/test.wasm"), config);

        assert_eq!(plugin.name(), "metadata-test");
        assert_eq!(plugin.version(), "0.1.0");
        assert_eq!(plugin.module_path(), &PathBuf::from("/tmp/test.wasm"));
        assert!(!plugin.is_loaded());
    }

    #[test]
    fn test_wasm_plugin_config_default() {
        let config = WasmPluginConfig::default();

        assert_eq!(config.max_memory, 16 * 1024 * 1024);
        assert_eq!(config.max_execution_time, 5000);
        assert!(config.network_policy.allowed_domains.is_empty());
        assert!(!config.allow_fs);
        assert!(config.env_vars.is_empty());
        assert!(config.preopened_dirs.is_empty());
    }

    #[test]
    fn test_wasm_plugin_config_with_env() {
        let config = WasmPluginConfig::new()
            .with_env("API_KEY", "secret123")
            .with_env("DEBUG", "true");

        assert_eq!(
            config.env_vars.get("API_KEY"),
            Some(&"secret123".to_string())
        );
        assert_eq!(config.env_vars.get("DEBUG"), Some(&"true".to_string()));
    }

    #[test]
    fn test_wasm_plugin_builder_with_version() {
        let plugin = WasmPluginBuilder::new("versioned-plugin")
            .module(PathBuf::from("/tmp/test.wasm"))
            .version("2.0.0")
            .build();

        assert!(plugin.is_ok());
        let plugin = plugin.unwrap();
        assert_eq!(plugin.version(), "2.0.0");
    }

    #[test]
    fn test_wasm_plugin_builder_with_tools() {
        let tool = ToolDeclaration::new(
            "echo",
            "Echo tool",
            vec![crate::plugin_trait::ToolParameter {
                name: "message".to_string(),
                description: "Message to echo".to_string(),
                param_type: "string".to_string(),
                required: true,
            }],
        );

        let plugin = WasmPluginBuilder::new("tool-plugin")
            .module(PathBuf::from("/tmp/test.wasm"))
            .tool(tool.clone())
            .build();

        assert!(plugin.is_ok());
        let plugin = plugin.unwrap();
        assert_eq!(plugin.tools().len(), 1);
        assert_eq!(plugin.tools()[0].name, "echo");
    }

    #[test]
    fn test_wasm_plugin_builder_missing_path() {
        let result = WasmPluginBuilder::new("no-path-plugin").build();
        assert!(result.is_err());
    }

    #[test]
    fn test_wasm_runtime_default() {
        let runtime = WasmRuntime::default();
        let plugins = runtime.list_plugins();
        assert!(plugins.is_empty());
    }

    #[test]
    fn test_wasm_plugin_load_nonexistent() {
        let config = WasmPluginConfig::default();
        let mut plugin = WasmPlugin::new(
            "nonexistent",
            PathBuf::from("/nonexistent/path.wasm"),
            config,
        );

        // 加载应该失败，因为文件不存在
        let result = plugin.load();
        assert!(result.is_err());
        assert!(!plugin.is_loaded());
    }

    #[test]
    fn test_wasm_plugin_unload_without_load() {
        let config = WasmPluginConfig::default();
        let mut plugin = WasmPlugin::new("unload-test", PathBuf::from("/tmp/test.wasm"), config);

        // 卸载即使没有加载也应该成功
        let result = plugin.unload();
        assert!(result.is_ok());
        assert!(!plugin.is_loaded());
    }

    #[test]
    fn test_wasm_plugin_lifecycle() {
        let config = WasmPluginConfig::default();
        let mut plugin = WasmPlugin::new("lifecycle-test", PathBuf::from("/tmp/test.wasm"), config);

        // Initial state
        assert!(!plugin.is_loaded());

        // Unload
        let unload_result = plugin.unload();
        assert!(unload_result.is_ok());
        assert!(!plugin.is_loaded());
    }

    #[test]
    fn test_wasm_runtime_load_unload() {
        let runtime = WasmRuntime::new().unwrap();

        // 列表应该为空
        assert!(runtime.list_plugins().is_empty());

        // Unload non-existent should succeed
        let result = runtime.unload_plugin("nonexistent");
        assert!(result.is_ok());
    }

    #[test]
    fn test_wasm_runtime_get_plugin() {
        let runtime = WasmRuntime::new().unwrap();

        // Get non-existent should return None
        let result = runtime.get_plugin("nonexistent");
        assert!(result.is_none());
    }

    #[test]
    fn test_wasm_runtime_execute_nonexistent() {
        let runtime = WasmRuntime::new().unwrap();

        let args = BTreeMap::new();
        let result = runtime.execute_tool("nonexistent", "test", &args);
        assert!(result.is_err());
    }
}
