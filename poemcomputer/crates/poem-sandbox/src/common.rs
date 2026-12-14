//! 沙箱后端 trait 和通用类型。
//!
//! 融合 Codex 沙箱的多后端架构与 PoemAI 现有沙箱接口。

use crate::error::SandboxError;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Clone, Default)]
pub struct SandboxCancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl SandboxCancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// 沙箱后端类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SandboxBackend {
    /// 无沙箱（非沙箱执行）。
    None,
    /// macOS Seatbelt（sandbox-exec）。
    MacosSeatbelt,
    /// Linux Landlock + seccomp。
    LinuxLandlock,
    /// Linux bubblewrap（bwrap）。
    LinuxBubblewrap,
    /// Windows AppContainer + JOB 对象。
    WindowsJobObject,
}

impl SandboxBackend {
    /// 获取当前平台的默认后端。
    pub fn platform_default() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MacosSeatbelt
        }
        #[cfg(target_os = "linux")]
        {
            Self::LinuxLandlock
        }
        #[cfg(target_os = "windows")]
        {
            Self::WindowsJobObject
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            Self::None
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::MacosSeatbelt => "seatbelt",
            Self::LinuxLandlock => "landlock",
            Self::LinuxBubblewrap => "bwrap",
            Self::WindowsJobObject => "windows_job",
        }
    }
}

/// 沙箱文件系统访问级别。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FsAccessLevel {
    /// 无文件系统访问权限。
    None,
    /// 对指定路径的只读访问权限。
    ReadOnly,
    /// 对指定路径的读写访问权限。
    ReadWrite,
    /// 完整的文件系统访问权限（非沙箱）。
    Full,
}

/// 文件系统权限枚举，用于路径守卫。
///
/// 由 PathGuard 使用，强制执行文件系统访问限制。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FsPermission {
    /// 无文件系统访问权限。
    None,
    /// 工作区内只读访问权限。
    #[default]
    ReadOnly,
    /// 工作区内读写访问权限。
    ReadWrite,
    /// 完整文件系统访问权限（无限制）。
    FullAccess,
}

impl From<FsAccessLevel> for FsPermission {
    fn from(level: FsAccessLevel) -> Self {
        match level {
            FsAccessLevel::None => FsPermission::None,
            FsAccessLevel::ReadOnly => FsPermission::ReadOnly,
            FsAccessLevel::ReadWrite => FsPermission::ReadWrite,
            FsAccessLevel::Full => FsPermission::FullAccess,
        }
    }
}

impl From<FsPermission> for FsAccessLevel {
    fn from(perm: FsPermission) -> Self {
        match perm {
            FsPermission::None => FsAccessLevel::None,
            FsPermission::ReadOnly => FsAccessLevel::ReadOnly,
            FsPermission::ReadWrite => FsAccessLevel::ReadWrite,
            FsPermission::FullAccess => FsAccessLevel::Full,
        }
    }
}

/// 检查路径是否在根目录下。
///
/// 规范化路径并检查前缀匹配。
/// 通过检查路径分隔符，确保 `/workspace2` 不会匹配 `/workspace`。
pub fn path_is_under(path: &str, root: &str) -> bool {
    let Some(path_components) = lexical_components(path) else {
        return false;
    };
    let Some(root_components) = lexical_components(root) else {
        return false;
    };

    root_components.len() <= path_components.len()
        && root_components.iter().zip(path_components.iter()).all(
            |(root_component, path_component)| {
                if cfg!(target_os = "windows") {
                    root_component.eq_ignore_ascii_case(path_component)
                } else {
                    root_component == path_component
                }
            },
        )
}

/// 在词法层面规范化跨平台路径，同时拒绝向上遍历锚点的尝试。
/// 此辅助函数故意不访问文件系统；安全决策必须使用下方的 `resolved_path_is_under`。
fn lexical_components(value: &str) -> Option<Vec<String>> {
    let normalized = value.replace('\\', "/");
    let mut components = if normalized.starts_with("//") {
        vec!["<unc>".to_string()]
    } else if normalized.starts_with('/') {
        vec!["<root>".to_string()]
    } else {
        Vec::new()
    };
    let anchor_len = components.len();
    for component in normalized.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                if components.len() == anchor_len {
                    return None;
                }
                components.pop();
            }
            other => components.push(other.to_owned()),
        }
    }
    Some(components)
}

/// 解析现有路径，或解析新写入目标最近的现有祖先。可捕获 Unix 符号链接及 Windows 联接/重解析遍历。
fn resolve_existing_ancestor(path: &Path) -> Option<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let normalized = normalize_native_path(&absolute)?;
    let mut existing = normalized.as_path();
    let mut missing = Vec::new();

    while !existing.exists() {
        missing.push(existing.file_name()?.to_os_string());
        existing = existing.parent()?;
    }

    let mut resolved = std::fs::canonicalize(existing).ok()?;
    for component in missing.iter().rev() {
        resolved.push(component);
    }
    normalize_native_path(&resolved)
}

fn normalize_native_path(path: &Path) -> Option<PathBuf> {
    let mut output = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !output.pop() {
                    return None;
                }
            }
            other => output.push(other.as_os_str()),
        }
    }
    Some(normalize_windows_verbatim_path(output))
}

fn normalize_windows_verbatim_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

/// 基于文件系统的包容性检查，用于每个沙箱授权路径。
/// 根目录必须存在；缺失的目标通过其最近的现有祖先进行检查，
/// 从而防止通过符号链接创建文件来逃逸。
pub(crate) fn resolved_path_is_under(path: impl AsRef<Path>, root: impl AsRef<Path>) -> bool {
    let Some(resolved_path) = resolve_existing_ancestor(path.as_ref()) else {
        return false;
    };
    let Ok(resolved_root) = std::fs::canonicalize(root.as_ref()) else {
        return false;
    };
    let resolved_root = normalize_windows_verbatim_path(resolved_root);

    #[cfg(windows)]
    {
        let path_text = resolved_path
            .to_string_lossy()
            .replace('\\', "/")
            .to_lowercase();
        let root_text = resolved_root
            .to_string_lossy()
            .replace('\\', "/")
            .to_lowercase();
        path_text == root_text || path_text.starts_with(&(root_text + "/"))
    }
    #[cfg(not(windows))]
    {
        resolved_path.starts_with(resolved_root)
    }
}

/// 沙箱网络访问级别。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NetworkAccessLevel {
    /// 无网络访问权限。
    Disabled,
    /// 仅允许指定的主机/端口。
    Restricted,
    /// 完整网络访问权限。
    Full,
}

/// 网络权限枚举，用于执行器。
///
/// 由 SandboxExecutor 使用，控制网络访问权限。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NetworkPermission {
    /// 无网络访问权限。
    #[default]
    DenyAll,
    /// 完整网络访问权限。
    AllowAll,
}

impl From<NetworkAccessLevel> for NetworkPermission {
    fn from(level: NetworkAccessLevel) -> Self {
        match level {
            NetworkAccessLevel::Disabled => NetworkPermission::DenyAll,
            NetworkAccessLevel::Restricted => NetworkPermission::DenyAll, // Restricted 需要显式配置
            NetworkAccessLevel::Full => NetworkPermission::AllowAll,
        }
    }
}

/// 执行器的沙箱配置。
///
/// 操作系统级沙箱隔离的配置。
#[derive(Clone, Debug)]
pub struct SandboxConfig {
    /// 工作区根目录。
    pub workspace_root: PathBuf,
    /// 文件系统权限。
    pub fs_permission: FsPermission,
    /// 网络权限。
    pub network_permission: NetworkPermission,
    /// 资源配额。
    pub resource_quota: ResourceQuota,
    /// 允许的命令白名单。
    pub allowed_commands: Vec<String>,
    /// 拒绝的命令黑名单。
    pub denied_commands: Vec<String>,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            workspace_root: PathBuf::from("/tmp"),
            fs_permission: FsPermission::ReadWrite,
            network_permission: NetworkPermission::DenyAll,
            resource_quota: ResourceQuota::default(),
            allowed_commands: Vec::new(),
            denied_commands: vec![
                "rm".to_string(),
                "mkfs".to_string(),
                "dd".to_string(),
                "format".to_string(),
            ],
        }
    }
}

impl SandboxConfig {
    /// 使用工作区根目录创建新的沙箱配置。
    pub fn new(workspace_root: PathBuf) -> Self {
        Self {
            workspace_root,
            ..Default::default()
        }
    }

    /// 设置文件系统权限。
    pub fn with_fs_permission(mut self, perm: FsPermission) -> Self {
        self.fs_permission = perm;
        self
    }

    /// 设置网络权限。
    pub fn with_network_permission(mut self, perm: NetworkPermission) -> Self {
        self.network_permission = perm;
        self
    }

    /// 设置资源配额。
    pub fn with_resource_quota(mut self, quota: ResourceQuota) -> Self {
        self.resource_quota = quota;
        self
    }

    /// 添加允许的命令。
    pub fn allow_command(mut self, cmd: impl Into<String>) -> Self {
        self.allowed_commands.push(cmd.into());
        self
    }

    /// 添加拒绝的命令。
    pub fn deny_command(mut self, cmd: impl Into<String>) -> Self {
        self.denied_commands.push(cmd.into());
        self
    }
}

/// 执行器的沙箱核心结构体。
///
/// 保存沙箱状态和验证逻辑。
/// 注意：历史记录由执行器存储，而非此处。
#[derive(Clone, Debug)]
pub struct Sandbox {
    /// 配置。
    pub config: SandboxConfig,
    /// 执行历史（由执行器模块存储）。
    pub history: Vec<ExecutionRecord>,
}

/// 用于历史跟踪的简单执行记录。
#[derive(Clone, Debug, Default)]
pub struct ExecutionRecord {
    /// 执行的命令。
    pub command: String,
    /// 执行是否成功。
    pub success: bool,
    /// 执行持续时间（毫秒）。
    pub duration_ms: u64,
}

impl Sandbox {
    /// 使用配置创建新的沙箱。
    pub fn new(config: SandboxConfig) -> Self {
        Self {
            config,
            history: Vec::new(),
        }
    }

    /// 在执行前验证命令。
    pub fn validate_command(&self, command: &str) -> Result<(), SandboxError> {
        // 检查拒绝的命令
        let cmd_base = command.split_whitespace().next().unwrap_or(command);
        if self
            .config
            .denied_commands
            .iter()
            .any(|d| command_name_matches(cmd_base, d))
        {
            return Err(SandboxError::PermissionDenied(format!(
                "Command '{}' is denied by sandbox policy",
                command
            )));
        }

        // 白名单非空时，检查允许的命令
        if !self.config.allowed_commands.is_empty() {
            if !self
                .config
                .allowed_commands
                .iter()
                .any(|a| command_name_matches(cmd_base, a))
            {
                return Err(SandboxError::PermissionDenied(format!(
                    "Command '{}' is not in allowed list",
                    command
                )));
            }
        }

        Ok(())
    }

    /// 验证文件访问权限。
    pub fn validate_file_access(&self, path: &str, write: bool) -> Result<(), SandboxError> {
        if self.config.fs_permission == FsPermission::FullAccess {
            return Ok(());
        }

        if self.config.fs_permission == FsPermission::None {
            return Err(SandboxError::PermissionDenied(format!(
                "Filesystem access denied: {}",
                path
            )));
        }

        if write && self.config.fs_permission == FsPermission::ReadOnly {
            return Err(SandboxError::PermissionDenied(format!(
                "Write access denied: {}",
                path
            )));
        }

        if !resolved_path_is_under(path, &self.config.workspace_root) {
            return Err(SandboxError::PathEscape(format!(
                "Path '{}' is outside sandbox workspace",
                path
            )));
        }

        Ok(())
    }

    /// 验证网络访问权限。
    pub fn validate_network_access(&self, host: &str) -> Result<(), SandboxError> {
        if self.config.network_permission == NetworkPermission::AllowAll {
            return Ok(());
        }

        Err(SandboxError::PermissionDenied(format!(
            "Network access denied to '{}'",
            host
        )))
    }
}

fn command_name_matches(command: &str, configured: &str) -> bool {
    let command = command.trim();
    let configured = configured.trim();
    if command == configured {
        return true;
    }
    command.strip_prefix(configured).is_some_and(|suffix| {
        suffix.starts_with('.') || suffix.starts_with('/') || suffix.starts_with('\\')
    })
}

/// 沙箱策略配置。
///
/// 受 Codex `SandboxPolicy` + PoemAI `NetworkSandboxPolicy` 启发。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SandboxPolicy {
    /// 使用的后端。
    pub backend: SandboxBackend,
    /// 文件系统访问配置。
    pub filesystem: FsPolicy,
    /// 网络访问配置。
    pub network: NetworkPolicy,
    /// 允许/传递的环境变量。
    pub allowed_env: Vec<String>,
    /// 最大执行时间（秒）。
    pub timeout_secs: u64,
    /// 最大内存（MB）。
    pub max_memory_mb: u64,
    /// 沙箱进程树中的最大进程数。
    #[serde(default = "default_max_processes")]
    pub max_processes: u32,
    /// 沙箱进程中的最大打开文件描述符数。
    #[serde(default = "default_max_open_files")]
    pub max_open_files: u32,
    /// 是否在可写根目录内保护工作区元数据（见 `protected_subpaths`）。
    /// 默认开启，使沙箱内命令无法写入 `.git/hooks`、`.poem/settings.json` 等。
    #[serde(default = "default_protect_workspace_metadata")]
    pub protect_workspace_metadata: bool,
    /// 相对于每个可写根目录、即使可写也要设为只读的子路径。
    /// 默认只保护 `.git/hooks` 与 `.git/config`（而非整个 `.git`），以免破坏 `git commit`。
    #[serde(default = "default_protected_subpaths")]
    pub protected_subpaths: Vec<String>,
}

const fn default_max_processes() -> u32 {
    64
}

const fn default_max_open_files() -> u32 {
    1024
}

const fn default_protect_workspace_metadata() -> bool {
    true
}

pub fn default_protected_subpaths() -> Vec<String> {
    [".git/hooks", ".git/config", ".poem", ".agents"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

impl Default for SandboxPolicy {
    fn default() -> Self {
        Self::strict()
    }
}

impl SandboxPolicy {
    /// 创建严格沙箱（无文件系统、无网络）。
    pub fn strict() -> Self {
        Self {
            backend: SandboxBackend::platform_default(),
            filesystem: FsPolicy {
                level: FsAccessLevel::None,
                readable_roots: vec![],
                writable_roots: vec![],
            },
            network: NetworkPolicy {
                level: NetworkAccessLevel::Disabled,
                allowed_hosts: vec![],
                denied_hosts: vec![],
                proxy: None,
            },
            allowed_env: vec!["PATH".to_string()],
            timeout_secs: 30,
            max_memory_mb: 256,
            max_processes: default_max_processes(),
            max_open_files: default_max_open_files(),
            protect_workspace_metadata: default_protect_workspace_metadata(),
            protected_subpaths: default_protected_subpaths(),
        }
    }

    /// 创建中等沙箱（只读文件系统、受限网络）。
    pub fn moderate() -> Self {
        Self {
            backend: SandboxBackend::platform_default(),
            filesystem: FsPolicy {
                level: FsAccessLevel::ReadOnly,
                readable_roots: vec!["/usr".to_string(), "/bin".to_string(), "/lib".to_string()],
                writable_roots: vec![],
            },
            network: NetworkPolicy {
                level: NetworkAccessLevel::Restricted,
                allowed_hosts: vec!["api.github.com".to_string()],
                denied_hosts: vec!["*".to_string()],
                proxy: None,
            },
            allowed_env: vec!["PATH".to_string(), "HOME".to_string()],
            timeout_secs: 60,
            max_memory_mb: 512,
            max_processes: default_max_processes(),
            max_open_files: default_max_open_files(),
            protect_workspace_metadata: default_protect_workspace_metadata(),
            protected_subpaths: default_protected_subpaths(),
        }
    }

    /// 创建宽松沙箱（完整文件系统、受限网络）。
    pub fn relaxed() -> Self {
        Self {
            backend: SandboxBackend::platform_default(),
            filesystem: FsPolicy {
                level: FsAccessLevel::Full,
                readable_roots: vec![],
                writable_roots: vec![],
            },
            network: NetworkPolicy {
                level: NetworkAccessLevel::Restricted,
                allowed_hosts: vec!["*".to_string()],
                denied_hosts: vec!["evil.com".to_string()],
                proxy: None,
            },
            allowed_env: vec!["*".to_string()],
            timeout_secs: 300,
            max_memory_mb: 1024,
            max_processes: default_max_processes(),
            max_open_files: default_max_open_files(),
            protect_workspace_metadata: default_protect_workspace_metadata(),
            protected_subpaths: default_protected_subpaths(),
        }
    }

    /// 添加可读根路径。
    pub fn with_readable_root(mut self, path: impl Into<String>) -> Self {
        self.filesystem.readable_roots.push(path.into());
        self
    }

    /// 添加可写根路径。
    pub fn with_writable_root(mut self, path: impl Into<String>) -> Self {
        self.filesystem.writable_roots.push(path.into());
        self.filesystem.level = FsAccessLevel::ReadWrite;
        self
    }

    /// 添加允许的主机。
    pub fn with_allowed_host(mut self, host: impl Into<String>) -> Self {
        self.network.allowed_hosts.push(host.into());
        self.network.level = NetworkAccessLevel::Restricted;
        self
    }

    /// 设置执行超时时间。
    pub fn with_timeout(mut self, secs: u64) -> Self {
        self.timeout_secs = secs;
        self
    }

    /// 设置最大内存。
    pub fn with_max_memory(mut self, mb: u64) -> Self {
        self.max_memory_mb = mb;
        self
    }

    /// 设置代理配置。
    pub fn with_proxy(mut self, proxy: ProxyConfig) -> Self {
        self.network.proxy = Some(proxy);
        self
    }

    /// 获取代理配置。
    pub fn proxy(&self) -> Option<&ProxyConfig> {
        self.network.proxy.as_ref()
    }

    /// 返回应在可写根目录内强制只读的路径（`writable_roots` × `protected_subpaths`）。
    ///
    /// 关闭 `protect_workspace_metadata` 时返回空列表。仅接受相对、且不含 `..`/根前缀的
    /// 子路径，避免配置把保护范围指向可写根目录之外。路径不做存在性检查，由各后端决定。
    pub fn protected_write_paths(&self) -> Vec<PathBuf> {
        if !self.protect_workspace_metadata {
            return Vec::new();
        }
        let mut paths = Vec::new();
        for root in &self.filesystem.writable_roots {
            // File grants have no metadata children. Appending `.git` to an
            // executable/output file creates an invalid path on Windows.
            if Path::new(root).is_file() {
                continue;
            }
            for sub in &self.protected_subpaths {
                let rel = Path::new(sub);
                let is_normal = !sub.is_empty()
                    && !rel.is_absolute()
                    && rel.components().all(|c| matches!(c, Component::Normal(_)));
                if is_normal {
                    paths.push(Path::new(root).join(rel));
                }
            }
        }
        paths
    }

    /// 检查是否允许对路径进行文件系统访问。
    pub fn check_fs_access(&self, path: &str, write: bool) -> bool {
        match self.filesystem.level {
            FsAccessLevel::Full => true,
            FsAccessLevel::None => false,
            FsAccessLevel::ReadOnly => {
                if write {
                    return false;
                }
                self.filesystem
                    .readable_roots
                    .iter()
                    .any(|r| resolved_path_is_under(path, r))
            }
            FsAccessLevel::ReadWrite => {
                if write {
                    self.filesystem
                        .writable_roots
                        .iter()
                        .any(|r| resolved_path_is_under(path, r))
                } else {
                    self.filesystem
                        .readable_roots
                        .iter()
                        .any(|r| resolved_path_is_under(path, r))
                        || self
                            .filesystem
                            .writable_roots
                            .iter()
                            .any(|r| resolved_path_is_under(path, r))
                }
            }
        }
    }

    /// 检查是否允许对主机进行网络访问。
    pub fn check_network_access(&self, host: &str) -> bool {
        match self.network.level {
            NetworkAccessLevel::Full => true,
            NetworkAccessLevel::Disabled => false,
            NetworkAccessLevel::Restricted => {
                // 优先检查拒绝列表
                if self.network.denied_hosts.iter().any(|d| {
                    d == "*" || d.eq_ignore_ascii_case(host) || host.ends_with(&format!(".{}", d))
                }) {
                    return false;
                }
                // 检查允许列表
                self.network.allowed_hosts.iter().any(|a| {
                    a == "*" || a.eq_ignore_ascii_case(host) || host.ends_with(&format!(".{}", a))
                })
            }
        }
    }
}

/// 文件系统策略。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FsPolicy {
    pub level: FsAccessLevel,
    pub readable_roots: Vec<String>,
    pub writable_roots: Vec<String>,
}

/// 网络策略。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NetworkPolicy {
    pub level: NetworkAccessLevel,
    pub allowed_hosts: Vec<String>,
    pub denied_hosts: Vec<String>,
    /// 代理配置（来自 poem-network-sandbox）。
    #[serde(default)]
    pub proxy: Option<ProxyConfig>,
}

/// 代理配置（合并自 poem-network-sandbox）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProxyConfig {
    /// HTTP 代理 URL。
    pub http: Option<String>,
    /// HTTPS 代理 URL。
    pub https: Option<String>,
    /// 不使用代理的域名。
    #[serde(default)]
    pub no_proxy: Vec<String>,
}

impl ProxyConfig {
    /// 创建新的代理配置。
    pub fn new() -> Self {
        Self {
            http: None,
            https: None,
            no_proxy: Vec::new(),
        }
    }

    /// 设置 HTTP 代理。
    pub fn with_http(mut self, url: impl Into<String>) -> Self {
        self.http = Some(url.into());
        self
    }

    /// 设置 HTTPS 代理。
    pub fn with_https(mut self, url: impl Into<String>) -> Self {
        self.https = Some(url.into());
        self
    }

    /// 添加不使用代理的域名。
    pub fn no_proxy(mut self, domain: impl Into<String>) -> Self {
        self.no_proxy.push(domain.into());
        self
    }

    /// 检查域名是否应该绕过代理。
    pub fn should_bypass(&self, domain: &str) -> bool {
        self.no_proxy
            .iter()
            .any(|p| domain == *p || domain.ends_with(&format!(".{}", p)))
    }

    /// 获取给定 URL 的代理 URL。
    pub fn proxy_for(&self, url: &str) -> Option<String> {
        if url.starts_with("https://") || url.starts_with("wss://") {
            self.https.clone()
        } else {
            self.http.clone()
        }
    }

    /// 转换为环境变量。
    pub fn to_env_vars(&self) -> std::collections::HashMap<String, String> {
        let mut vars = std::collections::HashMap::new();
        if let Some(ref http) = self.http {
            vars.insert("HTTP_PROXY".to_string(), http.clone());
            vars.insert("http_proxy".to_string(), http.clone());
        }
        if let Some(ref https) = self.https {
            vars.insert("HTTPS_PROXY".to_string(), https.clone());
            vars.insert("https_proxy".to_string(), https.clone());
        }
        if !self.no_proxy.is_empty() {
            let no_proxy = self.no_proxy.join(",");
            vars.insert("NO_PROXY".to_string(), no_proxy.clone());
            vars.insert("no_proxy".to_string(), no_proxy);
        }
        vars
    }
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self::new()
    }
}

/// 沙箱执行结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SandboxResult {
    /// 退出码。
    pub exit_code: i32,
    /// 标准输出。
    pub stdout: String,
    /// 标准错误。
    pub stderr: String,
    /// 执行持续时间（毫秒）。
    pub duration_ms: u64,
    /// 执行是否因超时而被终止。
    pub timed_out: bool,
    /// 执行是否因内存限制而被终止。
    pub oom_killed: bool,
    /// 执行是否成功（退出码为 0，且未超时/内存不足）。
    #[serde(default)]
    pub success: bool,
    /// 资源使用快照。
    #[serde(default)]
    pub resource_usage: ResourceUsage,
}

impl SandboxResult {
    /// 将执行持续时间作为 Duration 返回。
    pub fn duration(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.duration_ms)
    }

    pub fn success() -> Self {
        Self {
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
            duration_ms: 0,
            timed_out: false,
            oom_killed: false,
            success: true,
            resource_usage: ResourceUsage::default(),
        }
    }

    pub fn timeout() -> Self {
        Self {
            exit_code: -1,
            stdout: String::new(),
            stderr: "Execution timed out".to_string(),
            duration_ms: 0,
            timed_out: true,
            oom_killed: false,
            success: false,
            resource_usage: ResourceUsage::default(),
        }
    }

    pub fn denied() -> Self {
        Self {
            exit_code: -2,
            stdout: String::new(),
            stderr: "Execution denied by sandbox policy".to_string(),
            duration_ms: 0,
            timed_out: false,
            oom_killed: false,
            success: false,
            resource_usage: ResourceUsage::default(),
        }
    }
}

/// 资源配额配置。
///
/// 定义内存、文件句柄、进程和 CPU 时间限制。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceQuota {
    /// 最大内存（字节）。
    pub max_memory: u64,
    /// 最大打开文件数。
    pub max_open_files: u32,
    /// 最大子进程数。
    pub max_processes: u32,
    /// 最大 CPU 时间。
    pub max_cpu_time: std::time::Duration,
}

impl Default for ResourceQuota {
    fn default() -> Self {
        Self {
            max_memory: 256 * 1024 * 1024, // 256 MB
            max_open_files: 1024,
            max_processes: 64,
            max_cpu_time: std::time::Duration::from_secs(30),
        }
    }
}

impl ResourceQuota {
    /// 使用默认限制创建新的资源配额。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置最大内存（字节）。
    pub fn with_memory(mut self, bytes: u64) -> Self {
        self.max_memory = bytes;
        self
    }

    /// 设置最大打开文件数。
    pub fn with_open_files(mut self, count: u32) -> Self {
        self.max_open_files = count;
        self
    }

    /// 设置最大进程数。
    pub fn with_processes(mut self, count: u32) -> Self {
        self.max_processes = count;
        self
    }

    /// 设置最大 CPU 时间。
    pub fn with_cpu_time(mut self, duration: std::time::Duration) -> Self {
        self.max_cpu_time = duration;
        self
    }
}

/// 当前资源使用快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceUsage {
    /// 已使用的内存（字节）。
    pub memory: u64,
    /// 打开的文件数。
    pub open_files: u32,
    /// 子进程数。
    pub processes: u32,
    /// 已使用的 CPU 时间。
    pub cpu_time: std::time::Duration,
}

impl Default for ResourceUsage {
    fn default() -> Self {
        Self {
            memory: 0,
            open_files: 0,
            processes: 0,
            cpu_time: std::time::Duration::ZERO,
        }
    }
}

/// 沙箱后端 trait。
///
/// 每个平台实现此 trait 以提供沙箱功能。
#[async_trait]
pub trait SandboxBackendImpl: Send + Sync {
    /// 检查此后端在当前系统上是否可用。
    fn is_available(&self) -> bool;

    /// 检查此后端是否能够强制执行请求策略中的所有限制。
    fn supports_policy(&self, _policy: &SandboxPolicy) -> bool {
        self.is_available()
    }

    /// 在沙箱中执行命令。
    async fn execute(
        &self,
        program: &str,
        args: &[String],
        env: HashMap<String, String>,
        cwd: Option<PathBuf>,
        policy: &SandboxPolicy,
    ) -> crate::error::SandboxOpResult<SandboxResult>;

    async fn execute_controlled(
        &self,
        program: &str,
        args: &[String],
        env: HashMap<String, String>,
        cwd: Option<PathBuf>,
        policy: &SandboxPolicy,
        cancellation_token: SandboxCancellationToken,
    ) -> crate::error::SandboxOpResult<SandboxResult> {
        if cancellation_token.is_cancelled() {
            return Err(crate::error::SandboxError::Cancelled);
        }
        self.execute(program, args, env, cwd, policy).await
    }

    /// 转换命令以在沙箱中执行。
    fn transform_command(
        &self,
        program: &str,
        args: &[String],
        policy: &SandboxPolicy,
    ) -> crate::error::SandboxOpResult<(String, Vec<String>)>;

    /// 获取后端类型。
    fn backend_type(&self) -> SandboxBackend;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_test_directory(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "poem-sandbox-common-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn test_platform_default() {
        let backend = SandboxBackend::platform_default();
        #[cfg(target_os = "linux")]
        assert_eq!(backend, SandboxBackend::LinuxLandlock);
        #[cfg(target_os = "macos")]
        assert_eq!(backend, SandboxBackend::MacosSeatbelt);
        #[cfg(target_os = "windows")]
        assert_eq!(backend, SandboxBackend::WindowsJobObject);
    }

    #[test]
    fn test_policy_check() {
        // 使用 relaxed() 进行文件系统访问测试
        let policy = SandboxPolicy::relaxed().with_allowed_host("api.github.com");

        assert!(policy.check_fs_access("/tmp/file.txt", false));
        assert!(policy.check_fs_access("/tmp/file.txt", true));
        assert!(policy.check_network_access("api.github.com"));
        assert!(!policy.check_network_access("evil.com"));
    }

    #[test]
    fn test_result_success() {
        let result = SandboxResult::success();
        assert_eq!(result.exit_code, 0);
        assert!(!result.timed_out);
    }

    #[test]
    fn lexical_containment_rejects_parent_escape_and_anchor_mismatch() {
        assert!(!path_is_under("/workspace/../etc/passwd", "/workspace"));
        assert!(!path_is_under("workspace/file", "/workspace"));
        assert!(path_is_under("/workspace/src/lib.rs", "/workspace"));
    }

    #[test]
    fn sandbox_and_policy_share_resolved_containment_for_new_targets() {
        let base = temporary_test_directory("policy");
        let workspace = base.join("workspace");
        let outside = base.join("outside");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let sandbox = Sandbox::new(SandboxConfig::new(workspace.clone()));
        let policy = SandboxPolicy::strict().with_writable_root(workspace.display().to_string());
        let inside = workspace.join("new/deep/file.txt");
        let escaped = workspace.join("../outside/secret.txt");

        assert!(
            sandbox
                .validate_file_access(inside.to_str().unwrap(), true)
                .is_ok()
        );
        assert!(policy.check_fs_access(inside.to_str().unwrap(), true));
        assert!(
            sandbox
                .validate_file_access(escaped.to_str().unwrap(), true)
                .is_err()
        );
        assert!(!policy.check_fs_access(escaped.to_str().unwrap(), true));

        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn resolved_containment_rejects_symlink_for_missing_write_target() {
        use std::os::unix::fs::symlink;

        let base = temporary_test_directory("symlink");
        let workspace = base.join("workspace");
        let outside = base.join("outside");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        symlink(&outside, workspace.join("link")).unwrap();

        assert!(!resolved_path_is_under(
            workspace.join("link/new/file.txt"),
            &workspace
        ));
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn protected_write_paths_cover_writable_roots_and_respect_toggle() {
        let mut policy = SandboxPolicy::relaxed().with_writable_root("/work");
        let paths = policy.protected_write_paths();
        assert!(paths.contains(&PathBuf::from("/work/.git/hooks")));
        assert!(paths.contains(&PathBuf::from("/work/.git/config")));
        assert!(paths.contains(&PathBuf::from("/work/.poem")));
        // .git 本身不应被整体保护，否则 git commit 会失败。
        assert!(!paths.contains(&PathBuf::from("/work/.git")));

        policy.protect_workspace_metadata = false;
        assert!(policy.protected_write_paths().is_empty());
    }

    #[test]
    fn protected_subpaths_reject_escape_attempts() {
        let mut policy = SandboxPolicy::relaxed().with_writable_root("/work");
        policy.protected_subpaths = vec![
            "/etc".to_string(),
            "../outside".to_string(),
            String::new(),
            ".poem".to_string(),
        ];
        assert_eq!(
            policy.protected_write_paths(),
            vec![PathBuf::from("/work/.poem")]
        );
    }
}
