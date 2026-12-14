//! 插件隔离与沙箱（**当前未接入执行路径**）。
//!
//! 本模块只定义配置与策略类型；`SandboxPermissionManager` 与 `IsolationLevel`
//! 目前没有任何生产调用者。真正生效的隔离在：
//! - WASM：`wasm.rs`（wasmtime + WASI 预开放目录 + 自定义 host ABI）；
//! - 原生进程：复用 MCP stdio 监督器（Windows Job Object 仅做生命周期约束）；
//! - GUI 页面：`sandbox="allow-scripts"` 的 iframe。
//!
//! 若要让这里的策略生效，必须在插件加载/执行路径上显式调用它；否则不要把它
//! 当作安全边界。

use crate::error::PluginError;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Sandbox configuration for plugin isolation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxConfig {
    /// Isolation level.
    pub level: IsolationLevel,
    /// Allowed file paths (relative to plugin directory).
    pub allowed_paths: Vec<String>,
    /// Allowed network hosts.
    pub allowed_hosts: Vec<String>,
    /// Maximum memory usage in bytes.
    pub max_memory: usize,
    /// Maximum CPU time in milliseconds.
    pub max_cpu_time: u64,
    /// Maximum file size in bytes.
    pub max_file_size: usize,
    /// Environment variables to allow.
    pub allowed_env_vars: Vec<String>,
    /// Whether to allow subprocess execution.
    pub allow_subprocess: bool,
    /// Whether to allow dynamic linking.
    pub allow_dynamic_linking: bool,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self::strict()
    }
}

impl SandboxConfig {
    /// Create a strict sandbox (maximum isolation).
    pub fn strict() -> Self {
        Self {
            level: IsolationLevel::Strict,
            allowed_paths: vec![],
            allowed_hosts: vec![],
            max_memory: 16 * 1024 * 1024,
            max_cpu_time: 5000,
            max_file_size: 1024 * 1024,
            allowed_env_vars: vec!["PATH".to_string()],
            allow_subprocess: false,
            allow_dynamic_linking: false,
        }
    }

    /// Create a moderate sandbox (balanced security).
    pub fn moderate() -> Self {
        Self {
            level: IsolationLevel::Moderate,
            allowed_paths: vec!["./data".to_string(), "./tmp".to_string()],
            allowed_hosts: vec!["api.github.com".to_string()],
            max_memory: 64 * 1024 * 1024,
            max_cpu_time: 30000,
            max_file_size: 10 * 1024 * 1024,
            allowed_env_vars: vec!["PATH".to_string(), "HOME".to_string()],
            allow_subprocess: false,
            allow_dynamic_linking: false,
        }
    }

    /// Create a relaxed sandbox (minimal isolation).
    pub fn relaxed() -> Self {
        Self {
            level: IsolationLevel::Relaxed,
            allowed_paths: vec![".".to_string()],
            allowed_hosts: vec!["*".to_string()],
            max_memory: 256 * 1024 * 1024,
            max_cpu_time: 60000,
            max_file_size: 100 * 1024 * 1024,
            allowed_env_vars: vec!["*".to_string()],
            allow_subprocess: true,
            allow_dynamic_linking: true,
        }
    }

    /// Create a custom sandbox.
    pub fn custom() -> Self {
        Self {
            level: IsolationLevel::Custom,
            allowed_paths: vec![],
            allowed_hosts: vec![],
            max_memory: 64 * 1024 * 1024,
            max_cpu_time: 10000,
            max_file_size: 5 * 1024 * 1024,
            allowed_env_vars: vec!["PATH".to_string()],
            allow_subprocess: false,
            allow_dynamic_linking: false,
        }
    }

    pub fn with_isolation_level(mut self, level: IsolationLevel) -> Self {
        self.level = level;
        self
    }

    pub fn with_allowed_path(mut self, path: impl Into<String>) -> Self {
        self.allowed_paths.push(path.into());
        self
    }

    pub fn with_allowed_host(mut self, host: impl Into<String>) -> Self {
        self.allowed_hosts.push(host.into());
        self
    }

    pub fn with_max_memory(mut self, max_memory: usize) -> Self {
        self.max_memory = max_memory;
        self
    }

    pub fn with_max_cpu_time(mut self, max_cpu_time: u64) -> Self {
        self.max_cpu_time = max_cpu_time;
        self
    }

    pub fn allow_subprocess(mut self, allow: bool) -> Self {
        self.allow_subprocess = allow;
        self
    }
}

/// Isolation level for sandbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IsolationLevel {
    /// Strict: No filesystem, no network, limited resources.
    Strict,
    /// Moderate: Limited filesystem, limited network, moderate resources.
    Moderate,
    /// Relaxed: Full filesystem, full network, generous resources.
    Relaxed,
    /// Custom: User-defined configuration.
    Custom,
}

impl IsolationLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            IsolationLevel::Strict => "strict",
            IsolationLevel::Moderate => "moderate",
            IsolationLevel::Relaxed => "relaxed",
            IsolationLevel::Custom => "custom",
        }
    }
}

/// Permission request for sandboxed operations.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxPermissionRequest {
    /// Permission type.
    pub permission: PermissionType,
    /// Resource being accessed.
    pub resource: String,
    /// Operation being performed.
    pub operation: String,
    /// Whether this is a one-time request.
    pub one_time: bool,
}

/// Permission types for sandboxed operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionType {
    /// File system access.
    FileSystem,
    /// Network access.
    Network,
    /// Environment variable access.
    Environment,
    /// Subprocess execution.
    Subprocess,
    /// Dynamic linking.
    DynamicLinking,
}

/// Sandbox permission manager.
pub struct SandboxPermissionManager {
    /// Granted permissions.
    granted: HashMap<String, Vec<GrantedPermission>>,
    /// Permission policy.
    policy: PermissionPolicy,
}

/// Granted permission record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrantedPermission {
    /// Permission type.
    pub permission: PermissionType,
    /// Resource granted.
    pub resource: String,
    /// When it was granted.
    pub granted_at: i64,
    /// When it expires (None = permanent).
    pub expires_at: Option<i64>,
}

/// Permission policy for sandbox.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionPolicy {
    /// Default isolation level.
    pub default_level: IsolationLevel,
    /// Whether to auto-grant safe permissions.
    pub auto_grant_safe: bool,
    /// Whether to require explicit permission for dangerous operations.
    pub require_explicit_for_dangerous: bool,
    /// Dangerous operations that always require permission.
    pub dangerous_operations: Vec<String>,
}

impl Default for PermissionPolicy {
    fn default() -> Self {
        Self {
            default_level: IsolationLevel::Moderate,
            auto_grant_safe: true,
            require_explicit_for_dangerous: true,
            dangerous_operations: vec![
                "subprocess.exec".to_string(),
                "network.connect".to_string(),
                "fs.write".to_string(),
            ],
        }
    }
}

impl SandboxPermissionManager {
    pub fn new() -> Self {
        Self {
            granted: HashMap::new(),
            policy: PermissionPolicy::default(),
        }
    }

    pub fn with_policy(mut self, policy: PermissionPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Check if a permission is granted.
    pub fn check_permission(
        &self,
        plugin_id: &str,
        request: &SandboxPermissionRequest,
    ) -> Result<bool, PluginError> {
        // Check if auto-granted for safe operations
        if self.policy.auto_grant_safe && self.is_safe_operation(&request.operation) {
            return Ok(true);
        }

        // 检查危险操作是否需要显式权限
        if self.policy.require_explicit_for_dangerous
            && self
                .policy
                .dangerous_operations
                .contains(&request.operation)
        {
            // 必须有显式授权
            return self.check_explicit_grant(plugin_id, request);
        }

        // Check existing grants
        self.check_explicit_grant(plugin_id, request)
    }

    /// Grant a permission.
    pub fn grant_permission(
        &mut self,
        plugin_id: impl Into<String>,
        permission: PermissionType,
        resource: impl Into<String>,
        ttl_seconds: Option<u64>,
    ) {
        let plugin_id = plugin_id.into();
        let granted_perm = GrantedPermission {
            permission,
            resource: resource.into(),
            granted_at: chrono::Utc::now().timestamp(),
            expires_at: ttl_seconds.map(|ttl| chrono::Utc::now().timestamp() + ttl as i64),
        };

        self.granted
            .entry(plugin_id)
            .or_default()
            .push(granted_perm);
    }

    /// Revoke all permissions for a plugin.
    pub fn revoke_all(&mut self, plugin_id: &str) {
        self.granted.remove(plugin_id);
    }

    /// Check if an operation is safe (doesn't require permission).
    fn is_safe_operation(&self, operation: &str) -> bool {
        matches!(operation, "fs.read.safe" | "env.get.safe" | "log.write")
    }

    /// Check explicit permission grant.
    fn check_explicit_grant(
        &self,
        plugin_id: &str,
        request: &SandboxPermissionRequest,
    ) -> Result<bool, PluginError> {
        if let Some(permissions) = self.granted.get(plugin_id) {
            for perm in permissions {
                if perm.permission == request.permission {
                    // Check resource match
                    if perm.resource == "*" || perm.resource == request.resource {
                        // Check expiration
                        if let Some(exp) = perm.expires_at {
                            if chrono::Utc::now().timestamp() > exp {
                                continue; // Expired
                            }
                        }
                        return Ok(true);
                    }
                }
            }
        }

        Err(PluginError::PermissionDenied)
    }
}

impl Default for SandboxPermissionManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sandbox_config_levels() {
        let strict = SandboxConfig::strict();
        assert_eq!(strict.level, IsolationLevel::Strict);
        assert!(!strict.allow_subprocess);

        let relaxed = SandboxConfig::relaxed();
        assert_eq!(relaxed.level, IsolationLevel::Relaxed);
        assert!(relaxed.allow_subprocess);
    }

    #[test]
    fn test_permission_manager() {
        let mut mgr = SandboxPermissionManager::new();

        // Grant permission
        mgr.grant_permission("test-plugin", PermissionType::FileSystem, "./data", None);

        // Check permission
        let request = SandboxPermissionRequest {
            permission: PermissionType::FileSystem,
            resource: "./data".to_string(),
            operation: "fs.read".to_string(),
            one_time: false,
        };

        let result = mgr.check_permission("test-plugin", &request);
        assert!(result.is_ok());
    }
}
