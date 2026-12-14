//! 桥接配置类型。

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// 桥接模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BridgeMode {
    /// 带环境层的 V1 模式。
    V1,
    /// 不带环境层的 V2 模式。
    V2,
}

/// 会话创建模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpawnMode {
    /// 在当前目录中的单个会话。
    SingleSession,
    /// 在工作树目录中的会话。
    Worktree,
    /// 在同一目录中的会话。
    SameDir,
}

impl Default for SpawnMode {
    fn default() -> Self {
        SpawnMode::SingleSession
    }
}

/// 桥接配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeConfig {
    /// 工作目录。
    pub dir: PathBuf,
    /// 用于标识的机器名称。
    pub machine_name: String,
    /// Git 分支名称。
    pub branch: Option<String>,
    /// Git 仓库 URL。
    pub git_repo_url: Option<String>,
    /// 最大并发会话数。
    pub max_sessions: usize,
    /// 创建模式。
    pub spawn_mode: SpawnMode,
    /// 桥接端点 URL。
    pub bridge_url: String,
    /// API 基础 URL。
    pub api_base_url: String,
    /// 会话入口 URL。
    pub session_ingress_url: String,
    /// 工作器类型标识符。
    pub worker_type: String,
    /// 环境 ID（V1）。
    pub environment_id: Option<String>,
    /// 要复用的会话 ID。
    pub reuse_session_id: Option<String>,
    /// 权限模式。
    pub permission_mode: Option<String>,
    /// 详细日志。
    pub verbose: bool,
    /// 调试文件路径。
    pub debug_file: Option<PathBuf>,
}

impl BridgeConfig {
    /// 创建新的桥接配置。
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            machine_name: default_machine_name(),
            branch: None,
            git_repo_url: None,
            max_sessions: 10,
            spawn_mode: SpawnMode::default(),
            bridge_url: default_bridge_url(),
            api_base_url: default_api_base_url(),
            session_ingress_url: default_session_ingress_url(),
            worker_type: "poem-cli".to_string(),
            environment_id: None,
            reuse_session_id: None,
            permission_mode: None,
            verbose: false,
            debug_file: None,
        }
    }

    /// 设置机器名称。
    pub fn with_machine_name(mut self, name: impl Into<String>) -> Self {
        self.machine_name = name.into();
        self
    }

    /// 设置分支。
    pub fn with_branch(mut self, branch: impl Into<String>) -> Self {
        self.branch = Some(branch.into());
        self
    }

    /// 设置 Git 仓库 URL。
    pub fn with_git_repo_url(mut self, url: impl Into<String>) -> Self {
        self.git_repo_url = Some(url.into());
        self
    }

    /// 设置创建模式。
    pub fn with_spawn_mode(mut self, mode: SpawnMode) -> Self {
        self.spawn_mode = mode;
        self
    }

    /// 设置环境 ID（V1 模式）。
    pub fn with_environment_id(mut self, id: impl Into<String>) -> Self {
        self.environment_id = Some(id.into());
        self
    }

    /// 设置要复用的会话 ID。
    pub fn with_reuse_session_id(mut self, id: impl Into<String>) -> Self {
        self.reuse_session_id = Some(id.into());
        self
    }

    /// 设置权限模式。
    pub fn with_permission_mode(mut self, mode: impl Into<String>) -> Self {
        self.permission_mode = Some(mode.into());
        self
    }

    /// 启用详细日志。
    pub fn with_verbose(mut self, verbose: bool) -> Self {
        self.verbose = verbose;
        self
    }

    /// 检查是否为 V2 模式。
    pub fn is_v2(&self) -> bool {
        self.environment_id.is_none()
    }
}

/// 默认机器名称。
fn default_machine_name() -> String {
    std::env::var("POEM_MACHINE_NAME")
        .ok()
        .or_else(|| hostname::get().ok().and_then(|h| h.into_string().ok()))
        .unwrap_or_else(|| "unknown".to_string())
}

/// 默认桥接 URL。
fn default_bridge_url() -> String {
    std::env::var("POEM_BRIDGE_URL").unwrap_or_else(|_| "https://bridge.poemai.com".to_string())
}

/// 默认 API 基础 URL。
fn default_api_base_url() -> String {
    std::env::var("POEM_API_BASE_URL").unwrap_or_else(|_| "https://api.poemai.com".to_string())
}

/// 默认会话入口 URL。
fn default_session_ingress_url() -> String {
    std::env::var("POEM_SESSION_INGRESS_URL")
        .unwrap_or_else(|_| "https://ingress.poemai.com".to_string())
}

/// 刷新门配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlushGateConfig {
    /// 强制刷新前的最大队列大小。
    pub max_queue_size: usize,
    /// 强制刷新前的最长等待时间。
    pub max_wait_ms: u64,
    /// 是否正在刷新。
    #[serde(skip)]
    pub is_flushing: bool,
}

impl Default for FlushGateConfig {
    fn default() -> Self {
        Self {
            max_queue_size: 1000,
            max_wait_ms: 5000,
            is_flushing: false,
        }
    }
}

/// 令牌刷新配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenRefreshConfig {
    /// 到期前的刷新缓冲时间（秒）。
    pub refresh_buffer_secs: u64,
    /// 最大重试次数。
    pub max_retries: usize,
    /// 重试延迟（秒）。
    pub retry_delay_secs: u64,
}

impl Default for TokenRefreshConfig {
    fn default() -> Self {
        Self {
            refresh_buffer_secs: 300, // 5 minutes before expiry
            max_retries: 3,
            retry_delay_secs: 1,
        }
    }
}
