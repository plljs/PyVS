//! 插件 trait 和工具声明。
//!
//! 定义插件接口、工具声明和权限请求。

use crate::error::PluginError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 工具参数声明。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolParameter {
    /// 参数名称。
    pub name: String,
    /// 参数描述。
    pub description: String,
    /// 参数类型（string、number、boolean、object）。
    pub param_type: String,
    /// 是否必填。
    pub required: bool,
}

/// 工具声明。
///
/// 描述插件提供的一个工具的元数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolDeclaration {
    /// 工具名称。
    pub name: String,
    /// 工具描述。
    pub description: String,
    /// 工具参数列表。
    pub parameters: Vec<ToolParameter>,
}

impl ToolDeclaration {
    /// 创建工具声明。
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: Vec<ToolParameter>,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            parameters,
        }
    }
}

/// 权限请求。
///
/// 描述插件需要的一项权限。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRequest {
    /// 权限名称（如 fs.read、net.http）。
    pub name: String,
    /// 权限描述。
    pub description: String,
    /// 是否为危险权限（需要用户明确确认）。
    pub dangerous: bool,
}

impl PermissionRequest {
    /// 创建权限请求。
    pub fn new(name: impl Into<String>, description: impl Into<String>, dangerous: bool) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            dangerous,
        }
    }
}

/// 工具执行结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolExecutionResult {
    /// 执行是否成功。
    pub success: bool,
    /// 输出文本。
    pub output: String,
    /// 错误信息（如果有）。
    pub error: Option<String>,
}

impl ToolExecutionResult {
    /// 创建成功结果。
    pub fn ok(output: impl Into<String>) -> Self {
        Self {
            success: true,
            output: output.into(),
            error: None,
        }
    }

    /// 创建失败结果。
    pub fn err(error: impl Into<String>) -> Self {
        Self {
            success: false,
            output: String::new(),
            error: Some(error.into()),
        }
    }
}

/// 插件 trait。
///
/// 所有插件必须实现此接口。插件通过此 trait 向宿主注册工具、
/// 响应生命周期事件。
pub trait Plugin: Send + Sync {
    /// 返回插件名称。
    fn name(&self) -> &str;

    /// 返回插件版本。
    fn version(&self) -> &str;

    /// 返回插件提供的工具列表。
    fn tools(&self) -> Vec<ToolDeclaration>;

    /// 返回插件请求的权限列表。
    fn permissions(&self) -> Vec<PermissionRequest>;

    /// 插件加载时调用。
    ///
    /// 在此方法中执行初始化逻辑。
    fn on_load(&mut self) -> Result<(), PluginError>;

    /// 插件卸载时调用。
    ///
    /// 在此方法中执行清理逻辑。
    fn on_unload(&mut self) -> Result<(), PluginError>;

    /// 执行工具调用。
    ///
    /// `tool_name` 是工具名称；`arguments` 是参数键值对。
    fn execute_tool(
        &self,
        tool_name: &str,
        arguments: &BTreeMap<String, String>,
    ) -> Result<ToolExecutionResult, PluginError>;
}

/// 插件元数据（从 trait 对象中提取）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginMetadata {
    /// 插件名称。
    pub name: String,
    /// 插件版本。
    pub version: String,
    /// 工具数量。
    pub tool_count: usize,
    /// 权限数量。
    pub permission_count: usize,
}

/// 从 Plugin trait 对象提取元数据。
pub fn extract_metadata(plugin: &dyn Plugin) -> PluginMetadata {
    PluginMetadata {
        name: plugin.name().to_string(),
        version: plugin.version().to_string(),
        tool_count: plugin.tools().len(),
        permission_count: plugin.permissions().len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_i18n::t_with_params;

    struct TestPlugin {
        loaded: bool,
    }

    impl TestPlugin {
        fn new() -> Self {
            Self { loaded: false }
        }
    }

    impl Plugin for TestPlugin {
        fn name(&self) -> &str {
            "test-plugin"
        }

        fn version(&self) -> &str {
            "1.0.0"
        }

        fn tools(&self) -> Vec<ToolDeclaration> {
            vec![ToolDeclaration::new(
                "echo",
                "Echo back the input",
                vec![ToolParameter {
                    name: "message".to_string(),
                    description: "Message to echo".to_string(),
                    param_type: "string".to_string(),
                    required: true,
                }],
            )]
        }

        fn permissions(&self) -> Vec<PermissionRequest> {
            vec![PermissionRequest::new("fs.read", "Read files", false)]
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
            tool_name: &str,
            arguments: &BTreeMap<String, String>,
        ) -> Result<ToolExecutionResult, PluginError> {
            match tool_name {
                "echo" => {
                    let msg = arguments.get("message").cloned().unwrap_or_default();
                    Ok(ToolExecutionResult::ok(msg))
                }
                _ => Err(PluginError::InvalidInput {
                    reason: t_with_params(
                        "plugins.pluginTrait.unknownTool",
                        &[("tool", tool_name)],
                    ),
                }),
            }
        }
    }

    #[test]
    fn plugin_trait_metadata() {
        let plugin = TestPlugin::new();
        assert_eq!(plugin.name(), "test-plugin");
        assert_eq!(plugin.version(), "1.0.0");
        assert_eq!(plugin.tools().len(), 1);
        assert_eq!(plugin.permissions().len(), 1);
    }

    #[test]
    fn plugin_lifecycle() {
        let mut plugin = TestPlugin::new();
        assert!(!plugin.loaded);
        plugin.on_load().unwrap();
        assert!(plugin.loaded);
        plugin.on_unload().unwrap();
        assert!(!plugin.loaded);
    }

    #[test]
    fn plugin_execute_tool() {
        let plugin = TestPlugin::new();
        let mut args = BTreeMap::new();
        args.insert("message".to_string(), "hello".to_string());
        let result = plugin.execute_tool("echo", &args).unwrap();
        assert!(result.success);
        assert_eq!(result.output, "hello");
    }

    #[test]
    fn plugin_execute_unknown_tool() {
        let plugin = TestPlugin::new();
        let args = BTreeMap::new();
        let result = plugin.execute_tool("unknown", &args);
        assert!(result.is_err());
    }

    #[test]
    fn extract_metadata_works() {
        let plugin = TestPlugin::new();
        let meta = extract_metadata(&plugin);
        assert_eq!(meta.name, "test-plugin");
        assert_eq!(meta.version, "1.0.0");
        assert_eq!(meta.tool_count, 1);
        assert_eq!(meta.permission_count, 1);
    }

    #[test]
    fn tool_declaration_creation() {
        let decl = ToolDeclaration::new("test", "A test tool", vec![]);
        assert_eq!(decl.name, "test");
        assert_eq!(decl.description, "A test tool");
        assert!(decl.parameters.is_empty());
    }

    #[test]
    fn permission_request_creation() {
        let req = PermissionRequest::new("net.http", "Make HTTP requests", true);
        assert_eq!(req.name, "net.http");
        assert!(req.dangerous);
    }

    #[test]
    fn tool_execution_result_ok() {
        let result = ToolExecutionResult::ok("success output");
        assert!(result.success);
        assert_eq!(result.output, "success output");
        assert!(result.error.is_none());
    }

    #[test]
    fn tool_execution_result_err() {
        let result = ToolExecutionResult::err("something failed");
        assert!(!result.success);
        assert!(result.output.is_empty());
        assert_eq!(result.error.unwrap(), "something failed");
    }
}
