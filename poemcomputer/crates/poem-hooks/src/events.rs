//! 钩子事件处理。
//!
//! 本模块提供钩子事件的创建和处理功能。
//! 对齐 TS `hooks/hookEvents.ts` 中的事件构造逻辑。

use crate::types::{HookEvent, HookEventType};
use serde_json::Value;

/// 创建 PreToolUse 事件。
pub fn pre_tool_use_event(tool_name: &str, input: &Value) -> HookEvent {
    HookEvent {
        event_type: HookEventType::PreToolUse,
        tool_name: Some(tool_name.to_string()),
        input: input.clone(),
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 PostToolUse 事件。
pub fn post_tool_use_event(tool_name: &str, input: &Value, output: &Value) -> HookEvent {
    HookEvent {
        event_type: HookEventType::PostToolUse,
        tool_name: Some(tool_name.to_string()),
        input: serde_json::json!({
            "input": input,
            "output": output,
        }),
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 PostToolUseFailure 事件。
pub fn post_tool_use_failure_event(tool_name: &str, input: &Value, error: &str) -> HookEvent {
    HookEvent {
        event_type: HookEventType::PostToolUseFailure,
        tool_name: Some(tool_name.to_string()),
        input: serde_json::json!({
            "input": input,
            "error": error,
        }),
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 PermissionDenied 事件。
pub fn permission_denied_event(tool_name: &str, input: &Value, reason: &str) -> HookEvent {
    HookEvent {
        event_type: HookEventType::PermissionDenied,
        tool_name: Some(tool_name.to_string()),
        input: serde_json::json!({
            "input": input,
            "reason": reason,
        }),
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 Notification 事件。
pub fn notification_event(message: &str) -> HookEvent {
    HookEvent {
        event_type: HookEventType::Notification,
        tool_name: None,
        input: serde_json::json!({ "message": message }),
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 UserPromptSubmit 事件。
pub fn user_prompt_submit_event(prompt: &str) -> HookEvent {
    HookEvent {
        event_type: HookEventType::UserPromptSubmit,
        tool_name: None,
        input: serde_json::json!({ "prompt": prompt }),
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 SessionStart 事件。
pub fn session_start_event() -> HookEvent {
    HookEvent {
        event_type: HookEventType::SessionStart,
        tool_name: None,
        input: Value::Null,
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 Stop 事件。
pub fn stop_event(reason: Option<&str>) -> HookEvent {
    HookEvent {
        event_type: HookEventType::Stop,
        tool_name: None,
        input: serde_json::json!({ "reason": reason }),
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 StopFailure 事件。
pub fn stop_failure_event(error: &str) -> HookEvent {
    HookEvent {
        event_type: HookEventType::StopFailure,
        tool_name: None,
        input: serde_json::json!({ "error": error }),
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 SubagentStart 事件。
pub fn subagent_start_event(agent_id: &str) -> HookEvent {
    HookEvent {
        event_type: HookEventType::SubagentStart,
        tool_name: None,
        input: serde_json::json!({ "agent_id": agent_id }),
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 SubagentStop 事件。
pub fn subagent_stop_event(agent_id: &str) -> HookEvent {
    HookEvent {
        event_type: HookEventType::SubagentStop,
        tool_name: None,
        input: serde_json::json!({ "agent_id": agent_id }),
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 PreCompact 事件。
pub fn pre_compact_event() -> HookEvent {
    HookEvent {
        event_type: HookEventType::PreCompact,
        tool_name: None,
        input: Value::Null,
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 PostCompact 事件。
pub fn post_compact_event() -> HookEvent {
    HookEvent {
        event_type: HookEventType::PostCompact,
        tool_name: None,
        input: Value::Null,
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 SessionEnd 事件。
pub fn session_end_event() -> HookEvent {
    HookEvent {
        event_type: HookEventType::SessionEnd,
        tool_name: None,
        input: Value::Null,
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 PermissionRequest 事件。
pub fn permission_request_event(tool_name: &str, input: &Value) -> HookEvent {
    HookEvent {
        event_type: HookEventType::PermissionRequest,
        tool_name: Some(tool_name.to_string()),
        input: input.clone(),
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 Setup 事件。
pub fn setup_event() -> HookEvent {
    HookEvent {
        event_type: HookEventType::Setup,
        tool_name: None,
        input: Value::Null,
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 PreSession 事件（旧版兼容）。
pub fn pre_session_event() -> HookEvent {
    HookEvent {
        event_type: HookEventType::PreSession,
        tool_name: None,
        input: Value::Null,
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 PostSession 事件（旧版兼容）。
pub fn post_session_event() -> HookEvent {
    HookEvent {
        event_type: HookEventType::PostSession,
        tool_name: None,
        input: Value::Null,
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 PreMessage 事件（旧版兼容）。
pub fn pre_message_event(message: &str) -> HookEvent {
    HookEvent {
        event_type: HookEventType::PreMessage,
        tool_name: None,
        input: serde_json::json!({ "message": message }),
        timestamp: chrono::Utc::now(),
    }
}

/// 创建 PostMessage 事件（旧版兼容）。
pub fn post_message_event(message: &str) -> HookEvent {
    HookEvent {
        event_type: HookEventType::PostMessage,
        tool_name: None,
        input: serde_json::json!({ "message": message }),
        timestamp: chrono::Utc::now(),
    }
}

/// 创建自定义事件。
pub fn custom_event(name: &str, data: &Value) -> HookEvent {
    HookEvent {
        event_type: HookEventType::Custom(name.to_string()),
        tool_name: None,
        input: data.clone(),
        timestamp: chrono::Utc::now(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pre_tool_use_event() {
        let input = serde_json::json!({ "file_path": "test.txt" });
        let event = pre_tool_use_event("Read", &input);
        assert_eq!(event.event_type, HookEventType::PreToolUse);
        assert_eq!(event.tool_name, Some("Read".to_string()));
    }

    #[test]
    fn test_post_tool_use_event() {
        let input = serde_json::json!({ "file_path": "test.txt" });
        let output = serde_json::json!({ "content": "hello" });
        let event = post_tool_use_event("Read", &input, &output);
        assert_eq!(event.event_type, HookEventType::PostToolUse);
    }

    #[test]
    fn test_stop_event() {
        let event = stop_event(Some("user requested"));
        assert_eq!(event.event_type, HookEventType::Stop);
    }

    #[test]
    fn test_subagent_stop_event() {
        let event = subagent_stop_event("agent-123");
        assert_eq!(event.event_type, HookEventType::SubagentStop);
        assert_eq!(event.input, serde_json::json!({ "agent_id": "agent-123" }));
    }

    #[test]
    fn test_notification_event() {
        let event = notification_event("hello");
        assert_eq!(event.event_type, HookEventType::Notification);
    }

    #[test]
    fn test_permission_request_event() {
        let input = serde_json::json!({ "command": "ls" });
        let event = permission_request_event("Bash", &input);
        assert_eq!(event.event_type, HookEventType::PermissionRequest);
        assert_eq!(event.tool_name, Some("Bash".to_string()));
    }

    #[test]
    fn test_session_events() {
        let start = session_start_event();
        let end = session_end_event();
        assert_eq!(start.event_type, HookEventType::SessionStart);
        assert_eq!(end.event_type, HookEventType::SessionEnd);
    }

    #[test]
    fn test_compact_events() {
        let pre = pre_compact_event();
        let post = post_compact_event();
        assert_eq!(pre.event_type, HookEventType::PreCompact);
        assert_eq!(post.event_type, HookEventType::PostCompact);
    }

    #[test]
    fn test_custom_event() {
        let data = serde_json::json!({ "key": "value" });
        let event = custom_event("my_event", &data);
        assert_eq!(
            event.event_type,
            HookEventType::Custom("my_event".to_string())
        );
    }
}
