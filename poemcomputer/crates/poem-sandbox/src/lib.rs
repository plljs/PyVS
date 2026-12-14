//! PoemAI 多后端沙箱系统（全栈）。
//!
//!
//! 本 crate 是以下内容的**融合**：
//!
//! ## Codex 沙箱
//!
//! - 多后端架构（Seatbelt、Landlock、bwrap、Windows JOB）
//! - `SandboxManager` 用于自动选择后端
//! - `SandboxType` 枚举与 `get_platform_sandbox()`
//! - 沙箱包装器的命令转换
//! - 基于策略的文件系统和网络限制
//!
//! ## poem-network-sandbox（已合并）
//!
//! - 域名白名单/黑名单支持（通配符：`*.example.com`）
//! - 代理配置（HTTP/HTTPS/SOCKS）
//! - `SharedNetworkSandbox` 用于异步线程安全访问
//! - 通过 TOML/JSON 的策略序列化
//!
//! ## 资源跟踪和路径守卫
//!
//! - `ResourceTracker`：跟踪和限制内存、CPU、文件句柄、进程
//! - `PathGuard`：沙箱边界内的运行时文件系统访问验证
//! - `SandboxExecutor`：使用平台特定后端的完整操作系统级进程隔离
//!
//! ## 配置文件构建器
//!
//! - `BwrapProfileBuilder`：生成 Linux 隔离的 bwrap 命令参数
//! - `SeatbeltProfileBuilder`：生成 macOS 的 sandbox-exec 配置文件
//!
//! ## 支持的后端
//!
//! | 平台 | 后端 | 描述 |
//! |------|------|------|
//! | macOS | Seatbelt | 使用 `/usr/bin/sandbox-exec` 和 Seatbelt 配置文件 |
//! | Linux | Landlock | 内核 LSM 用于文件系统访问控制 |
//! | Linux | bwrap | bubblewrap 用于更强的隔离 |
//! | Windows | JOB Object | Windows Job Objects 用于资源限制 |
//!
//! ## 用法
//!
//! ```rust,ignore
//! use poem_sandbox::{SandboxManager, SandboxPolicy, ProxyConfig};
//!
//! // 基本用法
//! let manager = SandboxManager::new();
//! let result = manager.execute("ls", &["-la".to_string()]).await?;
//!
//! // 使用代理
//! let policy = SandboxPolicy::moderate()
//!     .with_proxy(ProxyConfig::new().with_https("http://proxy:8080"));
//! let result = manager.execute_with_policy("curl", &["https://api.github.com".into()], policy).await?;
//!
//! // 资源跟踪
//! use poem_sandbox::{ResourceTracker, ResourceQuota};
//! let quota = ResourceQuota::default();
//! let tracker = ResourceTracker::new(quota);
//! tracker.request_memory(1024)?;
//!
//! // 路径守卫
//! use poem_sandbox::{PathGuard, FsPermission};
//! let guard = PathGuard::new("/workspace", FsPermission::ReadWrite);
//! guard.check("/workspace/src/main.rs", false)?;
//!
//! // bwrap 配置文件构建器（Linux）
//! #[cfg(target_os = "linux")]
//! use poem_sandbox::BwrapProfileBuilder;
//! #[cfg(target_os = "linux")]
//! let profile = BwrapProfileBuilder::workspace(vec![PathBuf::from("/workspace")], false);
//!
//! // Seatbelt 配置文件构建器（macOS）
//! #[cfg(target_os = "macos")]
//! use poem_sandbox::SeatbeltProfileBuilder;
//! #[cfg(target_os = "macos")]
//! let profile = SeatbeltProfileBuilder::workspace(vec![PathBuf::from("/workspace")], false);
//! ```

pub mod common;
pub mod error;
pub mod landlock_backend;
pub mod manager;
pub mod network;

/// 完整的操作系统级沙箱执行器。
pub mod executor;
/// 沙箱边界的路径访问守卫。
pub mod guard;
/// 进程 I/O 工具（执行器和后端共用）。
pub mod io_util;
/// 资源跟踪与限制。
pub mod resource;

/// Linux bwrap 配置文件生成器。
#[cfg(target_os = "linux")]
pub mod bwrap_profile;
/// macOS Seatbelt 配置文件生成器。
#[cfg(target_os = "macos")]
pub mod seatbelt_profile;

#[cfg(target_os = "linux")]
pub mod linux_backend;
#[cfg(target_os = "linux")]
mod linux_seccomp;
#[cfg(target_os = "macos")]
pub mod macos_backend;
#[cfg(target_os = "windows")]
mod windows_app_container;
#[cfg(target_os = "windows")]
pub mod windows_backend;
pub mod windows_command_line;
pub mod windows_environment;
#[cfg(target_os = "windows")]
pub mod windows_launcher;
#[cfg(target_os = "windows")]
mod windows_metadata_protection;
pub mod windows_pipe;
#[cfg(target_os = "windows")]
mod windows_process;
#[cfg(target_os = "windows")]
mod windows_restricted_token;
#[cfg(target_os = "windows")]
pub mod windows_stdio_job;
#[cfg(windows)]
pub mod windows_stdio_sandbox;
// WFP 真实实现仅在 Windows + wfp feature 启用时编译
#[cfg(all(target_os = "windows", feature = "wfp"))]
mod windows_wfp;

/// 非 Windows 平台的受限令牌可用性存根。
///
/// 受限令牌是 Windows 专有 API；在 Linux/macOS 上该后端不可用，
/// 返回 `false` 以便 `SandboxExecutor::is_backend_available` 不会误报。
#[cfg(not(target_os = "windows"))]
pub mod windows_restricted_token {
    /// 非 Windows 平台始终返回 `false`。
    pub fn is_restricted_token_available() -> bool {
        false
    }
}

/// WFP（Windows Filtering Platform）存根模块。
///
/// 在以下情况编译此存根：
/// - 非 Windows 平台（Linux/macOS）
/// - Windows 但未启用 `wfp` feature
///
/// 提供与真实实现相同的公共 API 签名，但所有操作返回不可用。
#[cfg(any(not(target_os = "windows"), not(feature = "wfp")))]
pub mod windows_wfp {
    use crate::common::NetworkAccessLevel;
    use poem_i18n::t;

    /// 存根：WFP 不可用。
    pub fn is_wfp_available() -> bool {
        false
    }

    /// 存根：WFP 不可用。
    pub fn install_wfp_filters_for_account(_account: &str) -> Result<usize, String> {
        Err(t("sandbox.wfpNotEnabledOrWindowsOnly").to_string())
    }

    /// 存根：WFP 不可用。
    pub fn install_wfp_filters_for_pid(_pid: u32) -> Result<WfpFilterGuard, String> {
        Err(t("sandbox.wfpNotEnabledOrWindowsOnly").to_string())
    }

    /// 空的 guard（无需清理）。
    pub struct WfpFilterGuard;

    /// 存根：不安装过滤器。
    pub fn enforce_network_policy_wfp(
        _level: NetworkAccessLevel,
        _pid: u32,
    ) -> Option<WfpFilterGuard> {
        None
    }
}

pub use common::{
    ExecutionRecord,
    FsAccessLevel,
    FsPermission,
    FsPolicy,
    NetworkAccessLevel,
    NetworkPermission as CommonNetworkPermission,
    NetworkPolicy,
    ProxyConfig,
    // 资源、守卫、执行器的新导出
    ResourceQuota,
    ResourceUsage,
    Sandbox,
    SandboxBackend,
    SandboxBackendImpl,
    SandboxCancellationToken,
    SandboxConfig,
    SandboxPolicy,
    SandboxResult,
    default_protected_subpaths,
    path_is_under,
};
pub use error::{SandboxError, SandboxOpResult};
pub use landlock_backend::LinuxLandlockBackend;
pub use manager::{SandboxBackendInfo, SandboxManager, sandbox_exec};
pub use network::{
    ManagedNetworkDecision, ManagedNetworkProtocol, ManagedNetworkRule, NetworkEnforcer,
    NetworkGuard, NetworkPermission, SharedNetworkGuard, domain_matches, extract_domain,
};

/// 沙箱执行器导出。
pub use executor::{SandboxBackend as ExecutorBackend, SandboxExecutor};
/// 路径守卫导出。
pub use guard::PathGuard;
/// 资源跟踪导出。
pub use resource::ResourceTracker;

#[cfg(target_os = "windows")]
pub use windows_launcher::{WindowsChild, WindowsLaunchRequest, launch_windows_process};

/// bwrap 配置文件构建器导出（仅限 Linux）。
#[cfg(target_os = "linux")]
pub use bwrap_profile::BwrapProfileBuilder;
/// Seatbelt 配置文件构建器导出（仅限 macOS）。
#[cfg(target_os = "macos")]
pub use seatbelt_profile::SeatbeltProfileBuilder;

/// 从 poem-network-sandbox 重新导出，保持向后兼容。
/// 这些类型已弃用，将在未来版本中移除。
#[deprecated(since = "0.2.0", note = "Use NetworkGuard instead")]
pub use network::NetworkGuard as NetworkSandbox;

#[deprecated(since = "0.2.0", note = "Use NetworkPermission instead")]
pub use network::NetworkPermission as NetworkSandboxPolicy;
