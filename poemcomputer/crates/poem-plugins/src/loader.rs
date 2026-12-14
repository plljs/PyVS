//! 插件加载器。
//!
//! 管理插件的加载、卸载和重载生命周期。提供沙箱机制限制插件的文件系统访问。

use crate::discovery::{DiscoveredPlugin, PluginDiscovery};
use crate::error::PluginError;
use crate::manifest::{PluginManifest, parse_plugin_identifier};
use crate::plugin_trait::{Plugin, PluginMetadata, extract_metadata};
use poem_i18n::t_with_params;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// TS `--plugin-dir` 会话插件使用的虚拟 marketplace 名称。
const INLINE_MARKETPLACE: &str = "inline";

/// 插件运行状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginState {
    /// 已发现但未加载。
    Discovered,
    /// 正在加载。
    Loading,
    /// 生命周期钩子已开始执行。
    Starting,
    /// 生命周期钩子执行完成并可提供能力。
    Ready,
    /// 已加载并运行中。
    Running,
    /// 正在停止。
    Stopping,
    /// 运行时异常退出。
    Crashed,
    /// 多次失败后被隔离，等待人工恢复。
    Quarantined,
    /// 正在重启。
    Restarting,
    /// 已卸载。
    Unloaded,
    /// 加载失败。
    Failed,
}

/// 已加载的插件记录。
pub struct LoadedPlugin {
    /// 插件元数据。
    pub metadata: PluginMetadata,
    /// 插件 manifest。
    pub manifest: PluginManifest,
    /// 插件来源 ID，通常是 `name@marketplace`，内联会话插件使用 `name@inline`。
    pub source: String,
    /// 插件仓库标识；多数情况下与 `source` 相同。
    pub repository: String,
    /// 当前 session 内是否启用。
    pub enabled: bool,
    /// 是否为 CLI 内置插件。
    pub is_builtin: bool,
    /// 运行状态。
    pub state: PluginState,
    /// 插件根目录。
    pub root_dir: PathBuf,
    /// 插件实例。
    plugin: Box<dyn Plugin>,
}

impl LoadedPlugin {
    /// 获取插件名称。
    pub fn name(&self) -> &str {
        &self.metadata.name
    }

    /// 获取插件版本。
    pub fn version(&self) -> &str {
        &self.metadata.version
    }

    /// 执行受控生命周期状态迁移，避免 GUI、CLI 和运行时各自维护状态语义。
    pub fn transition_to(&mut self, next: PluginState) -> Result<(), PluginError> {
        let allowed = matches!(
            (self.state, next),
            (PluginState::Discovered, PluginState::Loading)
                | (PluginState::Loading, PluginState::Starting)
                | (PluginState::Starting, PluginState::Ready)
                | (PluginState::Ready, PluginState::Running)
                | (PluginState::Running, PluginState::Stopping)
                | (PluginState::Stopping, PluginState::Unloaded)
                | (PluginState::Running, PluginState::Restarting)
                | (PluginState::Restarting, PluginState::Starting)
                | (PluginState::Loading, PluginState::Failed)
                | (PluginState::Starting, PluginState::Failed)
                | (PluginState::Running, PluginState::Crashed)
                | (PluginState::Crashed, PluginState::Restarting)
                | (PluginState::Crashed, PluginState::Quarantined)
                | (PluginState::Failed, PluginState::Quarantined)
                | (PluginState::Quarantined, PluginState::Starting)
                | (PluginState::Unloaded, PluginState::Loading)
        );
        if !allowed {
            return Err(crate::PluginError::InvalidInput {
                reason: format!(
                    "invalid plugin lifecycle transition: {:?} -> {:?}",
                    self.state, next
                ),
            });
        }
        self.state = next;
        Ok(())
    }
}

/// 依赖降级原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencyDemotionReason {
    /// 依赖插件存在，但当前没有启用。
    NotEnabled,
    /// 依赖插件完全没有出现在本次加载结果中。
    NotFound,
}

/// 插件依赖降级记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyDemotion {
    /// 被降级的插件来源 ID。
    pub source: String,
    /// 被降级的插件名称。
    pub plugin: String,
    /// 未满足的依赖引用。
    pub dependency: String,
    /// 未满足依赖的分类原因。
    pub reason: DependencyDemotionReason,
}

/// 将依赖引用归一化为 TS loader 使用的匹配形式。
///
/// 普通 marketplace 插件的裸依赖继承声明者的 marketplace；`@inline`
/// 插件没有真实 marketplace，因此裸依赖保持裸名，后续按名称匹配。
pub fn qualify_dependency(dep: &str, declaring_plugin_id: &str) -> String {
    if parse_plugin_identifier(dep).marketplace.is_some() {
        return dep.to_string();
    }
    let declaring = parse_plugin_identifier(declaring_plugin_id);
    match declaring.marketplace.as_deref() {
        Some(marketplace) if marketplace != INLINE_MARKETPLACE => {
            format!("{dep}@{marketplace}")
        }
        _ => dep.to_string(),
    }
}

/// 返回 manifest 声明的依赖引用列表。
///
/// JSON manifest 使用 TS `dependencies` 数组解析到 `dependency_refs`；旧 TOML
/// 兼容格式使用 `dependencies` table，因此这里同时读取两种来源。
fn manifest_dependency_refs(manifest: &PluginManifest) -> Vec<String> {
    let mut refs = manifest.dependency_refs.clone();
    refs.extend(manifest.dependencies.keys().cloned());
    refs
}

/// 对已加载插件执行 TS `verifyAndDemote` 等价的 session-local 依赖校验。
///
/// 该函数会直接把依赖不满足的插件 `enabled` 置为 `false`，并返回降级记录。
/// 校验使用固定点循环，因为降级 A 可能继续破坏依赖 A 的插件 B。
pub fn verify_and_demote_loaded_plugins(plugins: &mut [LoadedPlugin]) -> Vec<DependencyDemotion> {
    let known: BTreeSet<String> = plugins.iter().map(|p| p.source.clone()).collect();
    let known_by_name: BTreeSet<String> = plugins.iter().map(|p| p.name().to_string()).collect();
    let mut enabled: BTreeSet<String> = plugins
        .iter()
        .filter(|p| p.enabled)
        .map(|p| p.source.clone())
        .collect();
    let mut enabled_by_name = enabled_name_counts(plugins, &enabled);
    let mut errors = Vec::new();

    let mut changed = true;
    while changed {
        changed = false;
        for plugin in &mut *plugins {
            if !enabled.contains(&plugin.source) {
                continue;
            }

            for raw_dep in manifest_dependency_refs(&plugin.manifest) {
                let dep = qualify_dependency(&raw_dep, &plugin.source);
                let is_bare = parse_plugin_identifier(&dep).marketplace.is_none();
                let satisfied = if is_bare {
                    enabled_by_name.get(&dep).copied().unwrap_or(0) > 0
                } else {
                    enabled.contains(&dep)
                };

                if satisfied {
                    continue;
                }

                enabled.remove(&plugin.source);
                decrement_enabled_name(&mut enabled_by_name, plugin.name());
                plugin.enabled = false;
                errors.push(DependencyDemotion {
                    source: plugin.source.clone(),
                    plugin: plugin.name().to_string(),
                    dependency: dep.clone(),
                    reason: if (is_bare && known_by_name.contains(&dep))
                        || (!is_bare && known.contains(&dep))
                    {
                        DependencyDemotionReason::NotEnabled
                    } else {
                        DependencyDemotionReason::NotFound
                    },
                });
                changed = true;
                break;
            }
        }
    }

    errors
}

/// 统计当前启用插件的名称，用于 `@inline` 裸依赖匹配。
fn enabled_name_counts(
    plugins: &[LoadedPlugin],
    enabled: &BTreeSet<String>,
) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for plugin in plugins {
        if enabled.contains(&plugin.source) {
            *counts.entry(plugin.name().to_string()).or_insert(0) += 1;
        }
    }
    counts
}

/// 从启用名称计数中移除一个插件名称。
fn decrement_enabled_name(counts: &mut BTreeMap<String, usize>, name: &str) {
    match counts.get_mut(name) {
        Some(count) if *count > 1 => *count -= 1,
        Some(_) => {
            counts.remove(name);
        }
        None => {}
    }
}

/// 沙箱配置。
///
/// 限制插件可以访问的文件系统路径。
#[derive(Debug, Clone)]
pub struct SandboxConfig {
    /// 允许的路径前缀列表。
    pub allowed_paths: Vec<PathBuf>,
    /// 禁止的路径前缀列表。
    pub denied_paths: Vec<PathBuf>,
    /// 是否允许访问临时目录。
    pub allow_temp: bool,
    /// 最大文件大小（字节，0 表示不限制）。
    pub max_file_size: u64,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            allowed_paths: Vec::new(),
            denied_paths: Vec::new(),
            allow_temp: true,
            max_file_size: 10 * 1024 * 1024, // 10MB
        }
    }
}

impl SandboxConfig {
    /// 检查路径是否在沙箱允许范围内。
    pub fn is_path_allowed(&self, path: &Path) -> bool {
        let path = normalize_path(path);

        // 检查禁止列表
        for denied in &self.denied_paths {
            if path.starts_with(denied) {
                return false;
            }
        }

        // 如果允许列表为空，且允许临时目录，只检查禁止列表
        if self.allowed_paths.is_empty() {
            return true;
        }

        // 检查允许列表
        for allowed in &self.allowed_paths {
            if path.starts_with(allowed) {
                return true;
            }
        }

        false
    }

    /// 创建宽松的沙箱配置（允许插件目录和临时目录）。
    pub fn relaxed(plugin_dir: &Path) -> Self {
        Self {
            allowed_paths: vec![plugin_dir.to_path_buf()],
            denied_paths: Vec::new(),
            allow_temp: true,
            max_file_size: 50 * 1024 * 1024, // 50MB
        }
    }

    /// 创建严格的沙箱配置（仅允许插件目录）。
    pub fn strict(plugin_dir: &Path) -> Self {
        Self {
            allowed_paths: vec![plugin_dir.to_path_buf()],
            denied_paths: vec![
                PathBuf::from("/etc"),
                PathBuf::from("/sys"),
                PathBuf::from("/proc"),
            ],
            allow_temp: false,
            max_file_size: 1024 * 1024, // 1MB
        }
    }
}

/// 路径规范化。
fn normalize_path(path: &Path) -> PathBuf {
    let mut components = Vec::new();
    for comp in path.components() {
        match comp {
            std::path::Component::ParentDir => {
                components.pop();
            }
            std::path::Component::CurDir => {}
            other => components.push(other),
        }
    }
    components.iter().collect()
}

/// 插件加载器。
///
/// 管理插件的发现、加载、卸载和生命周期。
pub struct PluginLoader {
    /// 插件发现器。
    discovery: PluginDiscovery,
    /// 已加载的插件。
    loaded: BTreeMap<String, LoadedPlugin>,
    /// 沙箱配置。
    sandbox: SandboxConfig,
    /// 注册的插件构建器（用于测试和自定义加载）。
    builders: BTreeMap<String, Box<dyn Fn() -> Box<dyn Plugin> + Send + Sync>>,
}

impl PluginLoader {
    /// 创建插件加载器。
    pub fn new(discovery: PluginDiscovery, sandbox: SandboxConfig) -> Self {
        Self {
            discovery,
            loaded: BTreeMap::new(),
            sandbox,
            builders: BTreeMap::new(),
        }
    }

    /// 使用默认配置创建加载器。
    pub fn with_defaults() -> Self {
        let discovery = PluginDiscovery::with_default_path();
        let sandbox = SandboxConfig::default();
        Self::new(discovery, sandbox)
    }

    /// 注册一个插件构建器。
    ///
    /// 用于测试或自定义插件加载。
    pub fn register_builder<F>(&mut self, name: impl Into<String>, builder: F)
    where
        F: Fn() -> Box<dyn Plugin> + Send + Sync + 'static,
    {
        self.builders.insert(name.into(), Box::new(builder));
    }

    /// 发现并加载所有插件。
    pub fn load_all(&mut self) -> Result<Vec<String>, PluginError> {
        let discovered = self.discovery.discover()?;
        let mut loaded_names = Vec::new();

        for plugin_entry in discovered {
            match self.load_discovered(&plugin_entry) {
                Ok(name) => loaded_names.push(name),
                Err(e) => {
                    // 记录错误但继续加载其他插件
                    eprintln!("加载插件 {} 失败: {}", plugin_entry.manifest.id, e);
                }
            }
        }

        Ok(loaded_names)
    }

    /// 加载单个已发现的插件。
    ///
    /// 仅加载已注册构建器的插件。没有构建器的插件将被跳过，
    /// 避免加载不完整的插件导致运行时错误。
    fn load_discovered(&mut self, entry: &DiscoveredPlugin) -> Result<String, PluginError> {
        let id = entry.manifest.id.clone();

        if self.loaded.contains_key(&id) {
            return Err(PluginError::InvalidInput {
                reason: t_with_params("plugins.loader.alreadyLoaded", &[("id", &id)]),
            });
        }

        // 尝试使用注册的构建器
        if let Some(builder) = self.builders.get(&id) {
            let mut plugin = builder();
            plugin.on_load()?;
            let metadata = extract_metadata(plugin.as_ref());
            let name = metadata.name.clone();
            self.loaded.insert(
                id.clone(),
                LoadedPlugin {
                    metadata,
                    manifest: entry.manifest.clone(),
                    source: id.clone(),
                    repository: id.clone(),
                    enabled: true,
                    is_builtin: false,
                    state: PluginState::Running,
                    root_dir: entry.root_dir.clone(),
                    plugin,
                },
            );
            return Ok(name);
        }

        if entry.manifest.runtime == crate::package::PluginRuntime::Declarative
            || entry.manifest.runtime.is_process()
        {
            let mut plugin: Box<dyn Plugin> =
                Box::new(crate::package::DeclarativePlugin(entry.clone()));
            plugin.on_load()?;
            let metadata = extract_metadata(plugin.as_ref());
            self.loaded.insert(
                id.clone(),
                LoadedPlugin {
                    metadata,
                    manifest: entry.manifest.clone(),
                    source: id.clone(),
                    repository: id.clone(),
                    enabled: true,
                    is_builtin: false,
                    state: PluginState::Running,
                    root_dir: entry.root_dir.clone(),
                    plugin,
                },
            );
            return Ok(id);
        }
        // Executable packages must have an actual supported host, never a fake success.
        Err(PluginError::InvalidInput {
            reason: t_with_params("plugins.loader.noBuilder", &[("id", &id)]),
        })
    }

    /// 手动加载一个插件实例。
    pub fn load_plugin(&mut self, mut plugin: Box<dyn Plugin>) -> Result<String, PluginError> {
        plugin.on_load()?;
        let metadata = extract_metadata(plugin.as_ref());
        let id = metadata.name.clone();

        if self.loaded.contains_key(&id) {
            return Err(PluginError::InvalidInput {
                reason: t_with_params("plugins.loader.alreadyLoaded", &[("id", &id)]),
            });
        }

        let name = metadata.name.clone();
        self.loaded.insert(
            id,
            LoadedPlugin {
                metadata,
                manifest: PluginManifest {
                    runtime: crate::package::PluginRuntime::Legacy,
                    software: false,
                    id: name.clone(),
                    version: "0.0.0".to_string(),
                    entry: "inline".to_string(),
                    permissions: Vec::new(),
                    tools: Vec::new(),
                    description: String::new(),
                    i18n: BTreeMap::new(),
                    author: String::new(),
                    dependencies: BTreeMap::new(),
                    optional_dependencies: BTreeMap::new(),
                    storage_schema_version: None,
                    dependency_refs: Vec::new(),
                    min_host_version: None,
                    required_capabilities: Vec::new(),
                    tags: Vec::new(),
                    commands: Default::default(),
                    agents: Vec::new(),
                    skills: Vec::new(),
                    output_styles: Vec::new(),
                    hooks: None,
                    mcp_servers: None,
                    lsp_servers: None,
                    settings: None,
                    user_config: BTreeMap::new(),
                    channels: Vec::new(),
                    capabilities: Vec::new(),
                    ui: None,
                    icon: None,
                },
                source: name.clone(),
                repository: name.clone(),
                enabled: true,
                is_builtin: false,
                state: PluginState::Running,
                root_dir: PathBuf::new(),
                plugin,
            },
        );
        Ok(name)
    }

    /// 卸载插件。
    pub fn unload(&mut self, id: &str) -> Result<(), PluginError> {
        let entry = self
            .loaded
            .get_mut(id)
            .ok_or_else(|| PluginError::InvalidInput {
                reason: t_with_params("plugins.loader.notLoaded", &[("id", id)]),
            })?;
        entry.transition_to(PluginState::Stopping)?;
        if let Err(error) = entry.plugin.on_unload() {
            entry.state = PluginState::Crashed;
            return Err(error);
        }
        entry.transition_to(PluginState::Unloaded)?;
        self.loaded.remove(id);
        Ok(())
    }

    /// 重载插件。
    pub fn reload(&mut self, id: &str) -> Result<(), PluginError> {
        self.unload(id)?;
        // 重新发现并加载
        let discovered = self.discovery.discover()?;
        for entry in &discovered {
            if entry.manifest.id == id {
                self.load_discovered(entry)?;
                return Ok(());
            }
        }
        Err(PluginError::InvalidInput {
            reason: t_with_params("plugins.loader.notFoundInDiscovery", &[("id", id)]),
        })
    }

    /// 获取已加载插件列表。
    pub fn loaded_plugins(&self) -> Vec<&LoadedPlugin> {
        self.loaded.values().collect()
    }

    /// 获取已加载插件数量。
    pub fn loaded_count(&self) -> usize {
        self.loaded.len()
    }

    /// 检查插件是否已加载。
    pub fn is_loaded(&self, id: &str) -> bool {
        self.loaded.contains_key(id)
    }

    /// 获取指定插件的引用。
    pub fn get(&self, id: &str) -> Option<&LoadedPlugin> {
        self.loaded.get(id)
    }

    /// 获取沙箱配置。
    pub fn sandbox(&self) -> &SandboxConfig {
        &self.sandbox
    }

    /// 卸载所有插件。
    pub fn unload_all(&mut self) -> Result<(), PluginError> {
        let ids: Vec<String> = self.loaded.keys().cloned().collect();
        for id in ids {
            self.unload(&id)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin_trait::*;

    struct MockPlugin {
        name: String,
        loaded: bool,
    }

    impl MockPlugin {
        fn new(name: &str) -> Self {
            Self {
                name: name.to_string(),
                loaded: false,
            }
        }
    }

    impl Plugin for MockPlugin {
        fn name(&self) -> &str {
            &self.name
        }

        fn version(&self) -> &str {
            "1.0.0"
        }

        fn tools(&self) -> Vec<ToolDeclaration> {
            vec![ToolDeclaration::new("test-tool", "A test tool", vec![])]
        }

        fn permissions(&self) -> Vec<PermissionRequest> {
            vec![]
        }

        fn on_load(&mut self) -> Result<(), PluginError> {
            self.loaded = true;
            Ok(())
        }

        fn on_unload(&mut self) -> Result<(), PluginError> {
            self.loaded = false;
            Ok(())
        }

        fn execute_tool(
            &self,
            _tool_name: &str,
            _arguments: &BTreeMap<String, String>,
        ) -> Result<ToolExecutionResult, PluginError> {
            Ok(ToolExecutionResult::ok("done"))
        }
    }

    fn loaded_plugin(
        name: &str,
        source: &str,
        enabled: bool,
        dependencies: Vec<&str>,
    ) -> LoadedPlugin {
        let mut plugin = Box::new(MockPlugin::new(name));
        plugin.on_load().unwrap();
        let metadata = extract_metadata(plugin.as_ref());
        let mut manifest = PluginManifest::new(name, "1.0.0", "index.js", Vec::new()).unwrap();
        manifest.dependency_refs = dependencies.into_iter().map(ToOwned::to_owned).collect();

        LoadedPlugin {
            metadata,
            manifest,
            source: source.to_string(),
            repository: source.to_string(),
            enabled,
            is_builtin: false,
            state: PluginState::Running,
            root_dir: PathBuf::new(),
            plugin,
        }
    }

    #[test]
    fn loader_load_and_unload_plugin() {
        let discovery = PluginDiscovery::new("/nonexistent");
        let sandbox = SandboxConfig::default();
        let mut loader = PluginLoader::new(discovery, sandbox);

        let plugin = Box::new(MockPlugin::new("mock"));
        let name = loader.load_plugin(plugin).unwrap();
        assert_eq!(name, "mock");
        assert!(loader.is_loaded("mock"));
        assert_eq!(loader.loaded_count(), 1);

        loader.unload("mock").unwrap();
        assert!(!loader.is_loaded("mock"));
        assert_eq!(loader.loaded_count(), 0);
    }

    #[test]
    fn loader_rejects_duplicate_load() {
        let discovery = PluginDiscovery::new("/nonexistent");
        let sandbox = SandboxConfig::default();
        let mut loader = PluginLoader::new(discovery, sandbox);

        let plugin1 = Box::new(MockPlugin::new("dup"));
        loader.load_plugin(plugin1).unwrap();

        let plugin2 = Box::new(MockPlugin::new("dup"));
        let result = loader.load_plugin(plugin2);
        assert!(result.is_err());
    }

    #[test]
    fn loader_unload_nonexistent_fails() {
        let discovery = PluginDiscovery::new("/nonexistent");
        let sandbox = SandboxConfig::default();
        let mut loader = PluginLoader::new(discovery, sandbox);

        let result = loader.unload("nope");
        assert!(result.is_err());
    }

    #[test]
    fn loader_unload_all() {
        let discovery = PluginDiscovery::new("/nonexistent");
        let sandbox = SandboxConfig::default();
        let mut loader = PluginLoader::new(discovery, sandbox);

        loader.load_plugin(Box::new(MockPlugin::new("a"))).unwrap();
        loader.load_plugin(Box::new(MockPlugin::new("b"))).unwrap();
        assert_eq!(loader.loaded_count(), 2);

        loader.unload_all().unwrap();
        assert_eq!(loader.loaded_count(), 0);
    }

    #[test]
    fn loader_loaded_plugins_list() {
        let discovery = PluginDiscovery::new("/nonexistent");
        let sandbox = SandboxConfig::default();
        let mut loader = PluginLoader::new(discovery, sandbox);

        loader.load_plugin(Box::new(MockPlugin::new("p1"))).unwrap();
        loader.load_plugin(Box::new(MockPlugin::new("p2"))).unwrap();

        let names: Vec<&str> = loader.loaded_plugins().iter().map(|p| p.name()).collect();
        assert!(names.contains(&"p1"));
        assert!(names.contains(&"p2"));
    }

    #[test]
    fn lifecycle_state_transitions_reject_invalid_edges() {
        let mut plugin = loaded_plugin("lifecycle", "lifecycle", true, Vec::new());
        assert!(plugin.transition_to(PluginState::Stopping).is_ok());
        assert!(plugin.transition_to(PluginState::Unloaded).is_ok());
        assert!(plugin.transition_to(PluginState::Running).is_err());
    }

    #[test]
    fn dependency_qualification_matches_marketplace_and_inline_rules() {
        assert_eq!(qualify_dependency("base", "tool@market"), "base@market");
        assert_eq!(
            qualify_dependency("base@other", "tool@market"),
            "base@other"
        );
        assert_eq!(qualify_dependency("base", "tool@inline"), "base");
        assert_eq!(qualify_dependency("base", "tool"), "base");
    }

    #[test]
    fn dependency_demotes_plugin_with_missing_marketplace_dependency() {
        let mut plugins = vec![loaded_plugin("app", "app@market", true, vec!["base"])];

        let demotions = verify_and_demote_loaded_plugins(&mut plugins);

        assert_eq!(demotions.len(), 1);
        assert_eq!(demotions[0].source, "app@market");
        assert_eq!(demotions[0].dependency, "base@market");
        assert_eq!(demotions[0].reason, DependencyDemotionReason::NotFound);
        assert!(!plugins[0].enabled);
    }

    #[test]
    fn dependency_demotes_fixed_point_chain() {
        let mut plugins = vec![
            loaded_plugin("a", "a@market", true, vec!["b"]),
            loaded_plugin("b", "b@market", true, vec!["c"]),
            loaded_plugin("c", "c@market", false, Vec::new()),
        ];

        let demotions = verify_and_demote_loaded_plugins(&mut plugins);

        assert_eq!(
            demotions
                .iter()
                .map(|d| d.source.as_str())
                .collect::<Vec<_>>(),
            vec!["b@market", "a@market"]
        );
        assert_eq!(demotions[0].reason, DependencyDemotionReason::NotEnabled);
        assert_eq!(demotions[1].reason, DependencyDemotionReason::NotEnabled);
        assert!(plugins.iter().all(|p| !p.enabled));
    }

    #[test]
    fn dependency_inline_bare_dep_matches_enabled_plugin_by_name() {
        let mut plugins = vec![
            loaded_plugin("app", "app@inline", true, vec!["base"]),
            loaded_plugin("base", "base@market", true, Vec::new()),
        ];

        let demotions = verify_and_demote_loaded_plugins(&mut plugins);

        assert!(demotions.is_empty());
        assert!(plugins.iter().all(|p| p.enabled));
    }

    #[test]
    fn dependency_inline_bare_dep_reports_disabled_name_as_not_enabled() {
        let mut plugins = vec![
            loaded_plugin("app", "app@inline", true, vec!["base"]),
            loaded_plugin("base", "base@market", false, Vec::new()),
        ];

        let demotions = verify_and_demote_loaded_plugins(&mut plugins);

        assert_eq!(demotions.len(), 1);
        assert_eq!(demotions[0].dependency, "base");
        assert_eq!(demotions[0].reason, DependencyDemotionReason::NotEnabled);
        assert!(!plugins[0].enabled);
    }

    #[test]
    fn sandbox_allows_permitted_path() {
        let sandbox = SandboxConfig::strict(Path::new("/plugins/my-plugin"));
        assert!(sandbox.is_path_allowed(Path::new("/plugins/my-plugin/data.txt")));
        assert!(!sandbox.is_path_allowed(Path::new("/etc/passwd")));
    }

    #[test]
    fn sandbox_blocks_denied_path() {
        let mut sandbox = SandboxConfig::default();
        sandbox.denied_paths.push(PathBuf::from("/forbidden"));
        assert!(!sandbox.is_path_allowed(Path::new("/forbidden/secret.txt")));
        assert!(sandbox.is_path_allowed(Path::new("/allowed/file.txt")));
    }

    #[test]
    fn sandbox_relaxed_config() {
        let sandbox = SandboxConfig::relaxed(Path::new("/plugins/test"));
        assert!(sandbox.is_path_allowed(Path::new("/plugins/test/file.txt")));
        assert!(sandbox.allow_temp);
        assert_eq!(sandbox.max_file_size, 50 * 1024 * 1024);
    }
}
