//! 工具上下文模块。
//!
//! 提供工具执行所需的会话信息、配置信息和事件发射器。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

/// 工具事件类型。
///
/// 事件用于进度报告和 UI 更新。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolEvent {
    /// 进度更新。
    Progress {
        /// 工具调用 ID。
        tool_use_id: String,
        /// 进度消息。
        message: String,
    },
    /// 工具开始执行。
    Started {
        /// 工具调用 ID。
        tool_use_id: String,
        /// 工具名称。
        tool_name: String,
    },
    /// 工具执行完成。
    Completed {
        /// 工具调用 ID。
        tool_use_id: String,
        /// 是否成功。
        success: bool,
        /// 执行时长（毫秒）。
        duration_ms: u64,
    },
}

/// 事件发射器。
///
/// 线程安全的事件收集器，用于工具执行期间的事件收集。
#[derive(Debug, Clone, Default)]
pub struct EventEmitter {
    /// 已收集事件。
    events: Arc<Mutex<Vec<ToolEvent>>>,
}

impl EventEmitter {
    /// 创建事件发射器。
    pub fn new() -> Self {
        Self {
            events: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// 发射事件。
    ///
    /// `event` 是待发射事件；返回值表示是否成功写入。
    pub fn emit(&self, event: ToolEvent) -> bool {
        if let Ok(mut events) = self.events.lock() {
            events.push(event);
            true
        } else {
            false
        }
    }

    /// 获取所有已收集事件。
    pub fn events(&self) -> Vec<ToolEvent> {
        self.events.lock().map(|e| e.clone()).unwrap_or_default()
    }

    /// 清空事件。
    pub fn clear(&self) {
        if let Ok(mut events) = self.events.lock() {
            events.clear();
        }
    }

    /// 事件数量。
    pub fn len(&self) -> usize {
        self.events.lock().map(|e| e.len()).unwrap_or(0)
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// 工具上下文。
///
/// 包含工具执行所需的会话信息、配置和事件发射器。
#[derive(Debug, Clone)]
pub struct ToolContext {
    /// 会话 ID。
    pub session_id: String,
    /// 工作区根目录。
    pub workspace_root: PathBuf,
    /// 用户配置。
    pub config: HashMap<String, String>,
    /// 事件发射器。
    pub emitter: EventEmitter,
    /// 请求时间戳（毫秒）。
    pub timestamp_ms: u64,
}

impl ToolContext {
    /// 创建工具上下文。
    ///
    /// `workspace_root` 是工作区根目录。
    pub fn new(workspace_root: PathBuf) -> Self {
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        Self {
            session_id: format!("session-{timestamp_ms:x}"),
            workspace_root,
            config: HashMap::new(),
            emitter: EventEmitter::new(),
            timestamp_ms,
        }
    }

    /// 设置会话 ID。
    pub fn with_session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = session_id.into();
        self
    }

    /// 添加配置项。
    pub fn with_config(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.config.insert(key.into(), value.into());
        self
    }

    /// 获取配置值。
    pub fn get_config(&self, key: &str) -> Option<&String> {
        self.config.get(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验事件发射器可以收集事件。
    #[test]
    fn emitter_collects_events() {
        let emitter = EventEmitter::new();
        assert!(emitter.is_empty());
        emitter.emit(ToolEvent::Started {
            tool_use_id: "t1".to_string(),
            tool_name: "Echo".to_string(),
        });
        assert_eq!(emitter.len(), 1);
        let events = emitter.events();
        assert_eq!(events.len(), 1);
    }

    /// 校验工具上下文可以存储配置。
    #[test]
    fn context_stores_config() {
        let ctx = ToolContext::new(PathBuf::from("/workspace"))
            .with_session_id("test-session")
            .with_config("key1", "value1");
        assert_eq!(ctx.session_id, "test-session");
        assert_eq!(ctx.get_config("key1"), Some(&"value1".to_string()));
        assert_eq!(ctx.get_config("missing"), None);
    }
}
