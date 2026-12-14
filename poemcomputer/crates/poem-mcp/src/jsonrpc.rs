use crate::{
    ElicitationParams, ElicitationRequest, InitializeRequest, McpElicitationHandler,
    McpElicitationHookRuntime, McpElicitationResponder, McpError, McpRegistry,
};
use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

/// JSON-RPC 版本号。
const JSONRPC_VERSION: &str = "2.0";
/// MCP elicitation request 的候选 method。
///
/// 当前 TS SDK 通过 `ElicitRequestSchema` 注册，wire method 在不同 SDK 版本里可能
/// 使用 `elicitation/create` 或 `elicitation/request`，这里兼容两者以降低迁移风险。
pub const ELICITATION_REQUEST_METHODS: [&str; 2] = ["elicitation/create", "elicitation/request"];
/// MCP URL elicitation completion notification 的候选 method。
const ELICITATION_COMPLETE_METHODS: [&str; 2] = [
    "notifications/elicitationComplete",
    "notifications/elicitation/complete",
];

/// JSON-RPC ID。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum McpJsonRpcId {
    /// 字符串 ID。
    String(String),
    /// 数字 ID。
    Number(i64),
}

impl McpJsonRpcId {
    /// 转换为稳定字符串。
    pub fn as_stable_string(&self) -> String {
        match self {
            Self::String(value) => value.clone(),
            Self::Number(value) => value.to_string(),
        }
    }
}

impl From<String> for McpJsonRpcId {
    /// 从字符串创建 ID。
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<&str> for McpJsonRpcId {
    /// 从字符串切片创建 ID。
    fn from(value: &str) -> Self {
        Self::String(value.to_string())
    }
}

impl From<i64> for McpJsonRpcId {
    /// 从数字创建 ID。
    fn from(value: i64) -> Self {
        Self::Number(value)
    }
}

/// 标准 JSON-RPC 消息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum McpJsonRpcMessage {
    /// 带 ID 的请求。
    Request(McpJsonRpcWireRequest),
    /// 不带 ID 的通知。
    Notification(McpJsonRpcWireNotification),
    /// 响应。
    Response(McpJsonRpcWireResponse),
}

/// 标准 JSON-RPC 请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpJsonRpcWireRequest {
    /// JSON-RPC 版本。
    pub jsonrpc: String,
    /// 请求 ID。
    pub id: McpJsonRpcId,
    /// 方法名。
    pub method: String,
    /// 参数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl McpJsonRpcWireRequest {
    /// 创建标准 JSON-RPC 请求。
    pub fn new(
        id: impl Into<McpJsonRpcId>,
        method: impl Into<String>,
        params: Option<Value>,
    ) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: id.into(),
            method: method.into(),
            params,
        }
    }
}

/// 标准 JSON-RPC 通知。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpJsonRpcWireNotification {
    /// JSON-RPC 版本。
    pub jsonrpc: String,
    /// 方法名。
    pub method: String,
    /// 参数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl McpJsonRpcWireNotification {
    /// 创建标准 JSON-RPC 通知。
    pub fn new(method: impl Into<String>, params: Option<Value>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            method: method.into(),
            params,
        }
    }
}

/// 标准 JSON-RPC 错误对象。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpJsonRpcErrorObject {
    /// 错误码。
    pub code: i64,
    /// 错误消息。
    pub message: String,
}

/// 标准 JSON-RPC 响应。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpJsonRpcWireResponse {
    /// JSON-RPC 版本。
    pub jsonrpc: String,
    /// 请求 ID。
    pub id: McpJsonRpcId,
    /// 结果。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// 错误。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<McpJsonRpcErrorObject>,
}

impl McpJsonRpcWireResponse {
    /// 创建成功响应。
    pub fn ok(id: impl Into<McpJsonRpcId>, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: id.into(),
            result: Some(result),
            error: None,
        }
    }

    /// 创建错误响应。
    pub fn error(id: impl Into<McpJsonRpcId>, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: id.into(),
            result: None,
            error: Some(McpJsonRpcErrorObject {
                code,
                message: message.into(),
            }),
        }
    }
}

/// server-to-client JSON-RPC 分发结果。
#[derive(Debug, Clone, PartialEq)]
pub enum McpServerToClientDispatch {
    /// 产生了需要写回服务端的响应。
    Response(McpJsonRpcWireResponse),
    /// 通知已处理，不需要响应。
    NotificationHandled,
    /// method 不属于当前分发器。
    Unhandled,
}

/// MCP JSON-RPC 请求。
///
/// 请求保存 id、method 和 params 文本，便于 stdio/http transport 复用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpJsonRpcRequest {
    /// JSON-RPC 请求 ID。
    pub id: String,
    /// 方法名称。
    pub method: String,
    /// 参数 JSON 文本。
    pub params_json: String,
}

/// MCP JSON-RPC 响应。
///
/// 响应保存 id、结果文本和可选错误文本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpJsonRpcResponse {
    /// JSON-RPC 请求 ID。
    pub id: String,
    /// 结果 JSON 文本。
    pub result_json: Option<String>,
    /// 错误文本。
    pub error: Option<String>,
}

impl McpJsonRpcResponse {
    /// 构造成功响应。
    ///
    /// `id` 是请求 ID；`result_json` 是结果 JSON 文本。
    pub fn ok(id: impl Into<String>, result_json: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            result_json: Some(result_json.into()),
            error: None,
        }
    }

    /// 构造错误响应。
    ///
    /// `id` 是请求 ID；`error` 是稳定错误文本。
    pub fn err(id: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            result_json: None,
            error: Some(error.into()),
        }
    }
}

/// 分发 server-to-client JSON-RPC 消息。
///
/// `server_name` 是当前 MCP 连接名称；`message` 是从传输层读到的标准 JSON-RPC 消息；
/// `elicitation_handler` 负责处理 MCP elicitation request/notification。
pub fn dispatch_server_to_client_elicitation<R, H>(
    server_name: &str,
    message: McpJsonRpcMessage,
    elicitation_handler: &mut McpElicitationHandler<R, H>,
) -> Result<McpServerToClientDispatch, McpError>
where
    R: McpElicitationResponder,
    H: McpElicitationHookRuntime,
{
    match message {
        McpJsonRpcMessage::Request(request) => {
            dispatch_elicitation_request(server_name, request, elicitation_handler)
        }
        McpJsonRpcMessage::Notification(notification) => {
            dispatch_elicitation_notification(server_name, notification, elicitation_handler)
        }
        McpJsonRpcMessage::Response(_) => Ok(McpServerToClientDispatch::Unhandled),
    }
}

/// 从 JSON 字符串解析并分发 server-to-client JSON-RPC 消息。
pub fn dispatch_server_to_client_elicitation_json<R, H>(
    server_name: &str,
    message_json: &str,
    elicitation_handler: &mut McpElicitationHandler<R, H>,
) -> Result<McpServerToClientDispatch, McpError>
where
    R: McpElicitationResponder,
    H: McpElicitationHookRuntime,
{
    let message: McpJsonRpcMessage =
        serde_json::from_str(message_json).map_err(|error| McpError::Parse {
            reason: t_with_params(
                "mcp.jsonrpc.parseMessageFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    dispatch_server_to_client_elicitation(server_name, message, elicitation_handler)
}

/// 分发 elicitation request。
fn dispatch_elicitation_request<R, H>(
    server_name: &str,
    request: McpJsonRpcWireRequest,
    elicitation_handler: &mut McpElicitationHandler<R, H>,
) -> Result<McpServerToClientDispatch, McpError>
where
    R: McpElicitationResponder,
    H: McpElicitationHookRuntime,
{
    if !ELICITATION_REQUEST_METHODS.contains(&request.method.as_str()) {
        return Ok(McpServerToClientDispatch::Unhandled);
    }

    let params_value = request.params.clone().unwrap_or_else(|| json!({}));
    let params: ElicitationParams =
        serde_json::from_value(params_value).map_err(|error| McpError::Parse {
            reason: t_with_params(
                "mcp.jsonrpc.parseElicitationParamsFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    let elicitation_request =
        ElicitationRequest::new(server_name, request.id.as_stable_string(), params);
    let result = elicitation_handler.handle_request(elicitation_request)?;
    let result_value = serde_json::to_value(result).map_err(|error| McpError::Parse {
        reason: t_with_params(
            "mcp.jsonrpc.serializeElicitationResultFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    Ok(McpServerToClientDispatch::Response(
        McpJsonRpcWireResponse::ok(request.id, result_value),
    ))
}

/// 分发 elicitation notification。
fn dispatch_elicitation_notification<R, H>(
    server_name: &str,
    notification: McpJsonRpcWireNotification,
    elicitation_handler: &mut McpElicitationHandler<R, H>,
) -> Result<McpServerToClientDispatch, McpError>
where
    R: McpElicitationResponder,
    H: McpElicitationHookRuntime,
{
    if !ELICITATION_COMPLETE_METHODS.contains(&notification.method.as_str()) {
        return Ok(McpServerToClientDispatch::Unhandled);
    }

    let params = notification.params.unwrap_or_else(|| json!({}));
    let elicitation_id = params
        .get("elicitationId")
        .and_then(Value::as_str)
        .ok_or_else(|| McpError::InvalidInput {
            reason: t("mcp.elicitationMissingId").to_string(),
        })?;
    elicitation_handler.handle_completion_notification(server_name, elicitation_id)?;
    Ok(McpServerToClientDispatch::NotificationHandled)
}

/// MCP JSON-RPC 处理器。
///
/// 处理器持有 registry 引用，并把 JSON-RPC method 分发到 MCP 能力。
pub struct McpJsonRpcHandler<'a> {
    /// MCP 注册表。
    registry: &'a McpRegistry,
}

impl<'a> McpJsonRpcHandler<'a> {
    /// 创建处理器。
    ///
    /// `registry` 是 MCP 能力注册表；返回值不启动 transport。
    pub fn new(registry: &'a McpRegistry) -> Self {
        Self { registry }
    }

    /// 处理 JSON-RPC 请求。
    ///
    /// `request` 是结构化请求；`token` 是可选鉴权 token。
    /// 返回值是结构化响应；未知方法会返回错误响应。
    pub fn handle(&self, request: McpJsonRpcRequest, token: Option<&str>) -> McpJsonRpcResponse {
        match self.dispatch(&request, token) {
            Ok(result) => McpJsonRpcResponse::ok(request.id, result),
            Err(error) => McpJsonRpcResponse::err(request.id, error.to_string()),
        }
    }

    /// 分发 JSON-RPC 方法。
    ///
    /// `request` 是请求；`token` 是鉴权 token。
    /// 返回值是 JSON 字符串结果。
    fn dispatch(
        &self,
        request: &McpJsonRpcRequest,
        token: Option<&str>,
    ) -> Result<String, McpError> {
        match request.method.as_str() {
            "initialize" => {
                let response = self.registry.initialize(
                    InitializeRequest {
                        client_name: "jsonrpc".to_string(),
                        client_version: "1".to_string(),
                        protocol_version: "2026-01-01".to_string(),
                        capabilities: crate::ClientCapabilities::default(),
                    },
                    token,
                )?;
                json_result(json!({
                    "server": response.server_name,
                    "capabilities": response.capability_names.len()
                }))
            }
            "tools/list" => {
                let tools = self.registry.list_tools(false, Duration::from_secs(1))?;
                let tool_values = tools
                    .iter()
                    .map(tool_to_list_value)
                    .collect::<Result<Vec<_>, _>>()?;
                json_result(json!({ "tools": tool_values }))
            }
            "tools/call" => {
                let params = parse_params_object(&request.params_json)?;
                let name = required_string_field(&params, "name", "tools/call")?;
                let result = self.registry.call_tool(&name, &request.params_json)?;
                json_result(json!({
                    "content": [{
                        "type": "text",
                        "text": result
                    }]
                }))
            }
            "resources/list" => {
                let resource_values = self
                    .registry
                    .resources
                    .iter()
                    .map(resource_to_list_value)
                    .collect::<Vec<_>>();
                json_result(json!({ "resources": resource_values }))
            }
            "resources/templates/list" => {
                let resource_template_values = self
                    .registry
                    .resource_templates
                    .iter()
                    .map(resource_template_to_list_value)
                    .collect::<Vec<_>>();
                json_result(json!({ "resourceTemplates": resource_template_values }))
            }
            "resources/read" => {
                let params = parse_params_object(&request.params_json)?;
                let uri = required_string_field(&params, "uri", "resources/read")?;
                let resource = self
                    .registry
                    .resources
                    .iter()
                    .find(|resource| resource.uri == uri)
                    .ok_or_else(|| McpError::InvalidInput {
                        reason: t_with_params("mcp.resourceNotFound", &[("uri", &uri.to_string())]),
                    })?;
                json_result(json!({ "contents": [resource_to_read_value(resource)] }))
            }
            "prompts/list" => {
                let prompt_values = self
                    .registry
                    .prompts
                    .iter()
                    .map(prompt_to_list_value)
                    .collect::<Vec<_>>();
                json_result(json!({ "prompts": prompt_values }))
            }
            "prompts/get" => {
                let params = parse_params_object(&request.params_json)?;
                let name = required_string_field(&params, "name", "prompts/get")?;
                let prompt = self.registry.get_prompt(&name)?;
                json_result(json!({
                    "messages": [{
                        "role": "user",
                        "content": {
                            "type": "text",
                            "text": prompt
                        }
                    }]
                }))
            }
            other => Err(McpError::InvalidInput {
                reason: t_with_params("mcp.jsonrpc.unknownMethod", &[("method", other)]),
            }),
        }
    }
}

/// 序列化 MCP 工具列表项。
///
/// `tool` 是注册表中的工具描述；返回值只包含 MCP `tools/list` 协议字段。
/// input schema 以 JSON 文本存储，这里必须解析为对象返回，保证 TS SDK 的
/// `ListToolsResultSchema` 能按结构化 schema 校验。
fn tool_to_list_value(tool: &crate::McpTool) -> Result<Value, McpError> {
    let input_schema =
        serde_json::from_str::<Value>(&tool.input_schema).map_err(|error| McpError::Parse {
            reason: t_with_params(
                "mcp.jsonrpc.parseInputSchemaFailed",
                &[("tool", &tool.name), ("error", &error.to_string())],
            ),
        })?;
    let mut value = json!({
        "name": tool.name,
        "description": tool.description,
        "inputSchema": input_schema
    });
    if let Some(annotations) = &tool.annotations {
        value["annotations"] = json!({
            "readOnlyHint": annotations.read_only,
            "idempotentHint": annotations.idempotent,
            "destructiveHint": annotations.destructive,
            "openWorldHint": annotations.open_world,
        });
    }
    if let Some(meta) = &tool.meta {
        value["_meta"] = Value::Object(meta.clone());
    }
    Ok(value)
}

/// 序列化 MCP 资源列表项。
///
/// `resource` 是注册表中的资源；返回值只包含资源元数据，不包含正文，避免
/// `resources/list` 泄漏需要通过 `resources/read` 获取的内容。
fn resource_to_list_value(resource: &crate::McpResource) -> Value {
    let mut value = json!({
        "uri": resource.uri,
        "name": resource.name,
    });
    if let Some(mime_type) = &resource.mime_type {
        value["mimeType"] = json!(mime_type);
    }
    if let Some(description) = &resource.description {
        value["description"] = json!(description);
    }
    value
}

/// 序列化 MCP 资源模板列表项。
///
/// `template` 是注册表中的资源模板；返回值匹配 MCP
/// `resources/templates/list` 的 `resourceTemplates` 数组元素形状。
fn resource_template_to_list_value(template: &crate::ResourceTemplate) -> Value {
    let mut value = json!({
        "uriTemplate": template.uri_template,
        "name": template.name,
    });
    if let Some(mime_type) = &template.mime_type {
        value["mimeType"] = json!(mime_type);
    }
    if !template.description.is_empty() {
        value["description"] = json!(template.description);
    }
    value
}

/// 序列化 MCP 资源读取内容。
///
/// `resource` 是注册表中的资源；返回值匹配 MCP `resources/read` 的 `contents`
/// 数组元素形状。当前本地注册表只保存文本内容，因此只输出 `text`，不伪造 blob。
fn resource_to_read_value(resource: &crate::McpResource) -> Value {
    let mut value = json!({
        "uri": resource.uri,
        "text": resource.content
    });
    if let Some(mime_type) = &resource.mime_type {
        value["mimeType"] = json!(mime_type);
    }
    value
}

/// 序列化 MCP prompt 列表项。
///
/// `prompt` 是注册表中的 prompt；返回值只包含名称、说明和参数定义，不包含模板正文。
fn prompt_to_list_value(prompt: &crate::McpPrompt) -> Value {
    let arguments = prompt
        .arguments
        .iter()
        .map(|argument| {
            json!({
                "name": argument.name,
                "description": argument.description,
                "required": argument.required
            })
        })
        .collect::<Vec<_>>();
    json!({
        "name": prompt.name,
        "description": prompt.description,
        "arguments": arguments
    })
}

/// 把结构化 JSON 值序列化为响应文本。
///
/// `value` 是已经构造好的 JSON 结果；返回值是标准 JSON 文本。
/// 该函数只做序列化，不拼接字符串，避免 MCP 参数里包含引号、反斜杠或换行时破坏 wire JSON。
fn json_result(value: Value) -> Result<String, McpError> {
    serde_json::to_string(&value).map_err(|error| McpError::Parse {
        reason: t_with_params(
            "mcp.jsonrpc.serializeResultFailed",
            &[("error", &error.to_string())],
        ),
    })
}

/// 解析 JSON-RPC params 对象。
///
/// `source` 是请求中的 params JSON 文本；返回值必须是 JSON object。
/// 当 params 不是合法 JSON 或不是对象时返回结构化错误，避免旧手写解析误接受嵌套或损坏输入。
fn parse_params_object(source: &str) -> Result<Value, McpError> {
    let value: Value = serde_json::from_str(source).map_err(|error| McpError::Parse {
        reason: t_with_params(
            "mcp.jsonrpc.parseParamsFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    if value.is_object() {
        Ok(value)
    } else {
        Err(McpError::InvalidInput {
            reason: t("mcp.jsonRpcParamsMustBeObject").to_string(),
        })
    }
}

/// 读取必需字符串字段。
///
/// `params` 是已解析的参数对象；`field` 是字段名；`method` 用于错误文案。
/// 返回值是字段字符串；缺失或类型不匹配时返回稳定错误。
fn required_string_field(params: &Value, field: &str, method: &str) -> Result<String, McpError> {
    params
        .get(field)
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .ok_or_else(|| McpError::InvalidInput {
            reason: t_with_params(
                "mcp.methodMissingField",
                &[("method", method), ("field", field)],
            ),
        })
}

#[cfg(test)]
mod tests {
    use super::{
        McpJsonRpcHandler, McpJsonRpcMessage, McpJsonRpcRequest, McpJsonRpcWireNotification,
        McpJsonRpcWireRequest, McpServerToClientDispatch, dispatch_server_to_client_elicitation,
        dispatch_server_to_client_elicitation_json,
    };
    use crate::{
        AuthPolicy, ElicitationAction, ElicitationCompletionRegistry, ElicitationParams,
        ElicitationResult, FnElicitationResponder, McpElicitationHandler, McpPermissionMode,
        McpPrompt, McpRegistry, McpResource, McpTool, NoopElicitationHookRuntime, ResourceTemplate,
    };
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    /// 校验 JSON-RPC 可以列出工具。
    #[test]
    fn jsonrpc_lists_tools() {
        let mut registry = McpRegistry::new(AuthPolicy::default());
        registry.tools.push(McpTool::new("Read", "read", "{}"));
        let handler = McpJsonRpcHandler::new(&registry);
        let response = handler.handle(
            McpJsonRpcRequest {
                id: "1".to_string(),
                method: "tools/list".to_string(),
                params_json: "{}".to_string(),
            },
            None,
        );
        let result: serde_json::Value =
            serde_json::from_str(&response.result_json.unwrap()).unwrap();
        assert_eq!(result["tools"][0]["name"], "Read");
        assert_eq!(result["tools"][0]["description"], "read");
        assert_eq!(result["tools"][0]["inputSchema"], json!({}));
    }

    #[test]
    fn jsonrpc_lists_tool_meta_like_mcp_sdk_tools() {
        let mut meta = serde_json::Map::new();
        meta.insert("poemai/alwaysLoad".to_string(), json!(true));
        meta.insert("poemai/searchHint".to_string(), json!("browser tabs"));
        let mut registry = McpRegistry::new(AuthPolicy::default());
        registry
            .tools
            .push(McpTool::new("tabs", "tabs", "{}").with_meta(meta));
        let handler = McpJsonRpcHandler::new(&registry);

        let response = handler.handle(
            McpJsonRpcRequest {
                id: "tool-meta".to_string(),
                method: "tools/list".to_string(),
                params_json: "{}".to_string(),
            },
            None,
        );
        let result: serde_json::Value =
            serde_json::from_str(&response.result_json.unwrap()).unwrap();
        assert_eq!(result["tools"][0]["_meta"]["poemai/alwaysLoad"], true);
        assert_eq!(
            result["tools"][0]["_meta"]["poemai/searchHint"],
            "browser tabs"
        );
    }

    /// 校验 JSON-RPC 可以按 MCP 协议列出资源和 prompt 元数据。
    ///
    /// 该用例覆盖 TS SDK `ListResourcesResultSchema` 与 `ListPromptsResultSchema`
    /// 期望的数组形状，避免迁移版返回数量导致客户端 schema 校验失败。
    #[test]
    fn jsonrpc_lists_resources_and_prompts_as_metadata_arrays() {
        let mut registry = McpRegistry::new(AuthPolicy::default());
        registry.resources.push(
            McpResource::new(
                "poemai://status",
                "status",
                "text/plain",
                "secret body should not be listed",
            )
            .with_description("runtime status"),
        );
        registry.resource_templates.push(ResourceTemplate {
            uri_template: "poemai://docs/{path}".to_string(),
            name: "Docs by path".to_string(),
            description: "Read docs by path".to_string(),
            mime_type: Some("text/markdown".to_string()),
        });
        registry.prompts.push(
            McpPrompt::new("review", "review code", "hidden template {file}").with_argument(
                "file",
                "file path",
                true,
            ),
        );
        let handler = McpJsonRpcHandler::new(&registry);

        let resources_response = handler.handle(
            McpJsonRpcRequest {
                id: "resources".to_string(),
                method: "resources/list".to_string(),
                params_json: "{}".to_string(),
            },
            None,
        );
        let resources: serde_json::Value =
            serde_json::from_str(&resources_response.result_json.unwrap()).unwrap();
        assert_eq!(resources["resources"][0]["uri"], "poemai://status");
        assert_eq!(resources["resources"][0]["name"], "status");
        assert_eq!(resources["resources"][0]["mimeType"], "text/plain");
        assert_eq!(resources["resources"][0]["description"], "runtime status");
        assert!(resources["resources"][0].get("content").is_none());

        let templates_response = handler.handle(
            McpJsonRpcRequest {
                id: "resource-templates".to_string(),
                method: "resources/templates/list".to_string(),
                params_json: "{}".to_string(),
            },
            None,
        );
        let templates: serde_json::Value =
            serde_json::from_str(&templates_response.result_json.unwrap()).unwrap();
        assert_eq!(
            templates["resourceTemplates"][0]["uriTemplate"],
            "poemai://docs/{path}"
        );
        assert_eq!(templates["resourceTemplates"][0]["name"], "Docs by path");
        assert_eq!(
            templates["resourceTemplates"][0]["description"],
            "Read docs by path"
        );
        assert_eq!(
            templates["resourceTemplates"][0]["mimeType"],
            "text/markdown"
        );

        let prompts_response = handler.handle(
            McpJsonRpcRequest {
                id: "prompts".to_string(),
                method: "prompts/list".to_string(),
                params_json: "{}".to_string(),
            },
            None,
        );
        let prompts: serde_json::Value =
            serde_json::from_str(&prompts_response.result_json.unwrap()).unwrap();
        assert_eq!(prompts["prompts"][0]["name"], "review");
        assert_eq!(prompts["prompts"][0]["description"], "review code");
        assert_eq!(prompts["prompts"][0]["arguments"][0]["name"], "file");
        assert_eq!(prompts["prompts"][0]["arguments"][0]["required"], true);
        assert!(prompts["prompts"][0].get("template").is_none());
    }

    /// 校验 JSON-RPC 可以调用工具、读取资源和获取 prompt。
    #[test]
    fn jsonrpc_calls_reads_and_gets() {
        let mut registry = McpRegistry::new(AuthPolicy::default());
        registry.tools.push(McpTool::new("echo", "echo", "{}"));
        registry.permission_gate = registry
            .permission_gate
            .with_tool_rule("echo", McpPermissionMode::Allow);
        registry.resources.push(McpResource::new(
            "poemai://status",
            "status",
            "text/plain",
            "ready",
        ));
        registry
            .prompts
            .push(McpPrompt::new("review", "review", "请审查"));
        let handler = McpJsonRpcHandler::new(&registry);
        assert_eq!(
            handler
                .handle(
                    McpJsonRpcRequest {
                        id: "2".to_string(),
                        method: "tools/call".to_string(),
                        params_json: r#"{"name":"echo","input":{"value":"ok"}}"#.to_string(),
                    },
                    None,
                )
                .result_json.map(|text| serde_json::from_str::<serde_json::Value>(&text).unwrap()),
            Some(
                r#"{"content":[{"text":"mcp_tool_call name=echo input={\"name\":\"echo\",\"input\":{\"value\":\"ok\"}}","type":"text"}]}"#
                    .to_string()
            ).map(|text| serde_json::from_str::<serde_json::Value>(&text).unwrap())
        );
        assert_eq!(
            handler
                .handle(
                    McpJsonRpcRequest {
                        id: "3".to_string(),
                        method: "resources/read".to_string(),
                        params_json: r#"{"uri":"poemai://status"}"#.to_string(),
                    },
                    None,
                )
                .result_json.map(|text| serde_json::from_str::<serde_json::Value>(&text).unwrap()),
            Some(
                r#"{"contents":[{"mimeType":"text/plain","text":"ready","uri":"poemai://status"}]}"#
                    .to_string()
            ).map(|text| serde_json::from_str::<serde_json::Value>(&text).unwrap())
        );
        assert_eq!(
            handler
                .handle(
                    McpJsonRpcRequest {
                        id: "4".to_string(),
                        method: "prompts/get".to_string(),
                        params_json: r#"{"name":"review"}"#.to_string(),
                    },
                    None,
                )
                .result_json
                .map(|text| serde_json::from_str::<serde_json::Value>(&text).unwrap()),
            Some(
                r#"{"messages":[{"content":{"text":"请审查","type":"text"},"role":"user"}]}"#
                    .to_string()
            )
            .map(|text| serde_json::from_str::<serde_json::Value>(&text).unwrap())
        );
    }

    /// 校验 JSON-RPC 结果使用结构化 JSON 序列化处理特殊字符。
    ///
    /// 该用例覆盖旧手写拼接容易破坏的引号、反斜杠和换行，确保 MCP wire 输出始终是合法 JSON。
    #[test]
    fn jsonrpc_serializes_special_characters_with_serde() {
        let mut registry = McpRegistry::new(AuthPolicy::default());
        registry.resources.push(McpResource::new(
            "poemai://special",
            "special",
            "text/plain",
            "quote \" slash \\ newline\nok",
        ));
        registry.prompts.push(McpPrompt::new(
            "special",
            "special",
            "review \"C:\\repo\"\nnow",
        ));
        let handler = McpJsonRpcHandler::new(&registry);

        let resource = handler
            .handle(
                McpJsonRpcRequest {
                    id: "special-resource".to_string(),
                    method: "resources/read".to_string(),
                    params_json: r#"{"uri":"poemai://special"}"#.to_string(),
                },
                None,
            )
            .result_json
            .unwrap();
        let resource_json: serde_json::Value = serde_json::from_str(&resource).unwrap();
        assert_eq!(
            resource_json["contents"][0]["text"],
            "quote \" slash \\ newline\nok"
        );
        assert_eq!(resource_json["contents"][0]["uri"], "poemai://special");
        assert_eq!(resource_json["contents"][0]["mimeType"], "text/plain");

        let prompt = handler
            .handle(
                McpJsonRpcRequest {
                    id: "special-prompt".to_string(),
                    method: "prompts/get".to_string(),
                    params_json: r#"{"name":"special"}"#.to_string(),
                },
                None,
            )
            .result_json
            .unwrap();
        let prompt_json: serde_json::Value = serde_json::from_str(&prompt).unwrap();
        assert_eq!(
            prompt_json["messages"][0]["content"]["text"],
            "review \"C:\\repo\"\nnow"
        );
        assert_eq!(prompt_json["messages"][0]["role"], "user");
        assert_eq!(prompt_json["messages"][0]["content"]["type"], "text");
    }

    /// 校验 JSON-RPC params 必须是合法对象。
    ///
    /// 该用例避免旧手写字段提取误接受损坏 JSON 或非对象 params。
    #[test]
    fn jsonrpc_rejects_invalid_or_non_object_params() {
        let registry = McpRegistry::new(AuthPolicy::default());
        let handler = McpJsonRpcHandler::new(&registry);

        let invalid = handler.handle(
            McpJsonRpcRequest {
                id: "bad-json".to_string(),
                method: "resources/read".to_string(),
                params_json: r#"{"uri":"poemai://missing""#.to_string(),
            },
            None,
        );
        assert_eq!(invalid.id, "bad-json");
        assert!(invalid.result_json.is_none());
        let invalid_error = invalid.error.expect("invalid JSON must be rejected");
        assert!(!invalid_error.trim().is_empty());

        let non_object = handler.handle(
            McpJsonRpcRequest {
                id: "bad-shape".to_string(),
                method: "resources/read".to_string(),
                params_json: r#""poemai://missing""#.to_string(),
            },
            None,
        );
        assert_eq!(non_object.id, "bad-shape");
        assert!(non_object.result_json.is_none());
        let non_object_error = non_object
            .error
            .expect("non-object params must be rejected");
        assert!(!non_object_error.trim().is_empty());
        assert_ne!(invalid_error, non_object_error);
    }

    /// 校验 server-to-client elicitation request 会调用 handler 并返回 JSON-RPC response。
    #[test]
    fn jsonrpc_dispatches_elicitation_request_to_handler() {
        let seen_request_id = Arc::new(Mutex::new(String::new()));
        let seen_request_id_for_responder = seen_request_id.clone();
        let mut handler = McpElicitationHandler::new(
            FnElicitationResponder::new(move |request| {
                *seen_request_id_for_responder.lock().unwrap() = request.request_id.clone();
                Ok(ElicitationResult::accept(Some(json!({"answer":"ok"}))))
            }),
            NoopElicitationHookRuntime,
        );

        let dispatch = dispatch_server_to_client_elicitation(
            "server-a",
            McpJsonRpcMessage::Request(McpJsonRpcWireRequest::new(
                "req-1",
                "elicitation/create",
                Some(json!({
                    "message": "Need input",
                    "requestedSchema": {"type": "object"}
                })),
            )),
            &mut handler,
        )
        .unwrap();

        let McpServerToClientDispatch::Response(response) = dispatch else {
            panic!("expected JSON-RPC response");
        };
        assert_eq!(*seen_request_id.lock().unwrap(), "req-1");
        assert_eq!(response.id.as_stable_string(), "req-1");
        assert_eq!(
            response.result,
            Some(json!({"action":"accept","content":{"answer":"ok"}}))
        );
    }

    /// 校验 number request id 能按旧 TS extra.requestId 语义稳定透传。
    #[test]
    fn jsonrpc_dispatches_elicitation_number_request_id() {
        let seen_request_id = Arc::new(Mutex::new(String::new()));
        let seen_request_id_for_responder = seen_request_id.clone();
        let mut handler = McpElicitationHandler::new(
            FnElicitationResponder::new(move |_| {
                *seen_request_id_for_responder.lock().unwrap() = "called".to_string();
                Ok(ElicitationResult::decline())
            }),
            NoopElicitationHookRuntime,
        );

        let dispatch = dispatch_server_to_client_elicitation_json(
            "server-a",
            r#"{"jsonrpc":"2.0","id":7,"method":"elicitation/request","params":{"message":"Need input"}}"#,
            &mut handler,
        )
        .unwrap();

        let McpServerToClientDispatch::Response(response) = dispatch else {
            panic!("expected JSON-RPC response");
        };
        assert_eq!(*seen_request_id.lock().unwrap(), "called");
        assert_eq!(response.id.as_stable_string(), "7");
        assert_eq!(response.result, Some(json!({"action":"decline"})));
    }

    /// 校验 completion notification 会分发给 active URL elicitation registry。
    #[test]
    fn jsonrpc_dispatches_elicitation_completion_notification() {
        let completions = ElicitationCompletionRegistry::default();
        completions.mark_active("server-a", "elicit-1");
        let mut handler = McpElicitationHandler::with_completion_registry(
            FnElicitationResponder::new(|_| Ok(ElicitationResult::cancel())),
            NoopElicitationHookRuntime,
            completions.clone(),
        );

        let dispatch = dispatch_server_to_client_elicitation(
            "server-a",
            McpJsonRpcMessage::Notification(McpJsonRpcWireNotification::new(
                "notifications/elicitationComplete",
                Some(json!({"elicitationId":"elicit-1"})),
            )),
            &mut handler,
        )
        .unwrap();

        assert_eq!(dispatch, McpServerToClientDispatch::NotificationHandled);
        assert!(completions.is_completed("server-a", "elicit-1"));
    }

    /// 校验未知 server-to-client 消息不会被 elicitation 分发器误处理。
    #[test]
    fn jsonrpc_elicitation_dispatch_ignores_unknown_method() {
        let mut handler = McpElicitationHandler::new(
            FnElicitationResponder::new(|_| Ok(ElicitationResult::cancel())),
            NoopElicitationHookRuntime,
        );

        let dispatch = dispatch_server_to_client_elicitation(
            "server-a",
            McpJsonRpcMessage::Request(McpJsonRpcWireRequest::new(
                "req-1",
                "tools/list",
                Some(json!({})),
            )),
            &mut handler,
        )
        .unwrap();

        assert_eq!(dispatch, McpServerToClientDispatch::Unhandled);
    }

    /// 校验 ElicitationParams helper 保持 URL wire 字段。
    #[test]
    fn jsonrpc_elicitation_params_url_helper_matches_wire_shape() {
        let params = ElicitationParams::url(
            "Open browser",
            "https://example.test/auth",
            Some("elicit-1".to_string()),
        );
        assert_eq!(
            serde_json::to_value(params).unwrap(),
            json!({
                "message": "Open browser",
                "mode": "url",
                "url": "https://example.test/auth",
                "elicitationId": "elicit-1"
            })
        );
        assert_eq!(
            ElicitationAction::Cancel,
            ElicitationResult::cancel().action
        );
    }
}
