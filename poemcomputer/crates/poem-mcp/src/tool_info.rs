//! MCP 工具信息类型。
//!
//! 双身份工具表示：原始 MCP 名称 + 模型可见显示名称。
//! 支持 SHA-256 哈希后缀防止名称冲突。

use crate::{McpTool, ToolAnnotations, naming::normalize_name_for_mcp};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// 工具层级优先级。
///
/// 从 Codex MCP 采纳的多层优先级机制：
/// - Plugin: 最高优先级（自定义插件）
/// - SelectedPlugin: 用户启用的插件
/// - Config: 项目级 MCP 服务器配置
/// - Compatibility: 遗留兼容层
/// - Extension: 最低优先级（Chrome/IDE 扩展）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolTier {
    /// 最低优先级 (Chrome/IDE 扩展)。
    Extension = 0,
    /// 遗留兼容层。
    Compatibility = 1,
    /// 项目级 MCP 服务器配置。
    Config = 2,
    /// 用户启用的插件。
    SelectedPlugin = 3,
    /// 最高优先级（自定义插件）。
    Plugin = 4,
}

impl Default for ToolTier {
    fn default() -> Self {
        Self::Config
    }
}

/// 工具来源信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolSource {
    /// 来源类型。
    pub kind: ToolTier,
    /// 来源标识（插件 ID、配置路径等）。
    pub identifier: Option<String>,
}

impl Default for ToolSource {
    fn default() -> Self {
        Self {
            kind: ToolTier::Config,
            identifier: None,
        }
    }
}

/// 双身份 MCP 工具信息。
///
/// 维护两种名称身份：
/// - 原始 MCP 名称：用于协议调用
/// - 模型可见名称：用于 AI 模型交互
///
/// 当不同服务器产生相同名称的工具时，使用 SHA-256 哈希后缀保证唯一性。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolInfo {
    /// 原始 MCP 工具名（来自服务器）。
    pub raw_name: String,

    /// 模型可见的显示名（规范化后）。
    pub display_name: String,

    /// 冲突时的 SHA-256 哈希后缀（8 字符）。
    pub hash_suffix: Option<String>,

    /// 服务器标识。
    pub server_name: String,

    /// 连接器 ID（可选，用于 Codex Apps 风格多连接器）。
    pub connector_id: Option<String>,

    /// 连接器名称（可选）。
    pub connector_name: Option<String>,

    /// 工具层级来源。
    pub tier: ToolTier,

    /// 工具说明。
    pub description: String,

    /// 输入 schema（JSON Schema）。
    pub input_schema: serde_json::Value,

    /// 工具注解。
    pub annotations: Option<ToolAnnotations>,

    /// MCP `_meta` 扩展元数据。
    pub meta: Option<serde_json::Map<String, serde_json::Value>>,

    /// 来源信息。
    pub source: ToolSource,
}

impl McpToolInfo {
    /// 创建基础工具信息。
    pub fn new(server_name: impl Into<String>, tool_name: impl Into<String>) -> Self {
        let server = server_name.into();
        let name = tool_name.into();
        Self {
            raw_name: name.clone(),
            display_name: normalize_name_for_mcp(&name),
            hash_suffix: None,
            server_name: server,
            connector_id: None,
            connector_name: None,
            tier: ToolTier::Config,
            description: String::new(),
            input_schema: serde_json::json!({"type": "object"}),
            annotations: None,
            meta: None,
            source: ToolSource::default(),
        }
    }

    /// 从基础 McpTool 转换。
    pub fn from_basic_tool(server_name: impl Into<String>, tool: McpTool) -> Self {
        Self {
            raw_name: tool.name.clone(),
            display_name: normalize_name_for_mcp(&tool.name),
            hash_suffix: None,
            server_name: server_name.into(),
            connector_id: None,
            connector_name: None,
            tier: ToolTier::Config,
            description: tool.description,
            input_schema: serde_json::from_str(&tool.input_schema)
                .unwrap_or_else(|_| serde_json::json!({"type": "object"})),
            annotations: tool.annotations,
            meta: tool.meta,
            source: ToolSource::default(),
        }
    }

    /// 设置描述。
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// 设置输入 schema。
    pub fn with_input_schema(mut self, schema: serde_json::Value) -> Self {
        self.input_schema = schema;
        self
    }

    /// 设置层级。
    pub fn with_tier(mut self, tier: ToolTier) -> Self {
        self.tier = tier;
        self.source.kind = tier;
        self
    }

    /// 设置连接器信息。
    pub fn with_connector(mut self, id: impl Into<String>, name: impl Into<String>) -> Self {
        self.connector_id = Some(id.into());
        self.connector_name = Some(name.into());
        self
    }

    /// 设置注解。
    pub fn with_annotations(mut self, annotations: ToolAnnotations) -> Self {
        self.annotations = Some(annotations);
        self
    }

    /// 构建完整工具名（带冲突后缀）。
    ///
    /// 格式：`mcp__<server>__<tool>__<hash>` 或 `mcp__<server>__<tool>`
    pub fn full_name(&self) -> String {
        let normalized_server = normalize_name_for_mcp(&self.server_name);
        let normalized_tool = normalize_name_for_mcp(&self.display_name);

        match &self.hash_suffix {
            Some(suffix) => format!(
                "mcp__{}__{}__{}",
                normalized_server, normalized_tool, suffix
            ),
            None => format!("mcp__{}__{}", normalized_server, normalized_tool),
        }
    }

    /// 构建调用时使用的原始名称。
    ///
    /// 用于 JSON-RPC 协议调用。
    pub fn call_name(&self) -> &str {
        &self.raw_name
    }

    /// 计算冲突时的哈希后缀。
    ///
    /// 使用 server_name + raw_name + 冲突上下文生成 8 字符 SHA-256 哈希。
    pub fn compute_hash_suffix(&self, collision_context: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.server_name.as_bytes());
        hasher.update(self.raw_name.as_bytes());
        hasher.update(collision_context.as_bytes());
        let hash = hasher.finalize();
        format!("{:x}", hash)[..8].to_string()
    }

    /// 设置哈希后缀解决冲突。
    pub fn with_hash_suffix(mut self, suffix: impl Into<String>) -> Self {
        self.hash_suffix = Some(suffix.into());
        self
    }

    /// 工具身份标识（用于去重）。
    ///
    /// 组合 server_name + raw_name + connector_id 构成唯一键。
    pub fn identity(&self) -> String {
        match &self.connector_id {
            Some(id) => format!("{}\0{}\0{}", self.server_name, self.raw_name, id),
            None => format!("{}\0{}", self.server_name, self.raw_name),
        }
    }

    /// 检查是否为只读工具。
    pub fn is_read_only(&self) -> bool {
        self.annotations
            .as_ref()
            .map(|a| a.read_only)
            .unwrap_or(false)
    }

    /// 检查是否为破坏性工具。
    pub fn is_destructive(&self) -> bool {
        self.annotations
            .as_ref()
            .map(|a| a.destructive)
            .unwrap_or(false)
    }

    /// 检查是否需要确认。
    pub fn requires_confirmation(&self) -> bool {
        self.annotations
            .as_ref()
            .map(|a| a.requires_confirmation)
            .unwrap_or(false)
    }
}

impl PartialEq for McpToolInfo {
    fn eq(&self, other: &Self) -> bool {
        self.identity() == other.identity()
    }
}

impl Eq for McpToolInfo {}

/// 工具信息列表规范化。
///
/// 处理名称冲突、生成唯一显示名称。
pub struct ToolInfoNormalizer {
    /// 已见身份集合（去重）。
    seen_identities: std::collections::HashSet<String>,
    /// 已见显示名称集合（冲突检测）。
    seen_display_names: std::collections::HashSet<String>,
}

impl ToolInfoNormalizer {
    /// 创建规范化器。
    pub fn new() -> Self {
        Self {
            seen_identities: std::collections::HashSet::new(),
            seen_display_names: std::collections::HashSet::new(),
        }
    }

    /// 规范化工具列表。
    ///
    /// 1. 按身份去重
    /// 2. 检测显示名称冲突
    /// 3. 为冲突名称添加哈希后缀
    pub fn normalize(&mut self, tools: Vec<McpToolInfo>) -> Vec<McpToolInfo> {
        // 先按身份去重
        let unique: Vec<McpToolInfo> = tools
            .into_iter()
            .filter(|tool| {
                let identity = tool.identity();
                if self.seen_identities.contains(&identity) {
                    false
                } else {
                    self.seen_identities.insert(identity);
                    true
                }
            })
            .collect();

        // 再检测显示名称冲突
        unique
            .into_iter()
            .map(|tool| {
                let full_display = tool.full_name();
                if self.seen_display_names.contains(&full_display) {
                    // 添加哈希后缀解决冲突
                    let suffix = tool.compute_hash_suffix("collision");
                    tool.with_hash_suffix(suffix)
                } else {
                    self.seen_display_names.insert(full_display);
                    tool
                }
            })
            .collect()
    }
}

impl Default for ToolInfoNormalizer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolAnnotations;

    #[test]
    fn tool_info_builds_full_name() {
        let tool = McpToolInfo::new("github", "create_issue");
        assert_eq!(tool.full_name(), "mcp__github__create_issue");
        assert_eq!(tool.call_name(), "create_issue");
    }

    #[test]
    fn tool_info_with_hash_suffix() {
        let tool = McpToolInfo::new("github", "create_issue").with_hash_suffix("a1b2c3d4");
        assert_eq!(tool.full_name(), "mcp__github__create_issue__a1b2c3d4");
    }

    #[test]
    fn tool_info_computes_hash() {
        let tool = McpToolInfo::new("server", "tool");
        let hash = tool.compute_hash_suffix("collision");
        assert_eq!(hash.len(), 8);
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn tool_info_identity_includes_connector() {
        let tool = McpToolInfo::new("apps", "send").with_connector("gmail", "Gmail");
        assert_eq!(tool.identity(), "apps\0send\0gmail");
    }

    #[test]
    fn tool_info_checks_annotations() {
        let tool = McpToolInfo::new("fs", "delete").with_annotations(ToolAnnotations {
            destructive: true,
            ..Default::default()
        });
        assert!(tool.is_destructive());
        assert!(!tool.is_read_only());
    }

    #[test]
    fn normalizer_deduplicates_by_identity() {
        let mut normalizer = ToolInfoNormalizer::new();
        let tools = vec![
            McpToolInfo::new("github", "create"),
            McpToolInfo::new("github", "create"), // 重复
            McpToolInfo::new("other", "create"),  // 不同服务器
        ];
        let normalized = normalizer.normalize(tools);
        assert_eq!(normalized.len(), 2);
    }

    #[test]
    fn normalizer_adds_hash_on_collision() {
        let mut normalizer = ToolInfoNormalizer::new();
        // 同名同服务器会产生显示名冲突
        // 先创建一个工具
        let tool1 = McpToolInfo::new("server1", "same_tool");
        let tool2 = McpToolInfo::new("server1", "same_tool").with_connector("conn1", "Connector1"); // 不同连接器，相同显示名

        let tools = vec![tool1, tool2];
        let normalized = normalizer.normalize(tools);
        assert_eq!(normalized.len(), 2);
        // 两个工具的 full_name 相同（同服务器同工具名），第二个应该有哈希后缀
        // 但由于连接器不同，身份不同，所以都会保留
        // 显示名冲突时，第二个会添加哈希后缀
        assert!(normalized[1].hash_suffix.is_some() || normalized[0].hash_suffix.is_some());
    }

    #[test]
    fn tier_ordering() {
        assert!(ToolTier::Plugin > ToolTier::SelectedPlugin);
        assert!(ToolTier::SelectedPlugin > ToolTier::Config);
        assert!(ToolTier::Config > ToolTier::Compatibility);
        assert!(ToolTier::Compatibility > ToolTier::Extension);
    }
}
