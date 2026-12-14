use crate::error::GuiError;
use parking_lot::Mutex;
use poem_i18n::t_with_params;
use poem_tools::ToolError;
use poem_tools::additional_tools::{
    AskUserQuestionRequest, AskUserQuestionRuntime, AskUserQuestionRuntimeOutput,
};
use serde::Deserialize;
use std::collections::BTreeMap;
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;

struct PendingQuestion {
    response_tx: oneshot::Sender<AskUserQuestionRuntimeOutput>,
    /// 弹窗内容,手机晚进入时据此补发。
    payload: serde_json::Value,
}

/// 此刻还在等待回答的提问(requestId, 内容)。
pub fn pending_payloads() -> Vec<(String, serde_json::Value)> {
    PENDING_QUESTIONS
        .lock()
        .iter()
        .map(|(id, q)| (id.clone(), q.payload.clone()))
        .collect()
}

static PENDING_QUESTIONS: once_cell::sync::Lazy<Mutex<BTreeMap<String, PendingQuestion>>> =
    once_cell::sync::Lazy::new(|| Mutex::new(BTreeMap::new()));

#[derive(Debug, Clone)]
pub struct GuiAskUserQuestionRuntime {
    app_handle: AppHandle,
    session_id: String,
    timeout: std::time::Duration,
}

impl GuiAskUserQuestionRuntime {
    pub fn new(app_handle: AppHandle, session_id: String) -> Self {
        Self {
            app_handle,
            session_id,
            timeout: std::time::Duration::from_secs(600),
        }
    }

    fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

impl AskUserQuestionRuntime for GuiAskUserQuestionRuntime {
    fn ask_user_question(
        &self,
        request: &AskUserQuestionRequest,
    ) -> Result<AskUserQuestionRuntimeOutput, ToolError> {
        let request_id = uuid::Uuid::new_v4().to_string();
        let (response_tx, mut response_rx) = oneshot::channel();
        let payload = serde_json::json!({
            "requestId": request_id,
            "sessionId": self.session_id,
            "questions": request.questions,
            "metadataSource": request.metadata_source,
        });
        PENDING_QUESTIONS.lock().insert(
            request_id.clone(),
            PendingQuestion {
                response_tx,
                payload: payload.clone(),
            },
        );

        // 手机也要看到这个问题（没连手机时什么都不做）。
        crate::mobile_relay::publish_question(&request_id, &payload);
        // 超时、取消、被动关闭、提前返回等所有出口都要把手机上的卡片撤掉。
        struct ClearOnExit(String);
        impl Drop for ClearOnExit {
            fn drop(&mut self) {
                crate::mobile_relay::clear_question(&self.0);
            }
        }
        let _clear = ClearOnExit(request_id.clone());
        if let Err(error) = self.app_handle.emit("ask-user-question", payload) {
            PENDING_QUESTIONS.lock().remove(&request_id);
            return Err(ToolError::InvalidInput {
                reason: t_with_params(
                    "gui.cannotDisplayAskUserQuestionInterface",
                    &[("error", &error.to_string())],
                ),
            });
        }

        let deadline = std::time::Instant::now() + self.timeout;
        loop {
            match response_rx.try_recv() {
                Ok(output) => return Ok(output),
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    PENDING_QUESTIONS.lock().remove(&request_id);
                    return Err(ToolError::InvalidInput {
                        reason: t_with_params("gui.askUserQuestionCancelled", &[]),
                    });
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                    if std::time::Instant::now() >= deadline {
                        PENDING_QUESTIONS.lock().remove(&request_id);
                        return Err(ToolError::InvalidInput {
                            reason: t_with_params("gui.askUserQuestionTimedOut", &[]),
                        });
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
    }
}

/// Why a non-timing question ended.
pub enum QuestionOutcome {
    /// The user picked this option label.
    Answered(String),
    /// The caller's `should_stop` returned true (for example the thing being asked about resolved).
    Withdrawn,
    /// The dialog was dismissed without an answer.
    Dismissed,
}

/// Shows a one-question dialog and waits for the user **without a time limit**, as long as
/// `should_stop` stays false. When `should_stop` turns true the dialog is withdrawn from the screen
/// (and from a connected phone). Same dialog and answer path as `ask_user_question`.
pub fn ask_until_answered_or_withdrawn(
    app_handle: &AppHandle,
    session_id: &str,
    header: &str,
    question: &str,
    options: &[(&str, &str)],
    should_stop: impl Fn() -> bool,
) -> QuestionOutcome {
    let request_id = uuid::Uuid::new_v4().to_string();
    let (response_tx, mut response_rx) = oneshot::channel();
    let question_json = serde_json::json!({
        "header": header,
        "question": question,
        "multiSelect": false,
        "options": options
            .iter()
            .map(|(label, description)| serde_json::json!({"label": label, "description": description}))
            .collect::<Vec<_>>(),
    });
    let payload = serde_json::json!({
        "requestId": request_id,
        "sessionId": session_id,
        "questions": [question_json],
        "metadataSource": header,
    });
    PENDING_QUESTIONS.lock().insert(
        request_id.clone(),
        PendingQuestion {
            response_tx,
            payload: payload.clone(),
        },
    );
    crate::mobile_relay::publish_question(&request_id, &payload);
    struct ClearOnExit(String);
    impl Drop for ClearOnExit {
        fn drop(&mut self) {
            PENDING_QUESTIONS.lock().remove(&self.0);
            crate::mobile_relay::clear_question(&self.0);
        }
    }
    let _clear = ClearOnExit(request_id.clone());
    if app_handle.emit("ask-user-question", payload).is_err() {
        return QuestionOutcome::Dismissed;
    }
    loop {
        match response_rx.try_recv() {
            Ok(output) => {
                let answer = output
                    .answers
                    .get(question)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                return QuestionOutcome::Answered(answer);
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                return QuestionOutcome::Dismissed;
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                if should_stop() {
                    // Tell the frontend to drop the dialog (it listens for cancellations by id).
                    let _ = app_handle.emit(
                        "ask-user-question-withdrawn",
                        serde_json::json!({"requestId": request_id}),
                    );
                    return QuestionOutcome::Withdrawn;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
}

/// Adapts MCP's boolean untrusted-app prompt to the GUI's existing user question dialog.
/// Unsupported schemas fail closed instead of being reduced to a misleading yes/no prompt.
#[derive(Debug, Clone)]
pub struct GuiMcpElicitationResponder {
    questions: GuiAskUserQuestionRuntime,
}

fn supports_computer_use_approval(schema: &serde_json::Value) -> bool {
    schema.get("type").and_then(serde_json::Value::as_str) == Some("object")
        && schema
            .pointer("/properties/allow/type")
            .and_then(serde_json::Value::as_str)
            == Some("boolean")
        && schema
            .get("required")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|required| required.iter().any(|item| item.as_str() == Some("allow")))
        && schema
            .get("properties")
            .and_then(serde_json::Value::as_object)
            .is_some_and(|properties| properties.len() == 1 && properties.contains_key("allow"))
}

fn approval_result(answer: Option<&str>) -> poem_mcp::ElicitationResult {
    if answer == Some("Allow / 允许") {
        poem_mcp::ElicitationResult::accept(Some(serde_json::json!({"allow": true})))
    } else {
        poem_mcp::ElicitationResult::decline()
    }
}

static APP_HANDLE: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();

/// 记录应用句柄，供不在某个查询内的 MCP 连接（插件管理里的“连接并启用”）也能用应用内弹窗。
pub fn register_app_handle(app_handle: AppHandle) {
    let _ = APP_HANDLE.set(app_handle);
    if let Some(runtime) = app_elicitation_runtime() {
        poem_gui_core::query::set_default_mcp_elicitation_runtime(runtime);
    }
}

/// 应用内审批弹窗的 elicitation runtime；应用句柄尚未注册时返回 None。
pub fn app_elicitation_runtime() -> Option<poem_mcp::SharedMcpElicitationRuntime> {
    let handle = APP_HANDLE.get()?.clone();
    Some(poem_mcp::SharedMcpElicitationRuntime::new(
        GuiMcpElicitationResponder::new(handle, String::new()),
        poem_mcp::NoopElicitationHookRuntime,
    ))
}

impl GuiMcpElicitationResponder {
    pub fn new(app_handle: AppHandle, session_id: String) -> Self {
        Self {
            questions: GuiAskUserQuestionRuntime::new(app_handle, session_id)
                .with_timeout(std::time::Duration::from_secs(110)),
        }
    }
}

impl poem_mcp::McpElicitationResponder for GuiMcpElicitationResponder {
    fn respond(
        &mut self,
        request: &poem_mcp::ElicitationRequest,
    ) -> Result<poem_mcp::ElicitationResult, poem_mcp::McpError> {
        let schema = request.params.requested_schema.as_ref();
        if !schema.is_some_and(supports_computer_use_approval) {
            return Err(poem_mcp::McpError::InvalidInput {
                reason:
                    "GUI elicitation only supports the Computer Use allow:boolean approval form"
                        .into(),
            });
        }

        let question = serde_json::json!({
            "header": request.server_name,
            "question": request.params.message,
            "multiSelect": false,
            "options": [
                {"label": "Allow / 允许", "description": "Approve this exact launch request for this session / 仅本次会话允许此启动请求。"},
                {"label": "Deny / 拒绝", "description": "Keep the application blocked / 阻止启动此应用。"}
            ]
        });
        let answer = self
            .questions
            .ask_user_question(&AskUserQuestionRequest {
                questions: vec![question.clone()],
                metadata_source: Some(request.server_name.clone()),
            })
            .map_err(|error| poem_mcp::McpError::InvalidInput {
                reason: error.to_string(),
            })?;
        let answer = answer
            .answers
            .get(question["question"].as_str().unwrap_or_default())
            .and_then(serde_json::Value::as_str);
        Ok(approval_result(answer))
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitUserQuestionRequest {
    request_id: String,
    answers: serde_json::Map<String, serde_json::Value>,
    annotations: Option<serde_json::Map<String, serde_json::Value>>,
}

#[tauri::command]
pub fn submit_user_question(request: SubmitUserQuestionRequest) -> Result<(), GuiError> {
    crate::mobile_relay::clear_question(&request.request_id);
    let pending = PENDING_QUESTIONS
        .lock()
        .remove(&request.request_id)
        .ok_or_else(|| {
            GuiError::coded(
                "gui.ask_user_question.not_found",
                "gui.ask_user_question.notFound",
                "request not found or expired",
            )
        })?;
    pending
        .response_tx
        .send(AskUserQuestionRuntimeOutput {
            answers: request.answers,
            annotations: request.annotations,
        })
        .map_err(|_| {
            GuiError::coded(
                "gui.ask_user_question.finished",
                "gui.ask_user_question.finished",
                "request has already finished",
            )
        })
}

#[tauri::command]
pub fn cancel_user_question(request_id: String) -> Result<(), GuiError> {
    crate::mobile_relay::clear_question(&request_id);
    PENDING_QUESTIONS
        .lock()
        .remove(&request_id)
        .map(|_| ())
        .ok_or_else(|| {
            GuiError::coded(
                "gui.ask_user_question.not_found",
                "gui.ask_user_question.notFound",
                "request not found or expired",
            )
        })
}

#[cfg(test)]
mod mcp_elicitation_tests {
    use super::{approval_result, supports_computer_use_approval};
    use serde_json::json;

    #[test]
    fn computer_use_schema_is_narrow_and_explicit() {
        assert!(supports_computer_use_approval(&json!({
            "type":"object",
            "properties":{"allow":{"type":"boolean"}},
            "required":["allow"]
        })));
        assert!(!supports_computer_use_approval(&json!({
            "type":"object",
            "properties":{"allow":{"type":"boolean"},"extra":{"type":"string"}},
            "required":["allow"]
        })));
        assert!(!supports_computer_use_approval(&json!({
            "type":"object",
            "properties":{"allow":{"type":"boolean"}}
        })));
    }

    #[test]
    fn only_explicit_allow_returns_an_approval() {
        let accepted = approval_result(Some("Allow / 允许"));
        assert_eq!(accepted.action, poem_mcp::ElicitationAction::Accept);
        assert_eq!(accepted.content, Some(json!({"allow":true})));
        for answer in [None, Some("Deny / 拒绝"), Some("allow"), Some("true")] {
            assert_eq!(
                approval_result(answer).action,
                poem_mcp::ElicitationAction::Decline
            );
        }
    }
}
