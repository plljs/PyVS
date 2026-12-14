//! 插件服务。
//!
//! 本模块对齐 TS `services/plugins/`，提供插件管理功能。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

// ─── Plugin Types ────────────────────────────────────────────────────────────

/// 插件状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginState {
    /// 已发现。
    Discovered,
    /// 已安装。
    Installed,
    /// 已启用。
    Enabled,
    /// 已禁用。
    Disabled,
    /// 安装中。
    Installing,
    /// 更新中。
    Updating,
    /// 错误。
    Error(String),
}

/// 插件类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginType {
    /// 工具插件。
    Tool,
    /// 钩子插件。
    Hook,
    /// 提供者插件。
    Provider,
    /// 主题插件。
    Theme,
    /// 自定义。
    Custom(String),
}

/// 插件信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginInfo {
    /// 插件 ID。
    pub id: String,
    /// 插件名称。
    pub name: String,
    /// 插件版本。
    pub version: String,
    /// 插件描述。
    pub description: String,
    /// 插件类型。
    pub plugin_type: PluginType,
    /// 插件状态。
    pub state: PluginState,
    /// 安装路径。
    pub install_path: Option<PathBuf>,
    /// 作者。
    pub author: Option<String>,
    /// 依赖。
    pub dependencies: Vec<String>,
    /// 配置。
    pub config: HashMap<String, serde_json::Value>,
    /// 安装时间。
    pub installed_at: Option<chrono::DateTime<chrono::Utc>>,
    /// 最后更新时间。
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// 插件安装配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginInstallConfig {
    /// 是否自动更新。
    pub auto_update: bool,
    /// 最大并发安装数。
    pub max_concurrent_installs: usize,
    /// 插件目录。
    pub plugin_dir: PathBuf,
    /// 允许的来源。
    pub allowed_sources: Vec<String>,
}

impl Default for PluginInstallConfig {
    fn default() -> Self {
        Self {
            auto_update: false,
            max_concurrent_installs: 3,
            plugin_dir: PathBuf::from(".poem/plugins"),
            allowed_sources: vec!["registry".to_string(), "local".to_string()],
        }
    }
}

// ─── Plugin Operation Result ─────────────────────────────────────────────────

/// 插件操作结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginOperationResult {
    /// 是否成功。
    pub success: bool,
    /// 消息。
    pub message: String,
    /// 插件 ID。
    pub plugin_id: String,
    /// 操作类型。
    pub operation: String,
}

// ─── Plugin Service ──────────────────────────────────────────────────────────

/// 插件管理服务。
///
/// **这不是生产安装路径。** `install()` 只改内存里的状态并返回成功，不会复制
/// 文件、不会校验签名，也不会持久化。真实安装见
/// `poem_cli::plugin::install_plugin_with_source`。本类型仅用于测试替身，
/// 不要在新代码中调用它来“安装插件”。
#[derive(Debug)]
pub struct InMemoryPluginService {
    /// 配置。
    config: PluginInstallConfig,
    /// 已安装插件。
    plugins: HashMap<String, PluginInfo>,
    /// 操作历史。
    history: Vec<PluginOperationResult>,
}

impl InMemoryPluginService {
    /// 创建插件服务。
    pub fn new(config: PluginInstallConfig) -> Self {
        Self {
            config,
            plugins: HashMap::new(),
            history: Vec::new(),
        }
    }

    /// 获取配置。
    pub fn config(&self) -> &PluginInstallConfig {
        &self.config
    }

    /// 获取所有插件。
    pub fn plugins(&self) -> Vec<&PluginInfo> {
        self.plugins.values().collect()
    }

    /// 获取已启用插件。
    pub fn enabled_plugins(&self) -> Vec<&PluginInfo> {
        self.plugins
            .values()
            .filter(|p| p.state == PluginState::Enabled)
            .collect()
    }

    /// 添加插件。
    pub fn add_plugin(&mut self, plugin: PluginInfo) {
        self.plugins.insert(plugin.id.clone(), plugin);
    }

    /// 查找插件。
    pub fn find_plugin(&self, id: &str) -> Option<&PluginInfo> {
        self.plugins.get(id)
    }

    /// 安装插件。
    pub fn install(&mut self, mut plugin: PluginInfo) -> PluginOperationResult {
        let id = plugin.id.clone();
        plugin.state = PluginState::Installing;
        plugin.installed_at = Some(chrono::Utc::now());

        // 检查依赖
        for dep in &plugin.dependencies {
            if !self.plugins.contains_key(dep) {
                let result = PluginOperationResult {
                    success: false,
                    message: format!("Missing dependency: {}", dep),
                    plugin_id: id,
                    operation: "install".to_string(),
                };
                self.history.push(result.clone());
                return result;
            }
        }

        plugin.state = PluginState::Installed;
        self.plugins.insert(id.clone(), plugin);

        let result = PluginOperationResult {
            success: true,
            message: "Plugin installed successfully".to_string(),
            plugin_id: id,
            operation: "install".to_string(),
        };
        self.history.push(result.clone());
        result
    }

    /// 卸载插件。
    pub fn uninstall(&mut self, id: &str) -> PluginOperationResult {
        // 检查是否有其他插件依赖此插件
        let dependents: Vec<String> = self
            .plugins
            .values()
            .filter(|p| p.dependencies.contains(&id.to_string()) && p.state == PluginState::Enabled)
            .map(|p| p.id.clone())
            .collect();

        if !dependents.is_empty() {
            let result = PluginOperationResult {
                success: false,
                message: format!("Cannot uninstall: depended on by {:?}", dependents),
                plugin_id: id.to_string(),
                operation: "uninstall".to_string(),
            };
            self.history.push(result.clone());
            return result;
        }

        self.plugins.remove(id);
        let result = PluginOperationResult {
            success: true,
            message: "Plugin uninstalled".to_string(),
            plugin_id: id.to_string(),
            operation: "uninstall".to_string(),
        };
        self.history.push(result.clone());
        result
    }

    /// 启用插件。
    pub fn enable(&mut self, id: &str) -> PluginOperationResult {
        if let Some(plugin) = self.plugins.get_mut(id) {
            plugin.state = PluginState::Enabled;
            let result = PluginOperationResult {
                success: true,
                message: "Plugin enabled".to_string(),
                plugin_id: id.to_string(),
                operation: "enable".to_string(),
            };
            self.history.push(result.clone());
            result
        } else {
            let result = PluginOperationResult {
                success: false,
                message: "Plugin not found".to_string(),
                plugin_id: id.to_string(),
                operation: "enable".to_string(),
            };
            self.history.push(result.clone());
            result
        }
    }

    /// 禁用插件。
    pub fn disable(&mut self, id: &str) -> PluginOperationResult {
        if let Some(plugin) = self.plugins.get_mut(id) {
            plugin.state = PluginState::Disabled;
            let result = PluginOperationResult {
                success: true,
                message: "Plugin disabled".to_string(),
                plugin_id: id.to_string(),
                operation: "disable".to_string(),
            };
            self.history.push(result.clone());
            result
        } else {
            let result = PluginOperationResult {
                success: false,
                message: "Plugin not found".to_string(),
                plugin_id: id.to_string(),
                operation: "disable".to_string(),
            };
            self.history.push(result.clone());
            result
        }
    }

    /// 更新插件。
    pub fn update(&mut self, id: &str, new_version: &str) -> PluginOperationResult {
        if let Some(plugin) = self.plugins.get_mut(id) {
            plugin.state = PluginState::Updating;
            plugin.version = new_version.to_string();
            plugin.updated_at = Some(chrono::Utc::now());
            plugin.state = PluginState::Enabled;
            let result = PluginOperationResult {
                success: true,
                message: format!("Plugin updated to {}", new_version),
                plugin_id: id.to_string(),
                operation: "update".to_string(),
            };
            self.history.push(result.clone());
            result
        } else {
            let result = PluginOperationResult {
                success: false,
                message: "Plugin not found".to_string(),
                plugin_id: id.to_string(),
                operation: "update".to_string(),
            };
            self.history.push(result.clone());
            result
        }
    }

    /// 获取操作历史。
    pub fn history(&self) -> &[PluginOperationResult] {
        &self.history
    }

    /// 获取插件数量。
    pub fn plugin_count(&self) -> usize {
        self.plugins.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_plugin(id: &str) -> PluginInfo {
        PluginInfo {
            id: id.to_string(),
            name: format!("Plugin {}", id),
            version: "1.0.0".to_string(),
            description: "A test plugin".to_string(),
            plugin_type: PluginType::Tool,
            state: PluginState::Discovered,
            install_path: None,
            author: None,
            dependencies: Vec::new(),
            config: HashMap::new(),
            installed_at: None,
            updated_at: None,
        }
    }

    #[test]
    fn plugin_install_and_enable() {
        let config = PluginInstallConfig::default();
        let mut service = InMemoryPluginService::new(config);
        let result = service.install(test_plugin("test-plugin"));
        assert!(result.success);
        assert!(service.enable("test-plugin").success);
        assert_eq!(
            service.find_plugin("test-plugin").unwrap().state,
            PluginState::Enabled
        );
    }

    #[test]
    fn plugin_disable() {
        let config = PluginInstallConfig::default();
        let mut service = InMemoryPluginService::new(config);
        service.install(test_plugin("test-plugin"));
        service.enable("test-plugin");
        assert!(service.disable("test-plugin").success);
        assert_eq!(
            service.find_plugin("test-plugin").unwrap().state,
            PluginState::Disabled
        );
    }

    #[test]
    fn plugin_uninstall() {
        let config = PluginInstallConfig::default();
        let mut service = InMemoryPluginService::new(config);
        service.install(test_plugin("test-plugin"));
        assert!(service.uninstall("test-plugin").success);
        assert!(service.find_plugin("test-plugin").is_none());
    }

    #[test]
    fn plugin_dependency_check() {
        let config = PluginInstallConfig::default();
        let mut service = InMemoryPluginService::new(config);
        let mut plugin = test_plugin("dependent");
        plugin.dependencies = vec!["missing-dep".to_string()];
        let result = service.install(plugin);
        assert!(!result.success);
    }

    #[test]
    fn plugin_update() {
        let config = PluginInstallConfig::default();
        let mut service = InMemoryPluginService::new(config);
        service.install(test_plugin("test-plugin"));
        let result = service.update("test-plugin", "2.0.0");
        assert!(result.success);
        assert_eq!(service.find_plugin("test-plugin").unwrap().version, "2.0.0");
    }

    #[test]
    fn plugin_not_found() {
        let config = PluginInstallConfig::default();
        let mut service = InMemoryPluginService::new(config);
        assert!(!service.enable("nonexistent").success);
    }

    #[test]
    fn plugin_uninstall_with_dependents() {
        let config = PluginInstallConfig::default();
        let mut service = InMemoryPluginService::new(config);
        service.install(test_plugin("base"));
        let mut dependent = test_plugin("dependent");
        dependent.dependencies = vec!["base".to_string()];
        service.install(dependent);
        service.enable("base");
        service.enable("dependent");
        let result = service.uninstall("base");
        assert!(!result.success);
    }

    #[test]
    fn plugin_history() {
        let config = PluginInstallConfig::default();
        let mut service = InMemoryPluginService::new(config);
        service.install(test_plugin("p1"));
        service.install(test_plugin("p2"));
        assert_eq!(service.history().len(), 2);
    }

    #[test]
    fn plugin_enabled_filter() {
        let config = PluginInstallConfig::default();
        let mut service = InMemoryPluginService::new(config);
        service.install(test_plugin("p1"));
        service.install(test_plugin("p2"));
        service.enable("p1");
        assert_eq!(service.enabled_plugins().len(), 1);
    }
}
