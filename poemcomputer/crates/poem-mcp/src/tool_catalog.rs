//! MCP 工具目录。
//!
//! 多层优先级工具解析系统，从 Codex MCP 采纳的 catalog 模式。
//! 支持 Plugin > SelectedPlugin > Config > Compatibility > Extension 层级。

use crate::tool_info::{McpToolInfo, ToolTier};
use lru::LruCache;
use parking_lot::RwLock;
use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};

/// 工具层级。
#[derive(Debug, Clone)]
pub struct Tier {
    /// 层级类型。
    pub kind: ToolTier,
    /// 该层级内的工具集合。
    pub tools: BTreeMap<String, McpToolInfo>,
}

impl Tier {
    /// 创建空层级。
    pub fn new(kind: ToolTier) -> Self {
        Self {
            kind,
            tools: BTreeMap::new(),
        }
    }

    /// 添加工具。
    pub fn add_tool(&mut self, tool: McpToolInfo) {
        let full_name = tool.full_name();
        self.tools.insert(full_name, tool);
    }

    /// 移除工具。
    pub fn remove_tool(&mut self, name: &str) -> Option<McpToolInfo> {
        self.tools.remove(name)
    }

    /// 查找工具。
    pub fn find_tool(&self, name: &str) -> Option<&McpToolInfo> {
        self.tools.get(name)
    }

    /// 工具数量。
    pub fn tool_count(&self) -> usize {
        self.tools.len()
    }

    /// 所有工具。
    pub fn all_tools(&self) -> impl Iterator<Item = &McpToolInfo> {
        self.tools.values()
    }
}

/// 工具冲突记录。
#[derive(Debug, Clone)]
pub struct ToolConflict {
    /// 冲突的工具名。
    pub tool_name: String,
    /// 所有竞争者（同层级）。
    pub contenders: Vec<String>,
    /// 最终胜出者。
    pub winner: String,
}

/// 工具目录。
///
/// 多层优先级工具解析：
/// 1. Plugin（最高）
/// 2. SelectedPlugin
/// 3. Config
/// 4. Compatibility
/// 5. Extension（最低）
///
/// 同层级内的冲突会被记录；跨层级按优先级自动解析。
#[derive(Debug)]
pub struct ToolCatalog {
    /// 各层级的工具集合。
    tiers: Vec<Tier>,
    /// Schema 缓存（LRU）。
    schema_cache: RwLock<LruCache<String, serde_json::Value>>,
    /// 目录版本号（每次变更递增）。
    version: AtomicU64,
    /// 冲突记录。
    conflicts: RwLock<Vec<ToolConflict>>,
}

impl ToolCatalog {
    /// 创建空目录。
    pub fn new() -> Self {
        Self {
            tiers: vec![
                Tier::new(ToolTier::Extension),
                Tier::new(ToolTier::Compatibility),
                Tier::new(ToolTier::Config),
                Tier::new(ToolTier::SelectedPlugin),
                Tier::new(ToolTier::Plugin),
            ],
            schema_cache: RwLock::new(LruCache::new(
                NonZeroUsize::new(100).unwrap_or(NonZeroUsize::MIN),
            )),
            version: AtomicU64::new(0),
            conflicts: RwLock::new(Vec::new()),
        }
    }

    /// 目录版本号。
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::SeqCst)
    }

    /// 按层级优先级解析工具。
    ///
    /// 从最高优先级（Plugin）向最低（Extension）查找，
    /// 返回首个匹配的工具。
    pub fn resolve(&self, tool_name: &str) -> Option<&McpToolInfo> {
        // 从高到低遍历层级
        for tier in self.tiers.iter().rev() {
            if let Some(tool) = tier.find_tool(tool_name) {
                return Some(tool);
            }
        }
        None
    }

    /// 按原始名称和服务器查找工具。
    pub fn resolve_by_raw_name(&self, server: &str, raw_name: &str) -> Option<&McpToolInfo> {
        for tier in self.tiers.iter().rev() {
            for tool in tier.all_tools() {
                if tool.server_name == server && tool.raw_name == raw_name {
                    return Some(tool);
                }
            }
        }
        None
    }

    /// 添加工具到指定层级。
    pub fn add_tool(&mut self, tool: McpToolInfo) {
        let tier_index = tool.tier as usize;
        if tier_index < self.tiers.len() {
            // 检测同层级冲突
            let full_name = tool.full_name();
            if self.tiers[tier_index].tools.contains_key(&full_name) {
                // 记录冲突
                let existing = self.tiers[tier_index]
                    .tools
                    .keys()
                    .filter(|k| *k == &full_name)
                    .cloned()
                    .collect::<Vec<_>>();
                self.conflicts.write().push(ToolConflict {
                    tool_name: full_name.clone(),
                    contenders: existing,
                    winner: full_name.clone(),
                });
            }
            self.tiers[tier_index].add_tool(tool);
            self.version.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// 移除工具。
    pub fn remove_tool(&mut self, tier: ToolTier, name: &str) -> Option<McpToolInfo> {
        let tier_index = tier as usize;
        if tier_index < self.tiers.len() {
            let removed = self.tiers[tier_index].remove_tool(name);
            if removed.is_some() {
                self.version.fetch_add(1, Ordering::SeqCst);
            }
            removed
        } else {
            None
        }
    }

    /// 清空指定层级。
    pub fn clear_tier(&mut self, tier: ToolTier) {
        let tier_index = tier as usize;
        if tier_index < self.tiers.len() {
            self.tiers[tier_index].tools.clear();
            self.version.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// 清空所有层级。
    pub fn clear_all(&mut self) {
        for tier in &mut self.tiers {
            tier.tools.clear();
        }
        self.conflicts.write().clear();
        self.schema_cache.write().clear();
        self.version.fetch_add(1, Ordering::SeqCst);
    }

    /// 所有工具（按层级优先级排序）。
    pub fn all_tools(&self) -> Vec<&McpToolInfo> {
        let mut tools = Vec::new();
        for tier in self.tiers.iter().rev() {
            tools.extend(tier.all_tools());
        }
        tools
    }

    /// 工具总数。
    pub fn tool_count(&self) -> usize {
        self.tiers.iter().map(|t| t.tool_count()).sum()
    }

    /// 各层级工具数量。
    pub fn tier_counts(&self) -> BTreeMap<ToolTier, usize> {
        self.tiers
            .iter()
            .map(|t| (t.kind, t.tool_count()))
            .collect()
    }

    /// 获取缓存的 schema。
    pub fn get_cached_schema(&self, tool_name: &str) -> Option<serde_json::Value> {
        self.schema_cache.write().get(tool_name).cloned()
    }

    /// 缓存 schema。
    pub fn cache_schema(&self, tool_name: &str, schema: serde_json::Value) {
        self.schema_cache.write().put(tool_name.to_string(), schema);
    }

    /// 获取冲突记录。
    pub fn conflicts(&self) -> Vec<ToolConflict> {
        self.conflicts.read().clone()
    }

    /// 冲突数量。
    pub fn conflict_count(&self) -> usize {
        self.conflicts.read().len()
    }

    /// 按服务器筛选工具。
    pub fn tools_by_server(&self, server: &str) -> Vec<&McpToolInfo> {
        self.all_tools()
            .into_iter()
            .filter(|t| t.server_name == server)
            .collect()
    }

    /// 按层级筛选工具。
    pub fn tools_by_tier(&self, tier: ToolTier) -> Vec<&McpToolInfo> {
        let tier_index = tier as usize;
        if tier_index < self.tiers.len() {
            self.tiers[tier_index].all_tools().collect()
        } else {
            Vec::new()
        }
    }

    /// 检查工具是否存在。
    pub fn has_tool(&self, tool_name: &str) -> bool {
        self.resolve(tool_name).is_some()
    }

    /// 导出为 JSON（用于序列化/调试）。
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "version": self.version(),
            "tier_counts": self.tier_counts()
                .into_iter()
                .map(|(k, v)| (format!("{:?}", k), v))
                .collect::<BTreeMap<String, usize>>(),
            "tools": self.all_tools()
                .iter()
                .map(|t| serde_json::json!({
                    "full_name": t.full_name(),
                    "raw_name": t.raw_name,
                    "server": t.server_name,
                    "tier": format!("{:?}", t.tier),
                }))
                .collect::<Vec<_>>(),
            "conflicts": self.conflicts()
                .iter()
                .map(|c| serde_json::json!({
                    "tool": c.tool_name,
                    "contenders": c.contenders,
                    "winner": c.winner,
                }))
                .collect::<Vec<_>>(),
        })
    }
}

impl Default for ToolCatalog {
    fn default() -> Self {
        Self::new()
    }
}

/// 目录构建器。
///
/// 用于增量构建目录，支持批量添加和延迟解析。
#[derive(Debug, Default)]
pub struct ToolCatalogBuilder {
    /// 待添加的工具。
    pending_tools: Vec<McpToolInfo>,
    /// 待移除的工具名。
    pending_removes: Vec<(ToolTier, String)>,
    /// 禁用的服务器名。
    disabled_servers: Vec<String>,
}

impl ToolCatalogBuilder {
    /// 创建构建器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 添加工具。
    pub fn add_tool(mut self, tool: McpToolInfo) -> Self {
        self.pending_tools.push(tool);
        self
    }

    /// 批量添加工具。
    pub fn add_tools(mut self, tools: Vec<McpToolInfo>) -> Self {
        self.pending_tools.extend(tools);
        self
    }

    /// 移除工具。
    pub fn remove_tool(mut self, tier: ToolTier, name: String) -> Self {
        self.pending_removes.push((tier, name));
        self
    }

    /// 禁用服务器。
    pub fn disable_server(mut self, server: String) -> Self {
        self.disabled_servers.push(server);
        self
    }

    /// 构建（解析）目录。
    pub fn build(self) -> ToolCatalog {
        let mut catalog = ToolCatalog::new();

        // 过滤禁用服务器的工具
        let tools: Vec<McpToolInfo> = self
            .pending_tools
            .into_iter()
            .filter(|t| !self.disabled_servers.contains(&t.server_name))
            .collect();

        // 添加工具
        for tool in tools {
            catalog.add_tool(tool);
        }

        // 移除工具
        for (tier, name) in self.pending_removes {
            catalog.remove_tool(tier, &name);
        }

        catalog
    }

    /// 从现有目录构建（增量更新）。
    pub fn build_from(catalog: &ToolCatalog) -> Self {
        Self {
            pending_tools: catalog.all_tools().into_iter().cloned().collect(),
            pending_removes: Vec::new(),
            disabled_servers: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_resolves_by_tier_priority() {
        let mut catalog = ToolCatalog::new();

        // 添加低优先级工具
        catalog.add_tool(
            McpToolInfo::new("chrome", "tabs")
                .with_tier(ToolTier::Extension)
                .with_description("Extension tabs"),
        );

        // 添加高优先级工具（同名）
        catalog.add_tool(
            McpToolInfo::new("plugin", "tabs")
                .with_tier(ToolTier::Plugin)
                .with_description("Plugin tabs"),
        );

        // 应返回 Plugin 层级的工具
        let resolved = catalog
            .resolve("mcp__plugin__tabs")
            .expect("should resolve");
        assert_eq!(resolved.server_name, "plugin");
        assert_eq!(resolved.tier, ToolTier::Plugin);
    }

    #[test]
    fn catalog_counts_tools_per_tier() {
        let mut catalog = ToolCatalog::new();
        catalog.add_tool(McpToolInfo::new("ext1", "tool1").with_tier(ToolTier::Extension));
        catalog.add_tool(McpToolInfo::new("ext2", "tool2").with_tier(ToolTier::Extension));
        catalog.add_tool(McpToolInfo::new("cfg1", "tool3").with_tier(ToolTier::Config));

        let counts = catalog.tier_counts();
        assert_eq!(counts.get(&ToolTier::Extension), Some(&2));
        assert_eq!(counts.get(&ToolTier::Config), Some(&1));
        assert_eq!(catalog.tool_count(), 3);
    }

    #[test]
    fn catalog_filters_by_server() {
        let mut catalog = ToolCatalog::new();
        catalog.add_tool(McpToolInfo::new("github", "create"));
        catalog.add_tool(McpToolInfo::new("github", "list"));
        catalog.add_tool(McpToolInfo::new("slack", "send"));

        let github_tools = catalog.tools_by_server("github");
        assert_eq!(github_tools.len(), 2);
    }

    #[test]
    fn builder_filters_disabled_servers() {
        let catalog = ToolCatalogBuilder::new()
            .add_tool(McpToolInfo::new("github", "create"))
            .add_tool(McpToolInfo::new("slack", "send"))
            .disable_server("slack".to_string())
            .build();

        assert_eq!(catalog.tool_count(), 1);
        assert!(catalog.has_tool("mcp__github__create"));
        assert!(!catalog.has_tool("mcp__slack__send"));
    }

    #[test]
    fn catalog_caches_schemas() {
        let catalog = ToolCatalog::new();
        let schema =
            serde_json::json!({"type": "object", "properties": {"name": {"type": "string"}}});
        catalog.cache_schema("test_tool", schema.clone());

        let cached = catalog.get_cached_schema("test_tool");
        assert_eq!(cached, Some(schema));
    }

    #[test]
    fn catalog_version_increments_on_changes() {
        let mut catalog = ToolCatalog::new();
        let v0 = catalog.version();

        catalog.add_tool(McpToolInfo::new("s", "t"));
        let v1 = catalog.version();
        assert!(v1 > v0);

        catalog.remove_tool(ToolTier::Config, "mcp__s__t");
        let v2 = catalog.version();
        assert!(v2 > v1);
    }

    #[test]
    fn catalog_to_json_export() {
        let mut catalog = ToolCatalog::new();
        catalog.add_tool(
            McpToolInfo::new("test", "tool")
                .with_description("Test tool")
                .with_tier(ToolTier::Config),
        );

        let json = catalog.to_json();
        assert!(json["version"].is_number());
        assert!(json["tools"].is_array());
        assert_eq!(json["tools"][0]["server"], "test");
    }
}
