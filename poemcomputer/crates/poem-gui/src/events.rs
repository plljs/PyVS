//! Tauri 事件发射模块。

use crate::error::GuiError;

use tauri::{AppHandle, Emitter};
fn query_event_payload(event_type: &str, data: serde_json::Value) -> serde_json::Value {
    let mut payload = serde_json::Map::new();
    payload.insert(
        "type".to_string(),
        serde_json::Value::String(event_type.to_string()),
    );

    if let serde_json::Value::Object(data) = data {
        for (key, value) in data {
            payload.insert(key, value);
        }
    } else if !data.is_null() {
        payload.insert("data".to_string(), data);
    }

    serde_json::Value::Object(payload)
}

/// 发射面板拖出事件到主窗口。
/// 当用户拖拽标签页到窗口外部时调用。
pub fn emit_panel_detached(app_handle: &AppHandle, panel_id: &str) -> Result<(), GuiError> {
    app_handle
        .emit_to(
            "main",
            "panel-detached-initial",
            serde_json::json!({ "panelId": panel_id }),
        )
        .map_err(|error| {
            GuiError::coded(
                "gui.event_emit_failed",
                "gui.eventEmitFailed",
                error.to_string(),
            )
            .source("tauri")
        })?;

    Ok(())
}

/// 发射查询事件到前端。
pub fn emit_query_event(
    app_handle: &AppHandle,
    event_type: &str,
    data: serde_json::Value,
) -> Result<(), GuiError> {
    app_handle
        .emit("query-event", query_event_payload(event_type, data))
        .map_err(|error| {
            GuiError::coded(
                "gui.event_emit_failed",
                "gui.eventEmitFailed",
                error.to_string(),
            )
            .source("tauri")
        })?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::query_event_payload;

    #[test]
    fn query_event_payload_flattens_object_data() {
        let payload = query_event_payload(
            "assistant_message",
            serde_json::json!({
                "message": {
                    "content": "hello"
                }
            }),
        );

        assert_eq!(payload["type"], "assistant_message");
        assert_eq!(payload["message"]["content"], "hello");
        assert!(payload.get("data").is_none());
    }

    #[test]
    fn query_event_payload_keeps_non_object_data_under_data() {
        let payload = query_event_payload("debug", serde_json::json!("raw"));

        assert_eq!(payload["type"], "debug");
        assert_eq!(payload["data"], "raw");
    }

    #[test]
    fn query_event_payload_preserves_structured_gui_error_fields() {
        let error = crate::error::GuiError::coded(
            "gui.event_emit_failed",
            "gui.eventEmitFailed",
            "tauri emit failed",
        )
        .param("session_id", "session-42")
        .param("attempt", 3)
        .retryable(true)
        .source("tauri")
        .provider_code("E_EVENT");

        let payload = query_event_payload(
            "error",
            serde_json::to_value(&error).expect("GuiError serializes to JSON"),
        );

        assert_eq!(payload["type"], "error");
        assert_eq!(payload["code"], "gui.event_emit_failed");
        assert_eq!(payload["message_key"], "gui.eventEmitFailed");
        assert_eq!(payload["params"]["session_id"], "session-42");
        assert_eq!(payload["params"]["attempt"], 3);
        assert_eq!(payload["detail"], "tauri emit failed");
        assert_eq!(payload["retryable"], true);
        assert_eq!(payload["source"], "tauri");
        assert_eq!(payload["provider_code"], "E_EVENT");
        assert!(payload.get("data").is_none());
    }
}
