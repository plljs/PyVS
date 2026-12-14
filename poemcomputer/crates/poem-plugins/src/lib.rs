//! PoemAI 插件系统。
//!
//! 本 crate 重建 manifest、marketplace、cache、install 和 update 的核心边界，
//! 包括依赖解析、版本比较、回滚管理和批量更新。
//!
//! 新增功能：
//! - WASM 插件支持
//! - 增强的沙箱隔离
//! - 插件热加载

pub mod artifact_verification;
pub mod cache;
pub mod commands;
pub mod dependency_graph;
pub mod dependency_plan;
pub mod discovery;
pub mod error;
pub mod execution_diagnostics;
pub mod host;
pub mod host_contract;
pub mod identity;
pub mod install;
pub mod install_receipt;
pub mod loader;
pub mod manifest;
pub mod marketplace;
pub mod options;
pub mod package;
pub mod persistence;
pub mod plugin_settings;
pub mod plugin_trait;
pub mod portable_mcp;
pub mod preflight;
pub mod pvix;
pub mod sandbox;
pub mod service;
pub mod skills;
pub mod source_policy;
pub mod storage;
pub use storage::migration as storage_migration;
mod storage_revision;
pub mod task_ledger;
pub mod timeout_executor;
pub mod update;
pub mod wasm;

pub use cache::{EvictionPolicy, PluginCache};
pub use commands::{
    PluginCommandLoadContext, load_plugin_commands, load_plugin_commands_from_directory,
};
pub use discovery::{ConfigFormat, DiscoveredPlugin, PluginDiscovery, verify_integrity};
pub use error::PluginError;
pub use host::{
    DenyAllNetworkAuthorizer, HostCapabilityPolicy, HostNetworkAuthorizer, NetworkRule,
    NetworkScheme, validate_network_rule,
};
pub use install::{
    DependencyResolution, InMemoryPluginInstaller, InstallPlan, InstallRecord, InstallStatus,
};
pub use loader::{
    DependencyDemotion, DependencyDemotionReason, LoadedPlugin, PluginLoader, PluginState,
    SandboxConfig as LoaderSandboxConfig, qualify_dependency, verify_and_demote_loaded_plugins,
};
pub use manifest::{
    CommandMetadata, ManifestCommands, ParsedPluginIdentifier, PluginManifest,
    PluginManifestChannel, PluginPolicyAudit, PluginScope, PluginUserConfigOption,
    UserConfigValueType, audit_plugin_policy, build_plugin_id, compare_versions,
    is_blocked_official_name, is_marketplace_auto_update, is_official_marketplace_name,
    parse_plugin_identifier, validate_marketplace_name, validate_official_name_source,
    validate_plugin_id, validate_plugin_name, validate_plugin_source,
};
pub use marketplace::{
    Marketplace, MarketplaceEntry, MarketplaceSource, PluginCategory, SortBy, VersionEntry,
    parse_marketplace_input,
};
pub use options::{merge_plugin_option_values, plugin_prompt_user_config};
pub use plugin_trait::{
    PermissionRequest, Plugin, PluginMetadata, ToolDeclaration, ToolExecutionResult, ToolParameter,
    extract_metadata,
};
pub use sandbox::{
    IsolationLevel, PermissionPolicy, PermissionType, SandboxConfig, SandboxPermissionManager,
    SandboxPermissionRequest,
};
pub use skills::{PluginSkillLoadContext, load_plugin_skills, load_plugin_skills_from_directory};
pub use timeout_executor::{
    ExecutionTimeout, TimeoutExecutor, WasmExecutionContext, WasmTimeoutConfig,
};
pub use update::{BatchUpdatePlan, RollbackManager, RollbackRecord, UpdateDecision, UpdatePlanner};
pub use wasm::{
    NetworkPolicy, PreopenedDir, WasiFeature, WasmPlugin, WasmPluginBuilder, WasmPluginConfig,
    WasmRuntime,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn plugin_full_workflow() {
        // 创建清单
        let core = PluginManifest::new("core", "1.0.0", "core.js", vec!["fs".into()]).unwrap();

        let mut deps = BTreeMap::new();
        deps.insert("core".to_string(), "1.0.0".to_string());
        let ext = PluginManifest::new("ext", "2.0.0", "ext.js", vec![])
            .unwrap()
            .with_dependencies(deps);

        // 先安装核心插件，再安装扩展插件
        let mut installer = InMemoryPluginInstaller::new();
        installer
            .install(
                InstallPlan {
                    manifest: core,
                    requires_confirmation: false,
                },
                false,
                false,
                std::time::Duration::from_secs(1),
            )
            .unwrap();
        installer
            .install(
                InstallPlan {
                    manifest: ext,
                    requires_confirmation: false,
                },
                false,
                false,
                std::time::Duration::from_secs(1),
            )
            .unwrap();
        assert_eq!(installer.installed_count(), 2);
    }

    #[test]
    fn marketplace_search_and_filter() {
        let mut market = Marketplace::new();
        let manifest = PluginManifest::new("git-tools", "1.0.0", "index.js", vec![]).unwrap();
        market.add_entry(MarketplaceEntry {
            manifest,
            summary: "Git integration tools".to_string(),
            category: PluginCategory::Integration,
            downloads: 1000,
            rating: 450,
            featured: true,
            version_history: vec![],
        });

        let results = market.search("git");
        assert_eq!(results.len(), 1);

        let featured = market.featured();
        assert_eq!(featured.len(), 1);
    }

    #[test]
    fn cache_eviction() {
        let mut cache = PluginCache::with_capacity(2, EvictionPolicy::Fifo);
        cache.insert(PluginManifest::new("a", "1.0.0", "a.js", vec![]).unwrap());
        cache.insert(PluginManifest::new("b", "1.0.0", "b.js", vec![]).unwrap());
        assert_eq!(cache.len(), 2);
        // 插入第三项应淘汰“a”
        cache.insert(PluginManifest::new("c", "1.0.0", "c.js", vec![]).unwrap());
        assert_eq!(cache.len(), 2);
        assert!(cache.get("a").is_none());
        assert!(cache.get("c").is_some());
    }

    #[test]
    fn rollback_manager() {
        let mut mgr = RollbackManager::new();
        mgr.snapshot("plugin", "1.0.0");
        mgr.snapshot("plugin", "1.1.0");
        let versions = mgr.available_versions("plugin");
        assert_eq!(versions, vec!["1.0.0", "1.1.0"]);

        mgr.rollback("plugin", "1.0.0", "1.1.0").unwrap();
        assert_eq!(mgr.history().len(), 1);
    }

    #[test]
    fn batch_update_plan() {
        let installed = [
            PluginManifest::new("a", "1.0.0", "a.js", vec![]).unwrap(),
            PluginManifest::new("b", "2.0.0", "b.js", vec![]).unwrap(),
        ];
        let mut marketplace = BTreeMap::new();
        marketplace.insert(
            "a".to_string(),
            PluginManifest::new("a", "1.1.0", "a.js", vec![]).unwrap(),
        );
        marketplace.insert(
            "b".to_string(),
            PluginManifest::new("b", "2.0.0", "b.js", vec![]).unwrap(),
        );

        let plan = UpdatePlanner::plan_batch(&installed.iter().collect::<Vec<_>>(), &marketplace);
        assert_eq!(plan.updates.len(), 1);
        assert!(plan.updates.contains_key("a"));
        assert_eq!(plan.skipped, vec!["b".to_string()]);
    }

    #[test]
    fn version_compare_edge_cases() {
        assert_eq!(compare_versions("1.0", "1.0.0"), std::cmp::Ordering::Equal);
        assert_eq!(compare_versions("1.0.0", "1.0.1"), std::cmp::Ordering::Less);
        assert_eq!(
            compare_versions("2.0.0", "1.9.9"),
            std::cmp::Ordering::Greater
        );
    }
}

pub mod process_host;
