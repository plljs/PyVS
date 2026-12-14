use std::time::Duration;

/// 远程运行配置。
///
/// 配置描述 bridge 队列、超时和日志脱敏边界。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteConfig {
    /// 默认超时时间。
    pub timeout: Duration,
    /// 最大缓存条目数。
    pub cache_limit: usize,
    /// 是否启用 secret 脱敏。
    pub redact_secrets: bool,
}

impl Default for RemoteConfig {
    /// 创建默认远程配置。
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(5),
            cache_limit: 128,
            redact_secrets: true,
        }
    }
}

/// 远程运行时依赖。
///
/// 运行时保存可注入配置，便于测试和后续真实 websocket 接入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteRuntime {
    /// 远程配置。
    pub config: RemoteConfig,
}

impl RemoteRuntime {
    /// 使用指定配置创建运行时。
    ///
    /// `config` 是远程配置；返回值不启动网络连接。
    pub fn new(config: RemoteConfig) -> Self {
        Self { config }
    }
}
