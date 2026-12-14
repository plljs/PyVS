//! `QueryEvent` 到 `session/event` 通知 payload 的映射。
//!
//! `poem_protocol::QueryEvent` 未实现 `Serialize`（它是 core 内部的富事件枚举，
//! 携带 `Message`/`ToolUse`/`PermissionRequest` 等复合类型）。app-server 传输层
//! 需要稳定的 JSON wire 形状，因此这里显式映射每个变体到 `serde_json::Value`，
//! 与 GUI Tauri 层（`poem-gui/src/commands/core.rs`）的事件形状保持一致，
//! 使 app-server 客户端与 GUI 前端消费同一套 wire 语义。

use poem_protocol::QueryEvent;
use serde_json::{Value, json};

/// 将 `QueryEvent` 映射为 `(event_type, payload)`。
///
/// `event_type` 复用 `QueryEvent::event_type()`，保证判别字段与 core 单一来源一致。
/// `payload` 是该事件的结构化数据，字段命名对齐 GUI 前端已消费的 wire 形状
/// （camelCase 由前端使用，这里保留 core 侧 snake 字段名并补充关键 camel 别名）。
pub fn query_event_to_payload(event: &QueryEvent) -> (String, Value) {
    let event_type = event.event_type().to_string();
    let payload = match event {
        QueryEvent::TraceStarted {
            trace_id,
            span_id,
            traceparent,
            tracestate,
        } => json!({
            "traceId": trace_id,
            "spanId": span_id,
            "traceparent": traceparent,
            "tracestate": tracestate,
        }),
        QueryEvent::Started { session_id } => json!({
            "sessionId": session_id.as_str(),
        }),
        QueryEvent::AssistantDelta { text } => json!({
            "delta": text,
        }),
        QueryEvent::ThinkingDelta { thinking } => json!({
            "thinking": thinking,
        }),
        QueryEvent::Message { message } => json!({
            "role": message.role.as_str(),
            "text": message.text_content(),
        }),
        QueryEvent::ToolStarted { tool_use } => json!({
            "toolCall": {
                "id": tool_use.id.as_str(),
                "name": tool_use.name,
                "input": tool_use.input_json,
            }
        }),
        QueryEvent::ToolProgress {
            tool_use_id,
            message,
        } => json!({
            "toolUseId": tool_use_id.as_str(),
            "message": message,
        }),
        QueryEvent::ToolFinished { result } => json!({
            "toolUseId": result.tool_use_id.as_str(),
            "content": result.content,
            "isError": result.is_error,
        }),
        QueryEvent::ToolFailed { tool_use_id, error } => json!({
            "toolUseId": tool_use_id.as_str(),
            "error": error,
        }),
        QueryEvent::PermissionRequested { request } => json!({
            "toolName": request.tool_name,
            "toolUseId": request.tool_use_id.as_str(),
        }),
        QueryEvent::PermissionResolved { response } => json!({
            "toolUseId": response.tool_use_id.as_str(),
            "behavior": format!("{:?}", response.behavior),
        }),
        QueryEvent::SandboxPermissionRequested { request } => json!({
            "requestId": request.request_id,
            "host": request.host,
            "workerName": request.worker_name,
        }),
        QueryEvent::SandboxPermissionResolved { response } => json!({
            "requestId": response.request_id,
            "host": response.host,
            "allow": response.allow,
        }),
        QueryEvent::Usage {
            input_tokens,
            output_tokens,
        } => json!({
            "inputTokens": input_tokens,
            "outputTokens": output_tokens,
        }),
        QueryEvent::Transition { reason, attempt } => json!({
            "reason": reason,
            "attempt": attempt,
        }),
        QueryEvent::ContextCompacted { messages, reason } => json!({
            "reason": reason,
            "messageCount": messages.len(),
        }),
        QueryEvent::CompactBoundary {
            content,
            compact_metadata_json,
        } => json!({
            "content": content,
            "compactMetadata": compact_metadata_json,
        }),
        QueryEvent::LegacyAttachment { attachment } => json!({
            "attachment": format!("{attachment:?}"),
        }),
        QueryEvent::Ping => json!({}),
        QueryEvent::Error {
            error_type,
            message,
        } => json!({
            "errorType": error_type,
            "message": message,
        }),
        QueryEvent::Finished { session_id } => json!({
            "sessionId": session_id.as_str(),
        }),
    };
    (event_type, payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::SessionId;

    #[test]
    fn maps_assistant_delta() {
        let event = QueryEvent::AssistantDelta {
            text: "hello".to_string(),
        };
        let (kind, payload) = query_event_to_payload(&event);
        assert_eq!(kind, "assistant_delta");
        assert_eq!(payload["delta"], "hello");
    }

    #[test]
    fn maps_started_and_finished_with_session() {
        let sid = SessionId::new("s1".to_string()).unwrap();
        let (kind, payload) = query_event_to_payload(&QueryEvent::Started {
            session_id: sid.clone(),
        });
        assert_eq!(kind, "started");
        assert_eq!(payload["sessionId"], "s1");

        let (kind, payload) = query_event_to_payload(&QueryEvent::Finished { session_id: sid });
        assert_eq!(kind, "finished");
        assert_eq!(payload["sessionId"], "s1");
    }

    #[test]
    fn maps_usage_and_error() {
        let (_, payload) = query_event_to_payload(&QueryEvent::Usage {
            input_tokens: 10,
            output_tokens: 20,
        });
        assert_eq!(payload["inputTokens"], 10);
        assert_eq!(payload["outputTokens"], 20);

        let (kind, payload) = query_event_to_payload(&QueryEvent::Error {
            error_type: "boom".to_string(),
            message: "failed".to_string(),
        });
        assert_eq!(kind, "error");
        assert_eq!(payload["errorType"], "boom");
        assert_eq!(payload["message"], "failed");
    }
}
