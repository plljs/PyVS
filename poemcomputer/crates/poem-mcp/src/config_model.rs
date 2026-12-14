//! MCP 配置纯模型和配置工具函数。
//!
//! 对齐 TS `services/mcp/types.ts`、`config.ts` 和 `utils.ts` 中不直接读写
//! settings/文件系统的部分。

use crate::McpError;
use crate::auth::urlencoding;
use crate::chrome::is_poem_in_chrome_mcp_server;
use crate::headers::McpHeaders;
use crate::naming::{mcp_info_from_string, normalize_name_for_mcp};
use crate::server::{McpServerConfig, McpServerManager};
use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// MCP 配置 scope。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigScope {
    /// local settings。
    Local,
    /// user settings。
    User,
    /// project `.mcp.json`。
    Project,
    /// dynamic CLI/plugin config。
    Dynamic,
    /// enterprise managed config。
    Enterprise,
    /// Poem.ai hosted config。
    #[serde(rename = "poemaiai")]
    PoemAiAi,
    /// managed config。
    Managed,
}

impl ConfigScope {
    /// 从旧字符串解析 scope。
    pub fn parse(scope: Option<&str>) -> Result<Self, McpError> {
        match scope.unwrap_or("local") {
            "local" => Ok(Self::Local),
            "user" => Ok(Self::User),
            "project" => Ok(Self::Project),
            "dynamic" => Ok(Self::Dynamic),
            "enterprise" => Ok(Self::Enterprise),
            "poemaiai" => Ok(Self::PoemAiAi),
            "managed" => Ok(Self::Managed),
            other => Err(McpError::InvalidInput {
                reason: format!(
                    "Invalid scope: {other}. Must be one of: local, user, project, dynamic, enterprise, poemaiai, managed"
                ),
            }),
        }
    }

    /// 返回旧字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::User => "user",
            Self::Project => "project",
            Self::Dynamic => "dynamic",
            Self::Enterprise => "enterprise",
            Self::PoemAiAi => "poemaiai",
            Self::Managed => "managed",
        }
    }

    /// 返回 UI label。
    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "Local config (private to you in this project)",
            Self::Project => "Project config (shared via .mcp.json)",
            Self::User => "User config (available in all your projects)",
            Self::Dynamic => "Dynamic config (from command line)",
            Self::Enterprise => "Enterprise config (managed by your organization)",
            Self::PoemAiAi => "poem.ai config",
            Self::Managed => "managed",
        }
    }
}

/// MCP transport。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum McpConfigTransport {
    /// stdio。
    Stdio,
    /// SSE。
    Sse,
    /// SSE IDE。
    #[serde(rename = "sse-ide")]
    SseIde,
    /// HTTP。
    Http,
    /// WebSocket。
    Ws,
    /// WebSocket IDE。
    #[serde(rename = "ws-ide")]
    WsIde,
    /// SDK internal。
    Sdk,
    /// Poem.ai proxy。
    #[serde(rename = "poemaiai-proxy")]
    PoemAiAiProxy,
}

impl McpConfigTransport {
    /// 解析 CLI 支持的 transport。
    pub fn parse_cli_transport(value: Option<&str>) -> Result<Self, McpError> {
        match value.unwrap_or("stdio") {
            "stdio" => Ok(Self::Stdio),
            "sse" => Ok(Self::Sse),
            "http" => Ok(Self::Http),
            other => Err(McpError::InvalidInput {
                reason: format!(
                    "Invalid transport type: {other}. Must be one of: stdio, sse, http"
                ),
            }),
        }
    }

    /// 返回旧字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Sse => "sse",
            Self::SseIde => "sse-ide",
            Self::Http => "http",
            Self::Ws => "ws",
            Self::WsIde => "ws-ide",
            Self::Sdk => "sdk",
            Self::PoemAiAiProxy => "poemaiai-proxy",
        }
    }
}

/// MCP OAuth 配置摘要。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct McpConfigOAuth {
    /// client id。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// callback port。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_port: Option<u16>,
    /// AS metadata URL。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_server_metadata_url: Option<String>,
    /// XAA flag。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xaa: Option<bool>,
}

/// MCP server config。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpConfig {
    /// transport type；stdio 旧配置可省略。
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    /// command。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// args。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// env。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// url。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// headers。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: McpHeaders,
    /// headers helper。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers_helper: Option<String>,
    /// SDK name。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// IDE name。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ide_name: Option<String>,
    /// IDE 是否运行在 Windows。
    #[serde(
        rename = "ideRunningInWindows",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub ide_running_in_windows: Option<bool>,
    /// auth token。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_token: Option<String>,
    /// Poem.ai proxy id。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// OAuth config。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth: Option<McpConfigOAuth>,
    /// scope。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<ConfigScope>,
    /// plugin source。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_source: Option<String>,
}

impl McpConfig {
    /// stdio config。
    pub fn stdio(command: impl Into<String>) -> Self {
        Self {
            transport: Some("stdio".to_string()),
            command: Some(command.into()),
            args: Vec::new(),
            env: BTreeMap::new(),
            url: None,
            headers: BTreeMap::new(),
            headers_helper: None,
            name: None,
            ide_name: None,
            ide_running_in_windows: None,
            auth_token: None,
            id: None,
            oauth: None,
            scope: None,
            plugin_source: None,
        }
    }

    /// remote URL config。
    pub fn remote(transport: McpConfigTransport, url: impl Into<String>) -> Self {
        Self {
            transport: Some(transport.as_str().to_string()),
            command: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            url: Some(url.into()),
            headers: BTreeMap::new(),
            headers_helper: None,
            name: None,
            ide_name: None,
            ide_running_in_windows: None,
            auth_token: None,
            id: None,
            oauth: None,
            scope: None,
            plugin_source: None,
        }
    }
}

/// JSON MCP config。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpJsonConfig {
    /// server map。
    #[serde(rename = "mcpServers")]
    pub mcp_servers: BTreeMap<String, McpConfig>,
}

/// serialized tool。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SerializedTool {
    /// name。
    pub name: String,
    /// description。
    pub description: String,
    /// input JSON schema。
    #[serde(
        rename = "inputJSONSchema",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub input_json_schema: Option<Value>,
    /// is MCP。
    #[serde(rename = "isMcp", default)]
    pub is_mcp: bool,
    /// original unnormalized name。
    #[serde(
        rename = "originalToolName",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub original_tool_name: Option<String>,
}

/// serialized client。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SerializedClient {
    /// client name。
    pub name: String,
    /// type。
    #[serde(rename = "type")]
    pub connection_type: String,
    /// capabilities。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Value>,
}

/// MCP CLI state。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpCliState {
    /// clients。
    pub clients: Vec<SerializedClient>,
    /// configs。
    pub configs: BTreeMap<String, McpConfig>,
    /// tools。
    pub tools: Vec<SerializedTool>,
    /// resources by server。
    pub resources: BTreeMap<String, Vec<Value>>,
    /// normalized name map。
    #[serde(
        rename = "normalizedNames",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub normalized_names: Option<BTreeMap<String, String>>,
}

/// 解析 `Header-Name: value` 数组。
pub fn parse_headers(header_array: &[String]) -> Result<McpHeaders, McpError> {
    let mut headers = McpHeaders::new();
    for header in header_array {
        let Some(colon_index) = header.find(':') else {
            return Err(McpError::InvalidInput {
                reason: format!(
                    "Invalid header format: \"{header}\". Expected format: \"Header-Name: value\""
                ),
            });
        };
        let key = header[..colon_index].trim();
        let value = header[colon_index + 1..].trim();
        if key.is_empty() {
            return Err(McpError::InvalidInput {
                reason: format!("Invalid header: \"{header}\". Header name cannot be empty."),
            });
        }
        headers.insert(key.to_string(), value.to_string());
    }
    Ok(headers)
}

/// stdio config command array。
pub fn server_command_array(config: &McpConfig) -> Option<Vec<String>> {
    if config.transport.as_deref().is_some_and(|ty| ty != "stdio") {
        return None;
    }
    let command = config.command.as_ref()?;
    let mut result = vec![command.clone()];
    result.extend(config.args.clone());
    Some(result)
}

/// command array exact match。
pub fn command_arrays_match(left: &[String], right: &[String]) -> bool {
    left == right
}

/// server URL。
pub fn server_url(config: &McpConfig) -> Option<&str> {
    config.url.as_deref()
}

/// 解包 CCR proxy URL。
pub fn unwrap_ccr_proxy_url(source: &str) -> String {
    const MARKERS: [&str; 2] = ["/v2/session_ingress/shttp/mcp/", "/v2/ccr-sessions/"];
    if !MARKERS.iter().any(|marker| source.contains(marker)) {
        return source.to_string();
    }
    let Ok(parsed) = url::Url::parse(source) else {
        return source.to_string();
    };
    parsed
        .query_pairs()
        .find(|(key, _)| key == "mcp_url")
        .map(|(_, value)| value.to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| source.to_string())
}

/// MCP server 去重签名。
pub fn mcp_server_signature(config: &McpConfig) -> Option<String> {
    if let Some(command) = server_command_array(config) {
        let command_json = serde_json::to_string(&command).ok()?;
        return Some(format!("stdio:{command_json}"));
    }
    config
        .url
        .as_ref()
        .map(|url| format!("url:{}", unwrap_ccr_proxy_url(url)))
}

/// 从旧 MCP config 构造运行态 server config。
///
/// 该函数只做配置形态转换，不建立网络或子进程连接。IDE 专用配置 `sse-ide`
/// / `ws-ide` 分别复用 SSE/WebSocket transport，并把 IDE 元数据写入 env，供
/// `connected_ide_display_name`
/// 和 IDE diff 路径转换读取。
pub fn mcp_config_to_server_config(
    name: &str,
    config: &McpConfig,
) -> Result<McpServerConfig, McpError> {
    if name.trim().is_empty() {
        return Err(McpError::InvalidInput {
            reason: t("mcp.serverNameEmpty").to_string(),
        });
    }
    if is_poem_in_chrome_mcp_server(name) {
        return Err(McpError::InvalidInput {
            reason: t_with_params("mcp.serverNameReservedForChrome", &[("name", name)]),
        });
    }
    let transport = config.transport.as_deref().unwrap_or("stdio");
    let mut server = match transport {
        "stdio" => {
            let command = config
                .command
                .as_deref()
                .filter(|command| !command.trim().is_empty())
                .ok_or_else(|| McpError::InvalidInput {
                    reason: t_with_params("mcp.stdioServerMissingCommand", &[("name", name)]),
                })?;
            McpServerConfig::stdio(name, command).with_args(config.args.clone())
        }
        "sse" | "sse-ide" => {
            let url = config
                .url
                .as_deref()
                .filter(|url| !url.trim().is_empty())
                .ok_or_else(|| McpError::InvalidInput {
                    reason: t_with_params(
                        "mcp.serverMissingUrl",
                        &[("transport", transport), ("name", name)],
                    ),
                })?;
            McpServerConfig::sse(name, url)
        }
        "http" | "streamable_http" => {
            let url = config
                .url
                .as_deref()
                .filter(|url| !url.trim().is_empty())
                .ok_or_else(|| McpError::InvalidInput {
                    reason: t_with_params(
                        "mcp.serverMissingUrl",
                        &[("transport", transport), ("name", name)],
                    ),
                })?;
            McpServerConfig::streamable_http(name, url)
        }
        "ws" | "ws-ide" => {
            let url = config
                .url
                .as_deref()
                .filter(|url| !url.trim().is_empty())
                .ok_or_else(|| McpError::InvalidInput {
                    reason: t_with_params(
                        "mcp.serverMissingUrl",
                        &[("transport", transport), ("name", name)],
                    ),
                })?;
            McpServerConfig::websocket(name, url)
        }
        other => {
            return Err(McpError::InvalidInput {
                reason: t_with_params(
                    "mcp.serverUnknownTransport",
                    &[("name", name), ("transport", other)],
                ),
            });
        }
    };

    for (key, value) in &config.env {
        server = server.with_env(key, value);
    }
    if let Some(ide_name) = config.ide_name.as_deref().filter(|value| !value.is_empty()) {
        server = server.with_env("ideName", ide_name);
    }
    if let Some(running_in_windows) = config.ide_running_in_windows {
        server = server.with_env(
            "ideRunningInWindows",
            if running_in_windows { "true" } else { "false" },
        );
    }
    if let Some(auth_token) = config
        .auth_token
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        server = server.with_env("authToken", auth_token);
    }
    Ok(server)
}

/// 从旧 MCP config map 构造运行态 server manager。
///
/// 返回的 manager 只包含配置实例，所有 server 仍处于未连接状态；调用方负责执行
/// connect、initialize 和 tools/list，避免把静态配置误当作已连接能力。
pub fn mcp_configs_to_server_manager(
    configs: &BTreeMap<String, McpConfig>,
) -> Result<McpServerManager, McpError> {
    let mut manager = McpServerManager::new();
    for (name, config) in configs {
        let server = mcp_config_to_server_config(name, config)?;
        if !manager.add_server(server) {
            return Err(McpError::InvalidInput {
                reason: t_with_params("mcp.serverDuplicate", &[("name", name)]),
            });
        }
    }
    Ok(manager)
}

/// plugin server 去重结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DedupPluginMcpServersResult {
    /// retained servers。
    pub servers: BTreeMap<String, McpConfig>,
    /// suppressed duplicates。
    pub suppressed: Vec<SuppressedMcpServer>,
}

/// 被去重的 server。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuppressedMcpServer {
    /// server name。
    pub name: String,
    /// duplicate of。
    pub duplicate_of: String,
}

/// 去重 plugin MCP servers。
pub fn dedup_plugin_mcp_servers(
    plugin_servers: &BTreeMap<String, McpConfig>,
    manual_servers: &BTreeMap<String, McpConfig>,
) -> DedupPluginMcpServersResult {
    let mut manual_sigs = BTreeMap::new();
    for (name, config) in manual_servers {
        if let Some(sig) = mcp_server_signature(config) {
            manual_sigs.entry(sig).or_insert_with(|| name.clone());
        }
    }

    let mut servers = BTreeMap::new();
    let mut suppressed = Vec::new();
    let mut seen_plugin_sigs: BTreeMap<String, String> = BTreeMap::new();
    for (name, config) in plugin_servers {
        let Some(sig) = mcp_server_signature(config) else {
            servers.insert(name.clone(), config.clone());
            continue;
        };
        if let Some(duplicate_of) = manual_sigs.get(&sig) {
            suppressed.push(SuppressedMcpServer {
                name: name.clone(),
                duplicate_of: duplicate_of.clone(),
            });
            continue;
        }
        if let Some(duplicate_of) = seen_plugin_sigs.get(&sig) {
            suppressed.push(SuppressedMcpServer {
                name: name.clone(),
                duplicate_of: duplicate_of.clone(),
            });
            continue;
        }
        seen_plugin_sigs.insert(sig, name.clone());
        servers.insert(name.clone(), config.clone());
    }

    DedupPluginMcpServersResult {
        servers,
        suppressed,
    }
}

/// tool/command/resource 摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedMcpItem {
    /// name。
    pub name: String,
    /// is MCP flag。
    pub is_mcp: bool,
    /// type。
    pub item_type: Option<String>,
    /// loadedFrom。
    pub loaded_from: Option<String>,
}

/// server resource 摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerResourceSummary {
    /// server。
    pub server: String,
    /// resource uri。
    pub uri: String,
}

/// command 是否属于 server。
pub fn command_belongs_to_server(command: &NamedMcpItem, server_name: &str) -> bool {
    let normalized = normalize_name_for_mcp(server_name);
    command.name.starts_with(&format!("mcp__{normalized}__"))
        || command.name.starts_with(&format!("{normalized}:"))
}

/// filter tools by server。
pub fn filter_tools_by_server(items: &[NamedMcpItem], server_name: &str) -> Vec<NamedMcpItem> {
    let prefix = format!("mcp__{}__", normalize_name_for_mcp(server_name));
    items
        .iter()
        .filter(|item| item.name.starts_with(&prefix))
        .cloned()
        .collect()
}

/// exclude tools by server。
pub fn exclude_tools_by_server(items: &[NamedMcpItem], server_name: &str) -> Vec<NamedMcpItem> {
    let prefix = format!("mcp__{}__", normalize_name_for_mcp(server_name));
    items
        .iter()
        .filter(|item| !item.name.starts_with(&prefix))
        .cloned()
        .collect()
}

/// filter commands by server。
pub fn filter_commands_by_server(items: &[NamedMcpItem], server_name: &str) -> Vec<NamedMcpItem> {
    items
        .iter()
        .filter(|item| command_belongs_to_server(item, server_name))
        .cloned()
        .collect()
}

/// filter MCP prompts only by server。
pub fn filter_mcp_prompts_by_server(
    items: &[NamedMcpItem],
    server_name: &str,
) -> Vec<NamedMcpItem> {
    items
        .iter()
        .filter(|item| {
            command_belongs_to_server(item, server_name)
                && !(item.item_type.as_deref() == Some("prompt")
                    && item.loaded_from.as_deref() == Some("mcp"))
        })
        .cloned()
        .collect()
}

/// exclude commands by server。
pub fn exclude_commands_by_server(items: &[NamedMcpItem], server_name: &str) -> Vec<NamedMcpItem> {
    items
        .iter()
        .filter(|item| !command_belongs_to_server(item, server_name))
        .cloned()
        .collect()
}

/// filter resources by server。
pub fn filter_resources_by_server(
    items: &[ServerResourceSummary],
    server_name: &str,
) -> Vec<ServerResourceSummary> {
    items
        .iter()
        .filter(|item| item.server == server_name)
        .cloned()
        .collect()
}

/// exclude resources map by server。
pub fn exclude_resources_by_server(
    resources: &BTreeMap<String, Vec<ServerResourceSummary>>,
    server_name: &str,
) -> BTreeMap<String, Vec<ServerResourceSummary>> {
    let mut result = resources.clone();
    result.remove(server_name);
    result
}

/// tool name 是否来自 MCP server。
pub fn is_tool_from_mcp_server(tool_name: &str, server_name: &str) -> bool {
    mcp_info_from_string(tool_name)
        .map(|info| info.server_name == server_name)
        .unwrap_or(false)
}

/// 是否 MCP tool。
pub fn is_mcp_tool(tool: &NamedMcpItem) -> bool {
    tool.name.starts_with("mcp__") || tool.is_mcp
}

/// 是否 MCP command。
pub fn is_mcp_command(command: &NamedMcpItem) -> bool {
    command.name.starts_with("mcp__") || command.is_mcp
}

/// 从 tool name 推断 server scope。
pub fn mcp_server_scope_from_tool_name(
    tool_name: &str,
    configs: &BTreeMap<String, McpConfig>,
) -> Option<ConfigScope> {
    if !tool_name.starts_with("mcp__") {
        return None;
    }
    let info = mcp_info_from_string(tool_name)?;
    configs
        .get(&info.server_name)
        .and_then(|config| config.scope)
        .or_else(|| {
            if info.server_name.starts_with("poem_ai_") {
                Some(ConfigScope::PoemAiAi)
            } else {
                None
            }
        })
}

/// logging-safe base URL，去掉 query 和尾随 slash。
pub fn logging_safe_mcp_base_url(config: &McpConfig) -> Option<String> {
    let url = config.url.as_ref()?;
    let mut parsed = url::Url::parse(url).ok()?;
    parsed.set_query(None);
    Some(parsed.to_string().trim_end_matches('/').to_string())
}

/// 稳定 hash 输入字符串。
///
/// 当前不暴露 cryptographic hash，使用排序后的 JSON 作为稳定比较输入，供上层 hash。
pub fn stable_config_json_without_scope(config: &McpConfig) -> Result<String, McpError> {
    let mut value = serde_json::to_value(config).map_err(|error| McpError::Parse {
        reason: t_with_params(
            "mcp.configModel.serializeFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    if let Some(object) = value.as_object_mut() {
        object.remove("scope");
    }
    stable_json(&value)
}

fn stable_json(value: &Value) -> Result<String, McpError> {
    let normalized = normalize_json_for_stable_hash(value);
    serde_json::to_string(&normalized).map_err(|error| McpError::Parse {
        reason: t_with_params(
            "mcp.configModel.serializeStableFailed",
            &[("error", &error.to_string())],
        ),
    })
}

fn normalize_json_for_stable_hash(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut sorted = serde_json::Map::new();
            for key in object.keys().collect::<BTreeSet<_>>() {
                sorted.insert(key.clone(), normalize_json_for_stable_hash(&object[key]));
            }
            Value::Object(sorted)
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(normalize_json_for_stable_hash).collect())
        }
        other => other.clone(),
    }
}

/// 构造工具列表 schema 值。
pub fn serialized_tool_schema(name: &str, description: &str) -> SerializedTool {
    SerializedTool {
        name: name.to_string(),
        description: description.to_string(),
        input_json_schema: Some(json!({"type":"object"})),
        is_mcp: true,
        original_tool_name: None,
    }
}

/// URL encode helper re-export for config code.
pub fn encode_mcp_query_value(value: &str) -> String {
    urlencoding::encode(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scope_and_transport() {
        assert_eq!(ConfigScope::parse(None).unwrap(), ConfigScope::Local);
        assert!(ConfigScope::parse(Some("bad")).is_err());
        assert_eq!(
            McpConfigTransport::parse_cli_transport(Some("http")).unwrap(),
            McpConfigTransport::Http
        );
        assert!(McpConfigTransport::parse_cli_transport(Some("ws")).is_err());
    }

    #[test]
    fn parses_headers_like_ts() {
        let headers = parse_headers(&["A: 1".to_string(), "B: two:three".to_string()]).unwrap();
        assert_eq!(headers.get("A").unwrap(), "1");
        assert_eq!(headers.get("B").unwrap(), "two:three");
        assert!(parse_headers(&["missing".to_string()]).is_err());
        assert!(parse_headers(&[": value".to_string()]).is_err());
    }

    #[test]
    fn builds_signatures_and_unwraps_ccr_proxy_urls() {
        let stdio = McpConfig::stdio("node");
        assert_eq!(mcp_server_signature(&stdio).unwrap(), r#"stdio:["node"]"#);
        let proxy = "https://api.test/v2/session_ingress/shttp/mcp/x?mcp_url=https%3A%2F%2Fvendor.test%2Fmcp";
        assert_eq!(unwrap_ccr_proxy_url(proxy), "https://vendor.test/mcp");
        let remote = McpConfig::remote(McpConfigTransport::Http, proxy);
        assert_eq!(
            mcp_server_signature(&remote).unwrap(),
            "url:https://vendor.test/mcp"
        );
    }

    #[test]
    fn mcp_config_to_server_config_maps_stdio_and_env() {
        let mut config = McpConfig::stdio("node");
        config.args = vec!["server.js".to_string()];
        config.env.insert("DEBUG".to_string(), "1".to_string());

        let server = mcp_config_to_server_config("filesystem", &config).unwrap();

        assert_eq!(server.name, "filesystem");
        assert_eq!(server.transport, "stdio");
        assert_eq!(server.command.as_deref(), Some("node"));
        assert_eq!(server.args, vec!["server.js"]);
        assert_eq!(server.env.get("DEBUG").map(String::as_str), Some("1"));
    }

    #[test]
    fn mcp_config_rejects_poem_in_chrome_reserved_name() {
        let config = McpConfig::stdio("node");
        let error = mcp_config_to_server_config("poem-in-chrome", &config).unwrap_err();

        assert!(matches!(error, McpError::InvalidInput { .. }));
        assert_eq!(error.error_code(), "0xP000F001");
    }

    #[test]
    fn mcp_config_allows_non_reserved_chrome_like_name() {
        let mut configs = BTreeMap::new();
        configs.insert("poem in chrome".to_string(), McpConfig::stdio("node"));

        let manager = mcp_configs_to_server_manager(&configs).unwrap();

        assert!(manager.get_server("poem in chrome").is_some());
    }

    #[test]
    fn mcp_config_to_server_config_maps_sse_ide_metadata() {
        let mut config = McpConfig::remote(McpConfigTransport::SseIde, "http://127.0.0.1:1234/sse");
        config.ide_name = Some("VS Code".to_string());
        config.ide_running_in_windows = Some(true);

        let server = mcp_config_to_server_config("ide", &config).unwrap();

        assert_eq!(server.name, "ide");
        assert_eq!(server.transport, "sse");
        assert_eq!(server.url.as_deref(), Some("http://127.0.0.1:1234/sse"));
        assert_eq!(
            server.env.get("ideName").map(String::as_str),
            Some("VS Code")
        );
        assert_eq!(
            server.env.get("ideRunningInWindows").map(String::as_str),
            Some("true")
        );
    }

    #[test]
    fn mcp_configs_to_server_manager_keeps_servers_disconnected() {
        let mut configs = BTreeMap::new();
        configs.insert(
            "remote".to_string(),
            McpConfig::remote(McpConfigTransport::Http, "https://example.test/mcp"),
        );

        let manager = mcp_configs_to_server_manager(&configs).unwrap();
        let server = manager.get_server("remote").unwrap();

        assert_eq!(server.config.transport, "streamable_http");
        assert!(!server.is_connected());
    }

    #[test]
    fn mcp_config_to_server_config_maps_ws_ide_metadata() {
        let mut config = McpConfig::remote(McpConfigTransport::WsIde, "ws://127.0.0.1:1234");
        config.ide_name = Some("Cursor".to_string());
        config.auth_token = Some("token-1".to_string());

        let server = mcp_config_to_server_config("ide", &config).unwrap();

        assert_eq!(server.name, "ide");
        assert_eq!(server.transport, "websocket");
        assert_eq!(server.url.as_deref(), Some("ws://127.0.0.1:1234"));
        assert_eq!(
            server.env.get("ideName").map(String::as_str),
            Some("Cursor")
        );
        assert_eq!(
            server.env.get("authToken").map(String::as_str),
            Some("token-1")
        );
    }

    #[test]
    fn dedups_plugin_servers_against_manual_and_earlier_plugins() {
        let mut manual = BTreeMap::new();
        manual.insert("manual".to_string(), McpConfig::stdio("node"));
        let mut plugins = BTreeMap::new();
        plugins.insert("plugin:a".to_string(), McpConfig::stdio("node"));
        plugins.insert("plugin:b".to_string(), McpConfig::stdio("python"));
        plugins.insert("plugin:c".to_string(), McpConfig::stdio("python"));

        let result = dedup_plugin_mcp_servers(&plugins, &manual);
        assert!(result.servers.contains_key("plugin:b"));
        assert_eq!(
            result.suppressed,
            vec![
                SuppressedMcpServer {
                    name: "plugin:a".to_string(),
                    duplicate_of: "manual".to_string()
                },
                SuppressedMcpServer {
                    name: "plugin:c".to_string(),
                    duplicate_of: "plugin:b".to_string()
                }
            ]
        );
    }

    #[test]
    fn filters_tools_commands_and_resources_by_server() {
        let items = vec![
            NamedMcpItem {
                name: "mcp__github__search".to_string(),
                is_mcp: true,
                item_type: None,
                loaded_from: None,
            },
            NamedMcpItem {
                name: "other".to_string(),
                is_mcp: false,
                item_type: None,
                loaded_from: None,
            },
            NamedMcpItem {
                name: "github:skill".to_string(),
                is_mcp: true,
                item_type: Some("prompt".to_string()),
                loaded_from: Some("mcp".to_string()),
            },
        ];
        assert_eq!(filter_tools_by_server(&items, "github").len(), 1);
        assert_eq!(exclude_tools_by_server(&items, "github").len(), 2);
        assert_eq!(filter_commands_by_server(&items, "github").len(), 2);
        assert_eq!(filter_mcp_prompts_by_server(&items, "github").len(), 1);
        assert!(is_tool_from_mcp_server("mcp__github__search", "github"));
    }

    #[test]
    fn scope_from_tool_name_supports_poem_ai_fallback() {
        let mut configs = BTreeMap::new();
        let mut config = McpConfig::stdio("node");
        config.scope = Some(ConfigScope::Project);
        configs.insert("github".to_string(), config);
        assert_eq!(
            mcp_server_scope_from_tool_name("mcp__github__search", &configs),
            Some(ConfigScope::Project)
        );
        assert_eq!(
            mcp_server_scope_from_tool_name("mcp__poem_ai_Gmail__search", &configs),
            Some(ConfigScope::PoemAiAi)
        );
    }

    #[test]
    fn logging_safe_url_strips_query_and_trailing_slash() {
        let config = McpConfig::remote(
            McpConfigTransport::Http,
            "https://example.test/mcp/?token=secret",
        );
        assert_eq!(
            logging_safe_mcp_base_url(&config).unwrap(),
            "https://example.test/mcp"
        );
    }

    #[test]
    fn stable_config_json_ignores_scope_and_sorts_keys() {
        let mut config = McpConfig::stdio("node");
        config.scope = Some(ConfigScope::Project);
        config.env.insert("B".to_string(), "2".to_string());
        config.env.insert("A".to_string(), "1".to_string());
        let stable = stable_config_json_without_scope(&config).unwrap();
        assert!(!stable.contains("scope"));
        assert!(stable.find("\"A\"").unwrap() < stable.find("\"B\"").unwrap());
    }
}
