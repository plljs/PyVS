//! 会话钩子。
//!
//! 对齐 TS `utils/hooks/sessionHooks.ts`，提供函数钩子和会话级钩子管理。
//! 函数钩子是内存中的回调，不能持久化到配置文件。

use crate::matcher::matches_tool_pattern;
use crate::types::{HookConfig, HookEvent, HookEventType};
use std::collections::HashMap;
use std::sync::Arc;

/// 函数钩子回调类型。
///
/// 返回 `true` 表示允许，`false` 表示阻止。
pub type FunctionHookCallback = Arc<dyn Fn(&HookEvent) -> bool + Send + Sync>;

/// 函数钩子。
///
/// 函数钩子是会话范围的内存回调，不能持久化到 settings.json。
#[derive(Clone)]
pub struct FunctionHook {
    /// 钩子 ID（用于删除）。
    pub id: String,
    /// 超时时间（毫秒）。
    pub timeout_ms: u64,
    /// 回调函数。
    pub callback: FunctionHookCallback,
    /// 错误消息。
    pub error_message: String,
    /// 状态消息。
    pub status_message: Option<String>,
}

impl std::fmt::Debug for FunctionHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FunctionHook")
            .field("id", &self.id)
            .field("timeout_ms", &self.timeout_ms)
            .field("error_message", &self.error_message)
            .finish()
    }
}

/// 会话钩子匹配器。
#[derive(Debug, Clone)]
pub struct SessionHookMatcher {
    /// 匹配器模式（工具名称模式）。
    pub matcher: String,
    /// 技能根目录。
    pub skill_root: Option<String>,
    /// 命令钩子列表。
    pub command_hooks: Vec<HookConfig>,
    /// 函数钩子列表。
    pub function_hooks: Vec<FunctionHook>,
}

/// 会话钩子存储。
///
/// 对齐 TS `SessionStore`：按事件类型存储匹配器列表。
#[derive(Debug, Default)]
pub struct SessionStore {
    /// 按事件类型存储的匹配器。
    hooks: HashMap<HookEventType, Vec<SessionHookMatcher>>,
}

impl SessionStore {
    /// 创建空会话存储。
    pub fn new() -> Self {
        Self {
            hooks: HashMap::new(),
        }
    }

    /// 添加命令钩子到会话。
    pub fn add_command_hook(
        &mut self,
        event: HookEventType,
        matcher: String,
        hook: HookConfig,
        skill_root: Option<String>,
    ) {
        let matchers = self.hooks.entry(event).or_default();

        // 查找现有匹配器或创建新的
        if let Some(existing) = matchers
            .iter_mut()
            .find(|m| m.matcher == matcher && m.skill_root == skill_root)
        {
            existing.command_hooks.push(hook);
        } else {
            matchers.push(SessionHookMatcher {
                matcher,
                skill_root,
                command_hooks: vec![hook],
                function_hooks: Vec::new(),
            });
        }
    }

    /// 添加函数钩子到会话。
    ///
    /// 返回钩子 ID（用于后续删除）。
    pub fn add_function_hook(
        &mut self,
        event: HookEventType,
        matcher: String,
        callback: FunctionHookCallback,
        error_message: String,
        options: Option<FunctionHookOptions>,
    ) -> String {
        let opts = options.unwrap_or_default();
        let id = opts.id.unwrap_or_else(|| {
            format!(
                "function-hook-{}-{}",
                chrono::Utc::now().timestamp_millis(),
                uuid::Uuid::new_v4()
            )
        });

        let function_hook = FunctionHook {
            id: id.clone(),
            timeout_ms: opts.timeout_ms.unwrap_or(5000),
            callback,
            error_message,
            status_message: opts.status_message,
        };

        let matchers = self.hooks.entry(event).or_default();

        if let Some(existing) = matchers.iter_mut().find(|m| m.matcher == matcher) {
            existing.function_hooks.push(function_hook);
        } else {
            matchers.push(SessionHookMatcher {
                matcher,
                skill_root: None,
                command_hooks: Vec::new(),
                function_hooks: vec![function_hook],
            });
        }

        id
    }

    /// 删除函数钩子。
    pub fn remove_function_hook(&mut self, event: &HookEventType, hook_id: &str) {
        if let Some(matchers) = self.hooks.get_mut(event) {
            for matcher in matchers.iter_mut() {
                matcher.function_hooks.retain(|h| h.id != hook_id);
            }
            matchers.retain(|m| !m.command_hooks.is_empty() || !m.function_hooks.is_empty());
        }
    }

    /// 删除命令钩子。
    pub fn remove_command_hook(&mut self, event: &HookEventType, hook: &HookConfig) {
        if let Some(matchers) = self.hooks.get_mut(event) {
            for matcher in matchers.iter_mut() {
                matcher.command_hooks.retain(|h| h.name != hook.name);
            }
            matchers.retain(|m| !m.command_hooks.is_empty() || !m.function_hooks.is_empty());
        }
    }

    /// 获取指定事件类型的匹配器。
    pub fn get_matchers(&self, event: &HookEventType) -> Option<&Vec<SessionHookMatcher>> {
        self.hooks.get(event)
    }

    /// 获取指定事件和工具名称的命令钩子。
    pub fn get_command_hooks(&self, event: &HookEventType, tool_name: &str) -> Vec<&HookConfig> {
        self.hooks
            .get(event)
            .map(|matchers| {
                matchers
                    .iter()
                    .filter(|m| matches_tool_pattern(&m.matcher, tool_name))
                    .flat_map(|m| m.command_hooks.iter())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 获取指定事件和工具名称的函数钩子。
    pub fn get_function_hooks(&self, event: &HookEventType, tool_name: &str) -> Vec<&FunctionHook> {
        self.hooks
            .get(event)
            .map(|matchers| {
                matchers
                    .iter()
                    .filter(|m| matches_tool_pattern(&m.matcher, tool_name))
                    .flat_map(|m| m.function_hooks.iter())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 清除所有钩子。
    pub fn clear(&mut self) {
        self.hooks.clear();
    }

    /// 获取钩子总数。
    pub fn len(&self) -> usize {
        self.hooks.values().map(|m| m.len()).sum()
    }

    /// 判断是否为空。
    pub fn is_empty(&self) -> bool {
        self.hooks.values().all(|m| m.is_empty())
    }
}

/// 函数钩子选项。
#[derive(Debug, Default)]
pub struct FunctionHookOptions {
    /// 自定义 ID。
    pub id: Option<String>,
    /// 超时时间（毫秒）。
    pub timeout_ms: Option<u64>,
    /// 状态消息。
    pub status_message: Option<String>,
}

/// 全局会话钩子管理器。
///
/// 管理多个会话的钩子存储。
#[derive(Debug, Default)]
pub struct SessionHooksManager {
    /// 按会话 ID 存储的钩子。
    sessions: HashMap<String, SessionStore>,
}

impl SessionHooksManager {
    /// 创建新的管理器。
    pub fn new() -> Self {
        Self {
            sessions: HashMap::new(),
        }
    }

    /// 获取或创建会话存储。
    pub fn get_or_create_session(&mut self, session_id: &str) -> &mut SessionStore {
        self.sessions.entry(session_id.to_string()).or_default()
    }

    /// 获取会话存储。
    pub fn get_session(&self, session_id: &str) -> Option<&SessionStore> {
        self.sessions.get(session_id)
    }

    /// 清除会话钩子。
    pub fn clear_session(&mut self, session_id: &str) {
        self.sessions.remove(session_id);
    }

    /// 获取会话数量。
    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn session_store_add_and_get_command_hook() {
        let mut store = SessionStore::new();
        let hook = HookConfig {
            name: "test".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: crate::types::HookExecType::Command,
            exec_target: "echo".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        };
        store.add_command_hook(HookEventType::PreToolUse, "Bash".to_string(), hook, None);

        let hooks = store.get_command_hooks(&HookEventType::PreToolUse, "Bash");
        assert_eq!(hooks.len(), 1);
        assert_eq!(hooks[0].name, "test");

        // 不匹配的工具
        let hooks = store.get_command_hooks(&HookEventType::PreToolUse, "Read");
        assert!(hooks.is_empty());
    }

    #[test]
    fn session_store_command_hooks_use_ts_matcher_semantics() {
        let mut store = SessionStore::new();
        store.add_command_hook(
            HookEventType::PreToolUse,
            "Bash|Write".to_string(),
            HookConfig {
                name: "pipe".to_string(),
                event_type: HookEventType::PreToolUse,
                exec_type: crate::types::HookExecType::Command,
                exec_target: "echo".to_string(),
                timeout_secs: 30,
                enabled: true,
                tool_pattern: None,
                skill_root: None,
            },
            None,
        );
        store.add_command_hook(
            HookEventType::PreToolUse,
            "^mcp__server__.*$".to_string(),
            HookConfig {
                name: "regex".to_string(),
                event_type: HookEventType::PreToolUse,
                exec_type: crate::types::HookExecType::Command,
                exec_target: "echo".to_string(),
                timeout_secs: 30,
                enabled: true,
                tool_pattern: None,
                skill_root: None,
            },
            None,
        );

        let bash_hooks = store.get_command_hooks(&HookEventType::PreToolUse, "Bash");
        assert_eq!(bash_hooks.len(), 1);
        assert_eq!(bash_hooks[0].name, "pipe");

        let write_hooks = store.get_command_hooks(&HookEventType::PreToolUse, "Write");
        assert_eq!(write_hooks.len(), 1);
        assert_eq!(write_hooks[0].name, "pipe");

        let mcp_hooks = store.get_command_hooks(&HookEventType::PreToolUse, "mcp__server__tool");
        assert_eq!(mcp_hooks.len(), 1);
        assert_eq!(mcp_hooks[0].name, "regex");
    }

    #[test]
    fn session_store_function_hooks_use_ts_matcher_semantics() {
        let mut store = SessionStore::new();
        let callback: FunctionHookCallback = Arc::new(|_event| true);

        store.add_function_hook(
            HookEventType::PreToolUse,
            "Bash|Write".to_string(),
            callback,
            "blocked".to_string(),
            None,
        );

        assert_eq!(
            store
                .get_function_hooks(&HookEventType::PreToolUse, "Bash")
                .len(),
            1
        );
        assert_eq!(
            store
                .get_function_hooks(&HookEventType::PreToolUse, "Read")
                .len(),
            0
        );
    }

    #[test]
    fn session_store_add_and_remove_function_hook() {
        let mut store = SessionStore::new();
        let called = Arc::new(AtomicBool::new(false));
        let called_clone = called.clone();

        let callback: FunctionHookCallback = Arc::new(move |_event| {
            called_clone.store(true, Ordering::SeqCst);
            true
        });

        let id = store.add_function_hook(
            HookEventType::PreToolUse,
            "Bash".to_string(),
            callback,
            "blocked".to_string(),
            None,
        );

        assert!(!store.is_empty());

        // 执行函数钩子
        let hooks = store.get_function_hooks(&HookEventType::PreToolUse, "Bash");
        assert_eq!(hooks.len(), 1);
        let event = HookEvent {
            event_type: HookEventType::PreToolUse,
            tool_name: Some("Bash".to_string()),
            input: serde_json::json!({}),
            timestamp: chrono::Utc::now(),
        };
        let result = (hooks[0].callback)(&event);
        assert!(result);
        assert!(called.load(Ordering::SeqCst));

        // 删除函数钩子
        store.remove_function_hook(&HookEventType::PreToolUse, &id);
        assert!(store.is_empty());
    }

    #[test]
    fn session_store_clear() {
        let mut store = SessionStore::new();
        store.add_command_hook(
            HookEventType::PreToolUse,
            "Bash".to_string(),
            HookConfig {
                name: "test".to_string(),
                event_type: HookEventType::PreToolUse,
                exec_type: crate::types::HookExecType::Command,
                exec_target: "echo".to_string(),
                timeout_secs: 30,
                enabled: true,
                tool_pattern: None,
                skill_root: None,
            },
            None,
        );
        assert!(!store.is_empty());
        store.clear();
        assert!(store.is_empty());
    }

    #[test]
    fn session_hooks_manager() {
        let mut manager = SessionHooksManager::new();
        assert_eq!(manager.session_count(), 0);

        {
            let store = manager.get_or_create_session("session1");
            store.add_command_hook(
                HookEventType::PreToolUse,
                "Bash".to_string(),
                HookConfig {
                    name: "test".to_string(),
                    event_type: HookEventType::PreToolUse,
                    exec_type: crate::types::HookExecType::Command,
                    exec_target: "echo".to_string(),
                    timeout_secs: 30,
                    enabled: true,
                    tool_pattern: None,
                    skill_root: None,
                },
                None,
            );
        }

        assert_eq!(manager.session_count(), 1);
        manager.clear_session("session1");
        assert_eq!(manager.session_count(), 0);
    }
}
