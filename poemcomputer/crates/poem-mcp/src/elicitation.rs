use crate::{
    McpError, McpJsonRpcMessage, McpServerToClientDispatch, dispatch_server_to_client_elicitation,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

/// MCP elicitation 模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ElicitationMode {
    /// 表单输入模式。
    Form,
    /// URL 打开后等待服务端确认的模式。
    Url,
}

impl Default for ElicitationMode {
    /// 默认使用表单模式，匹配旧 TS `params.mode === 'url' ? 'url' : 'form'`。
    fn default() -> Self {
        Self::Form
    }
}

/// MCP elicitation 响应动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ElicitationAction {
    /// 用户接受并提供内容。
    Accept,
    /// 用户拒绝请求。
    Decline,
    /// 请求被用户或上游取消。
    Cancel,
}

/// MCP elicitation 请求参数。
///
/// 字段保持 MCP/旧 TS 的 wire shape：`mode` 缺省时按 form 处理；
/// `requested_schema`、`url` 和 `elicitation_id` 只在对应模式或服务端提供时存在。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElicitationParams {
    /// 展示给用户的主消息。
    pub message: String,
    /// 请求模式。
    #[serde(default)]
    pub mode: ElicitationMode,
    /// 表单模式的 JSON schema。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_schema: Option<Value>,
    /// URL 模式需要打开的地址。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// URL completion notification 用于匹配活动请求的 ID。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elicitation_id: Option<String>,
}

impl ElicitationParams {
    /// 创建表单 elicitation 参数。
    ///
    /// `message` 是用户可见提示；`requested_schema` 是可选表单 schema。
    pub fn form(message: impl Into<String>, requested_schema: Option<Value>) -> Self {
        Self {
            message: message.into(),
            mode: ElicitationMode::Form,
            requested_schema,
            url: None,
            elicitation_id: None,
        }
    }

    /// 创建 URL elicitation 参数。
    ///
    /// `message` 是提示文案；`url` 是打开地址；`elicitation_id` 用于服务端完成通知匹配。
    pub fn url(
        message: impl Into<String>,
        url: impl Into<String>,
        elicitation_id: Option<String>,
    ) -> Self {
        Self {
            message: message.into(),
            mode: ElicitationMode::Url,
            requested_schema: None,
            url: Some(url.into()),
            elicitation_id,
        }
    }
}

/// MCP elicitation 请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElicitationRequest {
    /// MCP 服务端名称。
    pub server_name: String,
    /// JSON-RPC 请求 ID；旧 TS 允许 string 或 number，这里统一保存为字符串。
    pub request_id: String,
    /// 请求参数。
    pub params: ElicitationParams,
}

impl ElicitationRequest {
    /// 创建 elicitation 请求。
    ///
    /// `server_name` 是 MCP 服务端名称；`request_id` 是 JSON-RPC 请求 ID；`params` 是请求参数。
    pub fn new(
        server_name: impl Into<String>,
        request_id: impl Into<String>,
        params: ElicitationParams,
    ) -> Self {
        Self {
            server_name: server_name.into(),
            request_id: request_id.into(),
            params,
        }
    }
}

/// MCP elicitation 响应。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElicitationResult {
    /// 响应动作。
    pub action: ElicitationAction,
    /// 用户提交或 hook 覆写的内容。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Value>,
}

impl ElicitationResult {
    /// 创建接受响应。
    ///
    /// `content` 是可选表单内容。
    pub fn accept(content: Option<Value>) -> Self {
        Self {
            action: ElicitationAction::Accept,
            content,
        }
    }

    /// 创建拒绝响应。
    pub fn decline() -> Self {
        Self {
            action: ElicitationAction::Decline,
            content: None,
        }
    }

    /// 创建取消响应。
    pub fn cancel() -> Self {
        Self {
            action: ElicitationAction::Cancel,
            content: None,
        }
    }
}

/// 前置 elicitation hook 决策。
#[derive(Debug, Clone, PartialEq)]
pub enum ElicitationHookDecision {
    /// 继续展示 UI。
    Continue,
    /// hook 直接提供响应，跳过 UI。
    Respond(ElicitationResult),
    /// hook 阻塞请求，按旧 TS 语义返回 decline。
    Decline,
}

/// 结果 elicitation hook 决策。
#[derive(Debug, Clone, PartialEq)]
pub enum ElicitationResultHookDecision {
    /// 保留原始 UI 响应。
    Continue,
    /// 覆写响应动作或内容。
    Override(ElicitationResult),
    /// 阻塞响应，按旧 TS 语义返回 decline。
    Decline,
}

/// MCP elicitation hook 运行时。
pub trait McpElicitationHookRuntime {
    /// 执行 UI 展示前的 elicitation hook。
    ///
    /// `request` 是完整 MCP 请求；返回值决定是否跳过 UI 或拒绝请求。
    fn before_elicitation(
        &mut self,
        request: &ElicitationRequest,
    ) -> Result<ElicitationHookDecision, McpError>;

    /// 执行用户响应后的 ElicitationResult hook。
    ///
    /// `request` 是原始请求；`result` 是 UI 或前置 hook 产生的响应。
    fn after_elicitation(
        &mut self,
        request: &ElicitationRequest,
        result: &ElicitationResult,
    ) -> Result<ElicitationResultHookDecision, McpError>;

    /// 接收 completion notification，用于旧 TS 的 `elicitation_complete` 通知 hook。
    ///
    /// 默认实现不做处理；真实运行时可在这里发通知或写日志。
    fn on_completion_notification(
        &mut self,
        _server_name: &str,
        _elicitation_id: &str,
    ) -> Result<(), McpError> {
        Ok(())
    }

    /// 接收最终响应通知，用于旧 TS 的 `elicitation_response` notification hook。
    ///
    /// 默认实现不做处理。
    fn on_response_notification(
        &mut self,
        _request: &ElicitationRequest,
        _result: &ElicitationResult,
    ) -> Result<(), McpError> {
        Ok(())
    }
}

/// 空 elicitation hook 运行时。
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopElicitationHookRuntime;

impl McpElicitationHookRuntime for NoopElicitationHookRuntime {
    /// 默认不拦截 UI。
    fn before_elicitation(
        &mut self,
        _request: &ElicitationRequest,
    ) -> Result<ElicitationHookDecision, McpError> {
        Ok(ElicitationHookDecision::Continue)
    }

    /// 默认保留用户响应。
    fn after_elicitation(
        &mut self,
        _request: &ElicitationRequest,
        _result: &ElicitationResult,
    ) -> Result<ElicitationResultHookDecision, McpError> {
        Ok(ElicitationResultHookDecision::Continue)
    }
}

/// MCP elicitation UI 响应器。
pub trait McpElicitationResponder {
    /// 向用户发起 elicitation 并等待响应。
    ///
    /// `request` 是完整 MCP 请求；返回值是用户动作和内容。
    fn respond(&mut self, request: &ElicitationRequest) -> Result<ElicitationResult, McpError>;
}

impl<T> McpElicitationResponder for &mut T
where
    T: McpElicitationResponder + ?Sized,
{
    fn respond(&mut self, request: &ElicitationRequest) -> Result<ElicitationResult, McpError> {
        (**self).respond(request)
    }
}

impl<T> McpElicitationHookRuntime for &mut T
where
    T: McpElicitationHookRuntime + ?Sized,
{
    fn before_elicitation(
        &mut self,
        request: &ElicitationRequest,
    ) -> Result<ElicitationHookDecision, McpError> {
        (**self).before_elicitation(request)
    }

    fn after_elicitation(
        &mut self,
        request: &ElicitationRequest,
        result: &ElicitationResult,
    ) -> Result<ElicitationResultHookDecision, McpError> {
        (**self).after_elicitation(request, result)
    }

    fn on_completion_notification(
        &mut self,
        server_name: &str,
        elicitation_id: &str,
    ) -> Result<(), McpError> {
        (**self).on_completion_notification(server_name, elicitation_id)
    }

    fn on_response_notification(
        &mut self,
        request: &ElicitationRequest,
        result: &ElicitationResult,
    ) -> Result<(), McpError> {
        (**self).on_response_notification(request, result)
    }
}

/// Thread-safe elicitation dispatcher shared by frontend contexts and MCP providers.
pub trait McpElicitationRuntime: Send + Sync {
    /// Dispatch one server-authored JSON-RPC message through the configured UI and hooks.
    fn dispatch(
        &self,
        server_name: &str,
        message: McpJsonRpcMessage,
    ) -> Result<McpServerToClientDispatch, McpError>;
}

/// Shared runtime that serializes access to a frontend responder and its hook state.
#[derive(Clone)]
pub struct SharedMcpElicitationRuntime {
    responder: Arc<Mutex<Box<dyn McpElicitationResponder + Send>>>,
    hook_runtime: Arc<Mutex<Box<dyn McpElicitationHookRuntime + Send>>>,
    completions: ElicitationCompletionRegistry,
}

impl std::fmt::Debug for SharedMcpElicitationRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SharedMcpElicitationRuntime")
            .finish_non_exhaustive()
    }
}

impl SharedMcpElicitationRuntime {
    /// Build a runtime from the frontend's blocking responder and notification hook.
    pub fn new<R, H>(responder: R, hook_runtime: H) -> Self
    where
        R: McpElicitationResponder + Send + 'static,
        H: McpElicitationHookRuntime + Send + 'static,
    {
        Self {
            responder: Arc::new(Mutex::new(Box::new(responder))),
            hook_runtime: Arc::new(Mutex::new(Box::new(hook_runtime))),
            completions: ElicitationCompletionRegistry::default(),
        }
    }
}

impl McpElicitationRuntime for SharedMcpElicitationRuntime {
    fn dispatch(
        &self,
        server_name: &str,
        message: McpJsonRpcMessage,
    ) -> Result<McpServerToClientDispatch, McpError> {
        let mut responder = self.responder.lock().map_err(|_| McpError::InvalidInput {
            reason: "MCP elicitation responder lock poisoned".to_string(),
        })?;
        let mut hook_runtime = self
            .hook_runtime
            .lock()
            .map_err(|_| McpError::InvalidInput {
                reason: "MCP elicitation hook lock poisoned".to_string(),
            })?;
        let mut handler = McpElicitationHandler::with_completion_registry(
            &mut **responder,
            &mut **hook_runtime,
            self.completions.clone(),
        );
        dispatch_server_to_client_elicitation(server_name, message, &mut handler)
    }
}

/// 函数式 elicitation 响应器。
pub struct FnElicitationResponder<F>
where
    F: FnMut(&ElicitationRequest) -> Result<ElicitationResult, McpError>,
{
    /// 实际响应函数。
    respond_fn: F,
}

impl<F> FnElicitationResponder<F>
where
    F: FnMut(&ElicitationRequest) -> Result<ElicitationResult, McpError>,
{
    /// 创建函数式响应器。
    pub fn new(respond_fn: F) -> Self {
        Self { respond_fn }
    }
}

impl<F> McpElicitationResponder for FnElicitationResponder<F>
where
    F: FnMut(&ElicitationRequest) -> Result<ElicitationResult, McpError>,
{
    /// 调用内部函数响应请求。
    fn respond(&mut self, request: &ElicitationRequest) -> Result<ElicitationResult, McpError> {
        (self.respond_fn)(request)
    }
}

/// URL elicitation completion 状态。
#[derive(Debug, Default, Clone)]
pub struct ElicitationCompletionRegistry {
    /// 共享的活动请求与已完成请求集合。
    state: Arc<Mutex<ElicitationCompletionState>>,
}

/// URL elicitation completion 内部状态。
#[derive(Debug, Default)]
struct ElicitationCompletionState {
    /// 当前等待 completion 的 `(server, elicitation_id)`。
    active: HashSet<String>,
    /// 已收到 completion notification 的 `(server, elicitation_id)`。
    completed: HashSet<String>,
}

impl ElicitationCompletionRegistry {
    /// 记录 URL elicitation 进入等待状态。
    pub fn mark_active(&self, server_name: &str, elicitation_id: &str) {
        if let Ok(mut state) = self.state.lock() {
            state
                .active
                .insert(completion_key(server_name, elicitation_id));
        }
    }

    /// 清除 URL elicitation 等待状态。
    pub fn clear_active(&self, server_name: &str, elicitation_id: &str) {
        if let Ok(mut state) = self.state.lock() {
            state
                .active
                .remove(&completion_key(server_name, elicitation_id));
        }
    }

    /// 标记 completion notification。
    ///
    /// 返回值表示该通知是否命中了活动请求。
    pub fn complete(&self, server_name: &str, elicitation_id: &str) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let key = completion_key(server_name, elicitation_id);
        let found = state.active.contains(&key);
        if found {
            state.completed.insert(key);
        }
        found
    }

    /// 判断某个 URL elicitation 是否已完成。
    pub fn is_completed(&self, server_name: &str, elicitation_id: &str) -> bool {
        self.state
            .lock()
            .map(|state| {
                state
                    .completed
                    .contains(&completion_key(server_name, elicitation_id))
            })
            .unwrap_or(false)
    }
}

/// MCP elicitation 处理器。
pub struct McpElicitationHandler<R, H> {
    /// UI 响应器。
    responder: R,
    /// hook 运行时。
    hook_runtime: H,
    /// URL completion 状态。
    completions: ElicitationCompletionRegistry,
}

impl<R, H> McpElicitationHandler<R, H>
where
    R: McpElicitationResponder,
    H: McpElicitationHookRuntime,
{
    /// 创建 elicitation 处理器。
    ///
    /// `responder` 负责 UI；`hook_runtime` 负责前置、结果和通知 hook。
    pub fn new(responder: R, hook_runtime: H) -> Self {
        Self {
            responder,
            hook_runtime,
            completions: ElicitationCompletionRegistry::default(),
        }
    }

    /// 使用已有 completion registry 创建处理器。
    ///
    /// 该构造用于 transport 分发线程和 UI 线程共享 completion 状态。
    pub fn with_completion_registry(
        responder: R,
        hook_runtime: H,
        completions: ElicitationCompletionRegistry,
    ) -> Self {
        Self {
            responder,
            hook_runtime,
            completions,
        }
    }

    /// 返回 completion registry。
    pub fn completion_registry(&self) -> ElicitationCompletionRegistry {
        self.completions.clone()
    }

    /// 处理一次 MCP elicitation 请求。
    ///
    /// 流程对齐旧 TS：前置 hook 可直接响应或 decline；否则进入 UI；
    /// UI 响应后执行结果 hook；最终发送响应通知。
    pub fn handle_request(
        &mut self,
        request: ElicitationRequest,
    ) -> Result<ElicitationResult, McpError> {
        let result = match self.hook_runtime.before_elicitation(&request)? {
            ElicitationHookDecision::Continue => {
                self.mark_url_active(&request);
                let ui_result = self.responder.respond(&request);
                let ui_result = ui_result?;
                self.clear_url_active_after_response(&request, &ui_result);
                ui_result
            }
            ElicitationHookDecision::Respond(result) => result,
            ElicitationHookDecision::Decline => ElicitationResult::decline(),
        };

        let final_result = match self.hook_runtime.after_elicitation(&request, &result)? {
            ElicitationResultHookDecision::Continue => result,
            ElicitationResultHookDecision::Override(result) => result,
            ElicitationResultHookDecision::Decline => ElicitationResult::decline(),
        };
        self.hook_runtime
            .on_response_notification(&request, &final_result)?;
        Ok(final_result)
    }

    /// 处理 URL elicitation completion notification。
    ///
    /// 返回值表示该通知是否匹配当前活动请求；无论是否匹配，都保留旧 TS 的通知 hook 入口。
    pub fn handle_completion_notification(
        &mut self,
        server_name: &str,
        elicitation_id: &str,
    ) -> Result<bool, McpError> {
        let found = self.completions.complete(server_name, elicitation_id);
        if found {
            self.hook_runtime
                .on_completion_notification(server_name, elicitation_id)?;
            self.completions.clear_active(server_name, elicitation_id);
        }
        Ok(found)
    }

    /// 标记 URL 请求为活动状态。
    fn mark_url_active(&self, request: &ElicitationRequest) {
        if request.params.mode == ElicitationMode::Url
            && let Some(elicitation_id) = &request.params.elicitation_id
        {
            self.completions
                .mark_active(&request.server_name, elicitation_id);
        }
    }

    /// 清理 URL 请求活动状态。
    fn clear_url_active(&self, request: &ElicitationRequest) {
        if request.params.mode == ElicitationMode::Url
            && let Some(elicitation_id) = &request.params.elicitation_id
        {
            self.completions
                .clear_active(&request.server_name, elicitation_id);
        }
    }

    /// 根据用户响应决定是否清理 URL completion 活动状态。
    ///
    /// 旧 TS 中 URL accept 会先 resolve MCP 响应，但 UI 继续等待 completion notification。
    /// 因此 URL accept 不能在这里清理 active；decline/cancel 则没有 waiting 阶段，应立即清理。
    fn clear_url_active_after_response(
        &self,
        request: &ElicitationRequest,
        result: &ElicitationResult,
    ) {
        if request.params.mode != ElicitationMode::Url || result.action == ElicitationAction::Accept
        {
            return;
        }
        self.clear_url_active(request);
    }
}

/// 创建 completion key。
fn completion_key(server_name: &str, elicitation_id: &str) -> String {
    format!("{server_name}\u{1f}{elicitation_id}")
}

#[cfg(test)]
mod tests {
    use super::{
        ElicitationAction, ElicitationCompletionRegistry, ElicitationHookDecision, ElicitationMode,
        ElicitationParams, ElicitationRequest, ElicitationResult, ElicitationResultHookDecision,
        FnElicitationResponder, McpElicitationHandler, McpElicitationHookRuntime,
    };
    use crate::McpError;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    /// 测试用 hook 运行时。
    #[derive(Default)]
    struct TestHooks {
        /// 前置 hook 决策。
        before: Option<ElicitationHookDecision>,
        /// 结果 hook 决策。
        after: Option<ElicitationResultHookDecision>,
        /// 收到的响应通知。
        responses: Arc<Mutex<Vec<ElicitationAction>>>,
        /// 收到的 completion 通知。
        completions: Arc<Mutex<Vec<String>>>,
    }

    impl McpElicitationHookRuntime for TestHooks {
        /// 返回配置好的前置决策。
        fn before_elicitation(
            &mut self,
            _request: &ElicitationRequest,
        ) -> Result<ElicitationHookDecision, McpError> {
            Ok(self
                .before
                .clone()
                .unwrap_or(ElicitationHookDecision::Continue))
        }

        /// 返回配置好的结果决策。
        fn after_elicitation(
            &mut self,
            _request: &ElicitationRequest,
            _result: &ElicitationResult,
        ) -> Result<ElicitationResultHookDecision, McpError> {
            Ok(self
                .after
                .clone()
                .unwrap_or(ElicitationResultHookDecision::Continue))
        }

        /// 记录响应通知。
        fn on_response_notification(
            &mut self,
            _request: &ElicitationRequest,
            result: &ElicitationResult,
        ) -> Result<(), McpError> {
            self.responses.lock().unwrap().push(result.action);
            Ok(())
        }

        /// 记录 completion 通知。
        fn on_completion_notification(
            &mut self,
            server_name: &str,
            elicitation_id: &str,
        ) -> Result<(), McpError> {
            self.completions
                .lock()
                .unwrap()
                .push(format!("{server_name}:{elicitation_id}"));
            Ok(())
        }
    }

    /// 校验 wire JSON action/content 和 mode 默认值兼容旧 TS/MCP。
    #[test]
    fn elicitation_params_and_result_serialize_like_mcp() {
        let params: ElicitationParams =
            serde_json::from_str(r#"{"message":"Need input","requestedSchema":{"type":"object"}}"#)
                .unwrap();
        assert_eq!(params.mode, ElicitationMode::Form);
        assert_eq!(params.message, "Need input");
        assert_eq!(params.requested_schema.unwrap()["type"], "object");

        let result = ElicitationResult::accept(Some(json!({"name":"Poem"})));
        assert_eq!(
            serde_json::to_string(&result).unwrap(),
            r#"{"action":"accept","content":{"name":"Poem"}}"#
        );
    }

    /// 校验前置 hook 直接响应时不会进入 UI。
    #[test]
    fn elicitation_before_hook_can_respond_without_ui() {
        let called = Arc::new(Mutex::new(false));
        let called_for_responder = called.clone();
        let hooks = TestHooks {
            before: Some(ElicitationHookDecision::Respond(ElicitationResult::accept(
                Some(json!({"from":"hook"})),
            ))),
            ..TestHooks::default()
        };
        let mut handler = McpElicitationHandler::new(
            FnElicitationResponder::new(move |_| {
                *called_for_responder.lock().unwrap() = true;
                Ok(ElicitationResult::cancel())
            }),
            hooks,
        );

        let result = handler
            .handle_request(ElicitationRequest::new(
                "server",
                "1",
                ElicitationParams::form("Need input", None),
            ))
            .unwrap();

        assert_eq!(result.content, Some(json!({"from":"hook"})));
        assert!(!*called.lock().unwrap());
    }

    /// 校验前置 hook 阻塞时按旧 TS 语义返回 decline。
    #[test]
    fn elicitation_before_hook_block_maps_to_decline() {
        let hooks = TestHooks {
            before: Some(ElicitationHookDecision::Decline),
            ..TestHooks::default()
        };
        let mut handler = McpElicitationHandler::new(
            FnElicitationResponder::new(|_| Ok(ElicitationResult::accept(None))),
            hooks,
        );

        let result = handler
            .handle_request(ElicitationRequest::new(
                "server",
                "1",
                ElicitationParams::form("Need input", None),
            ))
            .unwrap();

        assert_eq!(result.action, ElicitationAction::Decline);
    }

    /// 校验结果 hook 可以覆写 UI 响应并触发响应通知。
    #[test]
    fn elicitation_result_hook_can_override_response() {
        let responses = Arc::new(Mutex::new(Vec::new()));
        let hooks = TestHooks {
            after: Some(ElicitationResultHookDecision::Override(
                ElicitationResult::accept(Some(json!({"rewritten":true}))),
            )),
            responses: responses.clone(),
            ..TestHooks::default()
        };
        let mut handler = McpElicitationHandler::new(
            FnElicitationResponder::new(|_| {
                Ok(ElicitationResult::accept(Some(json!({"raw":true}))))
            }),
            hooks,
        );

        let result = handler
            .handle_request(ElicitationRequest::new(
                "server",
                "1",
                ElicitationParams::form("Need input", None),
            ))
            .unwrap();

        assert_eq!(result.content, Some(json!({"rewritten":true})));
        assert_eq!(
            responses.lock().unwrap().as_slice(),
            &[ElicitationAction::Accept]
        );
    }

    /// 校验 URL completion notification 只命中活动 URL elicitation。
    #[test]
    fn elicitation_completion_notification_matches_active_url_request() {
        let completions = ElicitationCompletionRegistry::default();
        completions.mark_active("server", "elicit-1");
        assert!(completions.complete("server", "elicit-1"));
        assert!(completions.is_completed("server", "elicit-1"));
        assert!(!completions.complete("server", "missing"));
    }

    /// 校验 handler 对 completion notification 执行 hook。
    #[test]
    fn elicitation_handler_runs_completion_notification_hook_for_active_url() {
        let completions = ElicitationCompletionRegistry::default();
        completions.mark_active("server", "elicit-1");
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let hooks = TestHooks {
            completions: recorded.clone(),
            ..TestHooks::default()
        };
        let mut handler = McpElicitationHandler::with_completion_registry(
            FnElicitationResponder::new(|_| Ok(ElicitationResult::cancel())),
            hooks,
            completions,
        );

        assert!(
            handler
                .handle_completion_notification("server", "elicit-1")
                .unwrap()
        );
        assert_eq!(recorded.lock().unwrap().as_slice(), &["server:elicit-1"]);
    }

    /// 校验 URL accept 后保持 completion active，直到服务端 notification 到达。
    #[test]
    fn elicitation_url_accept_keeps_completion_active_until_notification() {
        let completions = ElicitationCompletionRegistry::default();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let hooks = TestHooks {
            completions: recorded.clone(),
            ..TestHooks::default()
        };
        let mut handler = McpElicitationHandler::with_completion_registry(
            FnElicitationResponder::new(|_| Ok(ElicitationResult::accept(None))),
            hooks,
            completions.clone(),
        );

        let result = handler
            .handle_request(ElicitationRequest::new(
                "server",
                "url-request",
                ElicitationParams::url(
                    "Authorize",
                    "https://example.test/auth",
                    Some("elicit-url".to_string()),
                ),
            ))
            .unwrap();

        assert_eq!(result.action, ElicitationAction::Accept);
        assert!(
            handler
                .handle_completion_notification("server", "elicit-url")
                .unwrap()
        );
        assert_eq!(recorded.lock().unwrap().as_slice(), &["server:elicit-url"]);
        assert!(
            !handler
                .handle_completion_notification("server", "elicit-url")
                .unwrap()
        );
    }
}
