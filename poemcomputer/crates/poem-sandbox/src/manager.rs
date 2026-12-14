//! 沙箱管理器 — 自动选择最佳的平台后端。
//!
//! 融合了 Codex `SandboxManager` 与 PoemAI 现有的沙箱架构。
//! 现在包含网络强制执行集成。

use crate::common::*;
use crate::error::{SandboxError, SandboxOpResult};
use crate::network::NetworkEnforcer;
use std::sync::Arc;

#[cfg(target_os = "linux")]
use crate::landlock_backend::LinuxLandlockBackend;
#[cfg(target_os = "linux")]
use crate::linux_backend::LinuxBubblewrapBackend;
#[cfg(target_os = "macos")]
use crate::macos_backend::MacosSeatbeltBackend;
#[cfg(target_os = "windows")]
use crate::windows_backend::WindowsJobObjectBackend;

/// 沙箱管理器，用于选择和管理带有网络强制执行的后端。
#[derive(Clone)]
pub struct SandboxManager {
    backends: Vec<Arc<dyn SandboxBackendImpl>>,
    default_policy: SandboxPolicy,
    network_enforcer: Option<NetworkEnforcer>,
}

impl std::fmt::Debug for SandboxManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SandboxManager")
            .field("backend_count", &self.backends.len())
            .field("default_policy", &self.default_policy)
            .field("network_enforcement", &self.network_enforcer.is_some())
            .finish()
    }
}

impl SandboxManager {
    pub fn new() -> Self {
        let mut backends: Vec<Arc<dyn SandboxBackendImpl>> = Vec::new();

        #[cfg(target_os = "linux")]
        {
            backends.push(Arc::new(LinuxBubblewrapBackend::new()));
            backends.push(Arc::new(LinuxLandlockBackend::new()));
        }
        #[cfg(target_os = "macos")]
        {
            backends.push(Arc::new(MacosSeatbeltBackend::new()));
        }
        #[cfg(target_os = "windows")]
        {
            backends.push(Arc::new(WindowsJobObjectBackend::new()));
        }

        let default_policy = SandboxPolicy::moderate();
        Self {
            backends,
            default_policy: default_policy.clone(),
            // 默认启用网络强制，以便意外的无限制网络访问不会溜走。
            network_enforcer: Some(NetworkEnforcer::from_policy(default_policy.network.clone())),
        }
    }

    pub fn with_default_policy(mut self, policy: SandboxPolicy) -> Self {
        // 从策略创建网络执行器
        self.network_enforcer = Some(NetworkEnforcer::from_policy(policy.network.clone()));
        self.default_policy = policy;
        self
    }

    /// 启用网络强制执行。
    pub fn with_network_enforcement(mut self, enable: bool) -> Self {
        if enable {
            self.network_enforcer = Some(NetworkEnforcer::from_policy(
                self.default_policy.network.clone(),
            ));
        } else {
            self.network_enforcer = None;
        }
        self
    }

    pub fn best_backend(&self) -> Option<Arc<dyn SandboxBackendImpl>> {
        for backend in &self.backends {
            if backend.is_available() {
                return Some(backend.clone());
            }
        }
        None
    }

    pub fn best_backend_for_policy(
        &self,
        policy: &SandboxPolicy,
    ) -> Option<Arc<dyn SandboxBackendImpl>> {
        self.policy_preflight(policy).ok()
    }

    /// 为策略解析后端，并在主机无法执行时返回可操作的诊断信息。
    /// 调用方在展示沙箱可用性之前使用此方法，执行路径会重复调用以防止 TOCTOU 漂移。
    pub fn policy_preflight(
        &self,
        policy: &SandboxPolicy,
    ) -> SandboxOpResult<Arc<dyn SandboxBackendImpl>> {
        if let Some(backend) = self
            .backends
            .iter()
            .find(|backend| backend.is_available() && backend.supports_policy(policy))
        {
            return Ok(backend.clone());
        }

        let diagnostics = self
            .backends
            .iter()
            .map(|backend| {
                if !backend.is_available() {
                    format!("{}: unavailable", backend.backend_type().as_str())
                } else {
                    format!(
                        "{}: cannot enforce filesystem={:?}, network={:?}",
                        backend.backend_type().as_str(),
                        policy.filesystem.level,
                        policy.network.level
                    )
                }
            })
            .collect::<Vec<_>>();
        let detail = if diagnostics.is_empty() {
            "no backend is compiled for this platform".to_string()
        } else {
            diagnostics.join("; ")
        };
        Err(SandboxError::BackendNotAvailable(format!(
            "requested policy failed capability preflight: {detail}"
        )))
    }

    pub fn find_backend(
        &self,
        backend_type: SandboxBackend,
    ) -> Option<Arc<dyn SandboxBackendImpl>> {
        self.backends
            .iter()
            .find(|b| b.backend_type() == backend_type)
            .cloned()
    }

    pub async fn execute(&self, program: &str, args: &[String]) -> SandboxOpResult<SandboxResult> {
        self.execute_with_policy(program, args, &self.default_policy)
            .await
    }

    pub async fn execute_with_policy(
        &self,
        program: &str,
        args: &[String],
        policy: &SandboxPolicy,
    ) -> SandboxOpResult<SandboxResult> {
        self.execute_with_context(
            program,
            args,
            std::collections::HashMap::new(),
            None,
            policy,
        )
        .await
    }

    /// 在沙箱中执行命令，提供完整上下文（环境变量、工作目录）。
    ///
    /// `program` 是要执行的命令。
    /// `args` 是命令参数。
    /// `env` 是要设置的环境变量。
    /// `cwd` 是工作目录（None = 当前目录）。
    /// `policy` 是要应用的沙箱策略。
    pub async fn execute_with_context(
        &self,
        program: &str,
        args: &[String],
        env: std::collections::HashMap<String, String>,
        cwd: Option<std::path::PathBuf>,
        policy: &SandboxPolicy,
    ) -> SandboxOpResult<SandboxResult> {
        self.execute_with_context_controlled(
            program,
            args,
            env,
            cwd,
            policy,
            SandboxCancellationToken::new(),
        )
        .await
    }

    pub async fn execute_with_context_controlled(
        &self,
        program: &str,
        args: &[String],
        env: std::collections::HashMap<String, String>,
        cwd: Option<std::path::PathBuf>,
        policy: &SandboxPolicy,
        cancellation_token: SandboxCancellationToken,
    ) -> SandboxOpResult<SandboxResult> {
        let backend = self.policy_preflight(policy)?;

        let mut filtered_env = std::collections::HashMap::new();
        if policy.allowed_env.iter().any(|name| name == "*") {
            // Windows 子进程不得继承完整父环境（可能含令牌/密钥），只保留白名单变量。
            #[cfg(target_os = "windows")]
            filtered_env.extend(
                crate::windows_environment::filter_sandbox_environment(std::env::vars_os(), &[])
                    .into_iter()
                    .map(|(name, value)| {
                        (
                            name.to_string_lossy().into_owned(),
                            value.to_string_lossy().into_owned(),
                        )
                    }),
            );
            #[cfg(not(target_os = "windows"))]
            filtered_env.extend(std::env::vars());
        } else {
            for name in &policy.allowed_env {
                if let Ok(value) = std::env::var(name) {
                    filtered_env.insert(name.clone(), value);
                }
            }
        }
        for (name, value) in env {
            if policy
                .allowed_env
                .iter()
                .any(|allowed| allowed == "*" || allowed == &name)
            {
                filtered_env.insert(name, value);
            }
        }

        // 合并网络强制环境变量
        if let Some(enforcer) = &self.network_enforcer {
            let network_env = enforcer.env_vars_for_subprocess();
            for (key, value) in network_env {
                filtered_env.insert(key, value);
            }
        }

        #[cfg(target_os = "windows")]
        {
            let runtime = tokio::runtime::Handle::current();
            let program = program.to_string();
            let args = args.to_vec();
            let policy = policy.clone();
            return tokio::task::spawn_blocking(move || {
                runtime.block_on(backend.execute_controlled(
                    &program,
                    &args,
                    filtered_env,
                    cwd,
                    &policy,
                    cancellation_token,
                ))
            })
            .await
            .map_err(|error| {
                SandboxError::ExecutionFailed(format!(
                    "Windows sandbox worker terminated unexpectedly: {error}"
                ))
            })?;
        }

        #[cfg(not(target_os = "windows"))]
        backend
            .execute_controlled(program, args, filtered_env, cwd, policy, cancellation_token)
            .await
    }

    /// 检查 URL 是否被网络策略允许。
    pub fn check_network_url(&self, url: &str) -> Result<(), SandboxError> {
        if let Some(enforcer) = &self.network_enforcer {
            enforcer.check_url(url)
        } else {
            Ok(())
        }
    }

    /// 检查域名是否被网络策略允许。
    pub fn check_network_domain(&self, domain: &str) -> Result<(), SandboxError> {
        if let Some(enforcer) = &self.network_enforcer {
            enforcer.check_domain(domain)
        } else {
            Ok(())
        }
    }

    /// 获取网络执行器。
    pub fn network_enforcer(&self) -> Option<&NetworkEnforcer> {
        self.network_enforcer.as_ref()
    }

    pub fn has_available_backend(&self) -> bool {
        self.backends.iter().any(|b| b.is_available())
    }

    pub fn has_backend_for_policy(&self, policy: &SandboxPolicy) -> bool {
        self.policy_preflight(policy).is_ok()
    }

    pub fn backend_summary(&self) -> Vec<SandboxBackendInfo> {
        self.backends
            .iter()
            .map(|b| SandboxBackendInfo {
                backend: b.backend_type(),
                available: b.is_available(),
            })
            .collect()
    }

    pub fn default_policy(&self) -> &SandboxPolicy {
        &self.default_policy
    }
}

impl Default for SandboxManager {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug)]
pub struct SandboxBackendInfo {
    pub backend: SandboxBackend,
    pub available: bool,
}

pub async fn sandbox_exec(program: &str, args: &[String]) -> SandboxOpResult<SandboxResult> {
    let manager = SandboxManager::new();
    manager.execute(program, args).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_manager_creation() {
        let manager = SandboxManager::new();
        let summary = manager.backend_summary();
        assert!(!summary.is_empty());
    }

    #[tokio::test]
    async fn test_best_backend() {
        let manager = SandboxManager::new();
        if manager.has_available_backend() {
            let backend = manager.best_backend().unwrap();
            let default = SandboxBackend::platform_default();
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            assert_eq!(backend.backend_type(), default);
        }
    }

    #[tokio::test]
    async fn test_execute_echo() {
        let policy = SandboxPolicy::relaxed();
        let manager = SandboxManager::new().with_default_policy(policy.clone());

        if let Err(error) = manager.policy_preflight(&policy) {
            assert_eq!(error.error_code(), "0xP0000001");
            assert!(error.to_string().contains("capability preflight"));
            return;
        }

        // 使用平台特定的 echo 命令
        #[cfg(target_os = "windows")]
        {
            // 在 Windows 上，echo 是 shell 内置命令，使用 cmd
            let result = manager
                .execute(
                    "cmd",
                    &["/c".to_string(), "echo".to_string(), "hello".to_string()],
                )
                .await;
            let result = result.expect("preflight-approved Windows backend must execute echo");
            assert_eq!(result.exit_code, 0);
        }
        #[cfg(not(target_os = "windows"))]
        {
            let result = manager.execute("echo", &["hello".to_string()]).await;
            let result = result.expect("preflight-approved backend must execute echo");
            assert_eq!(result.exit_code, 0);
        }
    }
}
