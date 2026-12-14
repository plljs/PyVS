//! 工具注册表基础类型。
//!
//! 工具定义与注册的核心类型。

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 唯一工具 ID。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ToolId(pub String);

impl ToolId {
    pub fn new(namespace: &str, name: &str) -> Self {
        Self(format!("{}:{}", namespace, name))
    }

    pub fn from_string(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn namespace(&self) -> &str {
        self.0.split(':').next().unwrap_or("")
    }

    pub fn name(&self) -> &str {
        self.0.split(':').nth(1).unwrap_or(&self.0)
    }
}

/// 工具定义。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDef {
    /// 工具 ID。
    pub id: ToolId,
    /// 工具名称（人类可读）。
    pub name: String,
    /// 工具描述。
    pub description: String,
    /// 工具版本。
    pub version: Version,
    /// 工具分类（例如 "file"、"network"、"code"）。
    pub category: String,
    /// 输入 schema（JSON Schema）。
    pub input_schema: serde_json::Value,
    /// 输出 schema（JSON Schema）。
    pub output_schema: serde_json::Value,
    /// 工具依赖。
    pub dependencies: Vec<ToolDependency>,
    /// 所需权限。
    pub permissions: Vec<String>,
    /// 工具标签。
    pub tags: Vec<String>,
    /// 工具是否为危险工具。
    pub dangerous: bool,
    /// 工具超时时间（秒）。
    pub timeout: Option<u64>,
    /// 自定义元数据。
    pub metadata: HashMap<String, String>,
}

impl ToolDef {
    pub fn new(id: ToolId, name: impl Into<String>, version: &str) -> Self {
        Self {
            id,
            name: name.into(),
            description: String::new(),
            version: Version::parse(version).unwrap_or(Version::new(0, 1, 0)),
            category: "general".to_string(),
            input_schema: serde_json::Value::Null,
            output_schema: serde_json::Value::Null,
            dependencies: Vec::new(),
            permissions: Vec::new(),
            tags: Vec::new(),
            dangerous: false,
            timeout: None,
            metadata: HashMap::new(),
        }
    }

    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = desc.into();
        self
    }

    pub fn with_category(mut self, category: impl Into<String>) -> Self {
        self.category = category.into();
        self
    }

    pub fn with_input_schema(mut self, schema: serde_json::Value) -> Self {
        self.input_schema = schema;
        self
    }

    pub fn with_output_schema(mut self, schema: serde_json::Value) -> Self {
        self.output_schema = schema;
        self
    }

    pub fn with_dependency(mut self, dep: ToolDependency) -> Self {
        self.dependencies.push(dep);
        self
    }

    pub fn with_permission(mut self, perm: impl Into<String>) -> Self {
        self.permissions.push(perm.into());
        self
    }

    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.push(tag.into());
        self
    }

    pub fn dangerous(mut self, dangerous: bool) -> Self {
        self.dangerous = dangerous;
        self
    }

    pub fn with_timeout(mut self, timeout: u64) -> Self {
        self.timeout = Some(timeout);
        self
    }
}

/// 工具依赖。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDependency {
    /// 依赖工具 ID。
    pub tool_id: ToolId,
    /// 版本要求（semver）。
    pub version_req: VersionReq,
    /// 依赖是否为可选。
    pub optional: bool,
}

impl ToolDependency {
    pub fn new(tool_id: ToolId, version_req: &str) -> Self {
        Self {
            tool_id,
            version_req: VersionReq::parse(version_req).unwrap_or(VersionReq::STAR),
            optional: false,
        }
    }

    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }
}

/// 工具实例（工具的特定版本）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolInstance {
    /// 工具定义。
    pub def: ToolDef,
    /// 工具是否已启用。
    pub enabled: bool,
    /// 工具处理器类型（例如 "builtin"、"wasm"、"script"）。
    pub handler_type: String,
    /// 工具处理器路径或标识符。
    pub handler: String,
}

impl ToolInstance {
    pub fn new(def: ToolDef, handler_type: impl Into<String>, handler: impl Into<String>) -> Self {
        Self {
            def,
            enabled: true,
            handler_type: handler_type.into(),
            handler: handler.into(),
        }
    }

    pub fn disable(mut self) -> Self {
        self.enabled = false;
        self
    }
}

/// 工具搜索查询。
#[derive(Debug, Clone, Default)]
pub struct ToolQuery {
    /// 按名称过滤（子串匹配）。
    pub name: Option<String>,
    /// 按分类过滤。
    pub category: Option<String>,
    /// 按标签过滤。
    pub tags: Vec<String>,
    /// 按所需权限过滤。
    pub permissions: Vec<String>,
    /// 是否包含危险工具。
    pub include_dangerous: bool,
    /// 是否包含已禁用工具。
    pub include_disabled: bool,
}

impl ToolQuery {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn category(mut self, category: impl Into<String>) -> Self {
        self.category = Some(category.into());
        self
    }

    pub fn tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.push(tag.into());
        self
    }

    pub fn permission(mut self, perm: impl Into<String>) -> Self {
        self.permissions.push(perm.into());
        self
    }

    pub fn include_dangerous(mut self, include: bool) -> Self {
        self.include_dangerous = include;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tool_id() {
        let id = ToolId::new("fs", "read_file");
        assert_eq!(id.namespace(), "fs");
        assert_eq!(id.name(), "read_file");
    }

    #[test]
    fn test_tool_def() {
        let tool = ToolDef::new(ToolId::new("fs", "read_file"), "Read File", "1.0.0")
            .with_description("Read a file from disk")
            .with_category("file")
            .with_permission("fs.read");

        assert_eq!(tool.name, "Read File");
        assert_eq!(tool.category, "file");
        assert!(tool.permissions.contains(&"fs.read".to_string()));
    }

    #[test]
    fn test_tool_dependency() {
        let dep = ToolDependency::new(ToolId::new("fs", "read_file"), ">=1.0.0").optional();

        assert!(dep.optional);
    }
}
