//! 配置应用集成模块。
//!
//! 将 poem-config 配置应用到执行流程。
//!
//! # 功能
//! - Model 配置应用
//! - Permission 规则应用
//! - MCP 配置应用
//! - Memory 配置应用
//! - Hook 配置应用

#[cfg(feature = "config-integration")]
use poem_config::{ApiConfig, MemoryConfig, PermissionsConfig, ResolvedConfig, SessionConfig};
use poem_protocol::PermissionBehavior;
#[cfg(feature = "config-integration")]
use std::collections::HashMap;
use std::time::Duration;
use tracing::warn;

/// Provider 配置。
#[derive(Debug, Clone)]
pub struct ProviderConfig {
    pub provider_name: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub max_tokens: u32,
    pub temperature: f64,
    pub timeout: Duration,
    pub max_retries: u32,
    pub retry_interval: Duration,
    pub proxy_url: Option<String>,
}

impl ProviderConfig {
    /// 创建默认配置。
    pub fn default_anthropic() -> Self {
        Self {
            provider_name: "anthropic".to_string(),
            base_url: "https://api.anthropic.com".to_string(),
            api_key: String::new(),
            model: "claude-sonnet-4-6".to_string(),
            max_tokens: 4096,
            temperature: 1.0,
            timeout: Duration::from_secs(300),
            max_retries: 3,
            retry_interval: Duration::from_secs(1),
            proxy_url: None,
        }
    }
}

/// 权限规则。
#[derive(Debug, Clone)]
pub struct PermissionRules {
    pub allow: Vec<String>,
    pub deny: Vec<String>,
    pub ask: Vec<String>,
    pub additional_directories: Vec<String>,
}

impl Default for PermissionRules {
    fn default() -> Self {
        Self {
            allow: Vec::new(),
            deny: Vec::new(),
            ask: Vec::new(),
            additional_directories: Vec::new(),
        }
    }
}

/// 内存设置。
#[derive(Debug, Clone)]
pub struct MemorySettings {
    pub auto_memory_enabled: bool,
    pub auto_memory_directory: std::path::PathBuf,
    pub auto_dream_enabled: bool,
    pub team_memory_enabled: bool,
    pub team_memory_directory: std::path::PathBuf,
}

impl Default for MemorySettings {
    fn default() -> Self {
        Self {
            auto_memory_enabled: false,
            auto_memory_directory: std::path::PathBuf::from(".poemai/memory"),
            auto_dream_enabled: false,
            team_memory_enabled: false,
            team_memory_directory: std::path::PathBuf::from(".poemai/team"),
        }
    }
}

/// 会话设置。
#[derive(Debug, Clone, Default)]
pub struct SessionSettings {
    pub system_prompt: Option<String>,
    pub append_system_prompt: Option<String>,
    pub user_prompt_prefix: Option<String>,
    pub user_prompt_suffix: Option<String>,
}

#[cfg(feature = "config-integration")]
/// 配置应用器。
///
/// 将配置应用到各个子系统。
pub struct ConfigApplier {
    /// 已解析的配置。
    config: ResolvedConfig,
}

#[cfg(feature = "config-integration")]
impl ConfigApplier {
    /// 创建新的配置应用器。
    pub fn new(config: ResolvedConfig) -> Self {
        Self { config }
    }

    /// 获取 API 配置。
    pub fn get_api_config(&self) -> &ApiConfig {
        &self.config.project.api
    }

    /// 获取权限配置。
    pub fn get_permissions_config(&self) -> &PermissionsConfig {
        &self.config.project.permissions
    }

    /// 获取内存配置。
    pub fn get_memory_config(&self) -> &MemoryConfig {
        &self.config.project.memory
    }

    /// 获取会话配置。
    pub fn get_session_config(&self) -> &SessionConfig {
        &self.config.project.session
    }

    /// 应用 API 配置到 Provider。
    pub fn apply_to_provider_config(&self) -> ProviderConfig {
        let api = &self.config.project.api;

        ProviderConfig {
            provider_name: api
                .provider
                .clone()
                .unwrap_or_else(|| "anthropic".to_string()),
            base_url: api
                .base_url
                .clone()
                .unwrap_or_else(|| "https://api.anthropic.com".to_string()),
            api_key: api.api_key.clone().unwrap_or_default(),
            model: api
                .model
                .clone()
                .unwrap_or_else(|| "claude-sonnet-4-6".to_string()),
            max_tokens: api
                .max_tokens
                .unwrap_or(4096)
                .clamp(1, poem_api::MAX_PROVIDER_MAX_TOKENS as u32),
            temperature: api.temperature.unwrap_or(1.0),
            timeout: Duration::from_millis(api.timeout_ms.unwrap_or(300000)),
            max_retries: api.retry_count.unwrap_or(3),
            retry_interval: Duration::from_millis(api.retry_interval_ms.unwrap_or(1000)),
            proxy_url: api.proxy_url.clone(),
        }
    }

    /// 应用权限配置到权限行为。
    pub fn apply_to_permission_behavior(&self, mode: &str) -> PermissionBehavior {
        parse_permission_behavior(mode)
    }

    /// 应用权限规则到权限规则列表。
    pub fn apply_to_permission_rules(&self) -> PermissionRules {
        let perms = &self.config.project.permissions;

        PermissionRules {
            allow: perms.allow.clone(),
            deny: perms.deny.clone(),
            ask: perms.ask.clone(),
            additional_directories: perms.additional_directories.clone(),
        }
    }

    /// 应用内存配置。
    pub fn apply_to_memory_config(&self) -> MemorySettings {
        let memory = &self.config.project.memory;

        MemorySettings {
            auto_memory_enabled: memory.auto_memory_enabled.unwrap_or(false),
            auto_memory_directory: memory
                .auto_memory_directory
                .clone()
                .unwrap_or_else(|| std::path::PathBuf::from(".poemai/memory")),
            auto_dream_enabled: memory.auto_dream_enabled.unwrap_or(false),
            team_memory_enabled: memory.team_memory_enabled,
            team_memory_directory: memory
                .team_memory_directory
                .clone()
                .unwrap_or_else(|| std::path::PathBuf::from(".poemai/team")),
        }
    }

    /// 应用会话配置。
    pub fn apply_to_session_config(&self) -> SessionSettings {
        let session = &self.config.project.session;

        SessionSettings {
            system_prompt: session.system_prompt.clone(),
            append_system_prompt: session.append_system_prompt.clone(),
            // SessionConfig 无 user_prompt_prefix/suffix 字段，保留为 None
            //（SessionSettings 保留这两个字段供未来扩展，但当前配置层未提供）
            user_prompt_prefix: None,
            user_prompt_suffix: None,
        }
    }

    /// 检查是否启用插件。
    pub fn is_plugin_enabled(&self, plugin_name: &str) -> bool {
        self.config
            .project
            .enabled_plugins
            .contains(&plugin_name.to_string())
    }

    /// 获取启用的插件列表。
    pub fn get_enabled_plugins(&self) -> Vec<String> {
        self.config.project.enabled_plugins.clone()
    }

    /// 获取环境变量覆盖。
    pub fn get_env_overrides(&self) -> HashMap<String, String> {
        self.config
            .project
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// 获取语言配置。
    pub fn get_language(&self) -> String {
        self.config.project.language.clone()
    }

    /// 获取 Provider 名称。
    pub fn get_provider_name(&self) -> String {
        self.config.provider.clone()
    }

    /// 获取权限模式。
    pub fn get_permission_mode(&self) -> String {
        self.config.permission_mode.clone()
    }

    /// 获取 UI 模式。
    pub fn get_ui_mode(&self) -> String {
        self.config.ui_mode.clone()
    }

    /// 渲染配置摘要（脱敏）。
    pub fn render_summary(&self) -> String {
        self.config.render_redacted_summary()
    }
}

/// 配置应用上下文。
///
/// 用于传递已应用的配置到执行流程。
pub struct ConfigContext {
    /// Provider 配置。
    pub provider: ProviderConfig,
    /// 权限规则。
    pub permissions: PermissionRules,
    /// 内存设置。
    pub memory: MemorySettings,
    /// 会话设置。
    pub session: SessionSettings,
    /// 权限行为。
    pub permission_behavior: PermissionBehavior,
    /// 启用的插件。
    pub enabled_plugins: Vec<String>,
    /// 语言。
    pub language: String,
}

#[cfg(feature = "config-integration")]
impl ConfigContext {
    /// 从配置应用器创建上下文。
    pub fn from_applier(applier: &ConfigApplier) -> Self {
        Self {
            provider: applier.apply_to_provider_config(),
            permissions: applier.apply_to_permission_rules(),
            memory: applier.apply_to_memory_config(),
            session: applier.apply_to_session_config(),
            permission_behavior: applier
                .apply_to_permission_behavior(&applier.get_permission_mode()),
            enabled_plugins: applier.get_enabled_plugins(),
            language: applier.get_language(),
        }
    }

    /// 从 ResolvedConfig 创建上下文。
    pub fn from_config(config: ResolvedConfig) -> Self {
        let applier = ConfigApplier::new(config);
        Self::from_applier(&applier)
    }
}

#[cfg(not(feature = "config-integration"))]
impl ConfigContext {
    /// 创建默认上下文。
    pub fn default_context() -> Self {
        Self {
            provider: ProviderConfig::default_anthropic(),
            permissions: PermissionRules::default(),
            memory: MemorySettings::default(),
            session: SessionSettings::default(),
            permission_behavior: PermissionBehavior::Ask,
            enabled_plugins: Vec::new(),
            language: "zh".to_string(),
        }
    }
}

/// 解析权限行为。
pub fn parse_permission_behavior(mode: &str) -> PermissionBehavior {
    poem_protocol::permission_behavior_for_mode(mode).unwrap_or_else(|| {
        warn!("Unknown permission mode: {}, using Ask", mode);
        PermissionBehavior::Ask
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_config_default() {
        let config = ProviderConfig::default_anthropic();
        assert_eq!(config.provider_name, "anthropic");
        assert_eq!(config.model, "claude-sonnet-4-6");
    }

    #[test]
    fn permission_rules_default() {
        let rules = PermissionRules::default();
        assert!(rules.allow.is_empty());
        assert!(rules.deny.is_empty());
    }

    #[test]
    fn memory_settings_default() {
        let settings = MemorySettings::default();
        assert!(!settings.auto_memory_enabled);
        assert!(!settings.team_memory_enabled);
    }

    #[test]
    fn parse_permission_behavior_test() {
        for mode in ["plan", "acceptEdits", " AUTO ", "unknown"] {
            assert!(matches!(
                parse_permission_behavior(mode),
                PermissionBehavior::Ask
            ));
        }
        assert!(matches!(
            parse_permission_behavior("dontAsk"),
            PermissionBehavior::Deny
        ));
        assert!(matches!(
            parse_permission_behavior("ask"),
            PermissionBehavior::Ask
        ));
        assert!(matches!(
            parse_permission_behavior("auto"),
            PermissionBehavior::Ask
        ));
        assert!(matches!(
            parse_permission_behavior("bypassPermissions"),
            PermissionBehavior::Allow
        ));
    }

    #[test]
    fn session_settings_default() {
        let settings = SessionSettings::default();
        assert!(settings.system_prompt.is_none());
        assert!(settings.append_system_prompt.is_none());
    }

    #[test]
    #[cfg(not(feature = "config-integration"))]
    fn config_context_default() {
        let ctx = ConfigContext::default_context();
        assert_eq!(ctx.language, "zh");
        assert!(ctx.enabled_plugins.is_empty());
    }
}
