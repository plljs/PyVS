use crate::McpError;
use poem_i18n::t;

/// 客户端能力。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClientCapabilities {
    /// 是否支持 roots。
    pub roots: bool,
    /// 是否支持 sampling。
    pub sampling: bool,
    /// 是否支持 experimental 特性。
    pub experimental: Vec<String>,
}

/// 服务端能力。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServerCapabilities {
    /// 是否支持 tools。
    pub tools: bool,
    /// 是否支持 resources。
    pub resources: bool,
    /// 是否支持 prompts。
    pub prompts: bool,
    /// 是否支持 logging。
    pub logging: bool,
    /// 是否支持 sampling。
    pub sampling: bool,
    /// 是否支持 completions。
    pub completions: bool,
}

/// Initialize 请求。
///
/// 请求包含客户端名称、版本和协议版本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitializeRequest {
    /// 客户端名称。
    pub client_name: String,
    /// 客户端版本。
    pub client_version: String,
    /// 协议版本。
    pub protocol_version: String,
    /// 客户端能力。
    pub capabilities: ClientCapabilities,
}

/// Initialize 响应。
///
/// 响应声明服务端名称、版本和能力。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitializeResponse {
    /// 服务端名称。
    pub server_name: String,
    /// 服务端版本。
    pub server_version: String,
    /// 服务端能力。
    pub capabilities: ServerCapabilities,
    /// 能力列表（兼容旧接口）。
    pub capability_names: Vec<String>,
}

impl InitializeRequest {
    /// 校验初始化请求。
    ///
    /// 返回值表示必需字段是否完整。
    pub fn validate(&self) -> Result<(), McpError> {
        if self.client_name.trim().is_empty() || self.protocol_version.trim().is_empty() {
            return Err(McpError::InvalidInput {
                reason: t("mcp.initialize.clientNameRequired"),
            });
        }
        Ok(())
    }
}

impl InitializeResponse {
    /// 创建 PoemAI MCP 响应。
    ///
    /// 返回值声明当前已实现的 tools、resources 和 prompts 能力。
    pub fn poemai() -> Self {
        let capability_names = vec![
            "tools".to_string(),
            "resources".to_string(),
            "prompts".to_string(),
        ];

        Self {
            server_name: "PoemAI".to_string(),
            server_version: "0.1.0-rust".to_string(),
            capabilities: ServerCapabilities {
                tools: true,
                resources: true,
                prompts: true,
                logging: true,
                sampling: false,
                completions: false,
            },
            capability_names,
        }
    }
}
