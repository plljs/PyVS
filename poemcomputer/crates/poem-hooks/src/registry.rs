//! 钩子注册表。
//!
//! 本模块提供钩子的注册和管理功能。

use crate::types::{HookConfig, HookEventType};

/// 钩子注册表。
#[derive(Debug)]
pub struct HookRegistry {
    /// 钩子配置。
    hooks: Vec<HookConfig>,
}

impl HookRegistry {
    /// 创建空钩子注册表。
    pub fn new() -> Self {
        Self { hooks: Vec::new() }
    }

    /// 注册钩子。
    pub fn register(&mut self, hook: HookConfig) {
        if let Some(existing) = self
            .hooks
            .iter_mut()
            .find(|existing| existing.name == hook.name)
        {
            *existing = hook;
        } else {
            self.hooks.push(hook);
        }
    }

    /// 注销钩子。
    pub fn unregister(&mut self, name: &str) -> Option<HookConfig> {
        let index = self.hooks.iter().position(|hook| hook.name == name)?;
        Some(self.hooks.remove(index))
    }

    /// 获取钩子。
    pub fn get(&self, name: &str) -> Option<&HookConfig> {
        self.hooks.iter().find(|hook| hook.name == name)
    }

    /// 获取所有钩子。
    pub fn all(&self) -> Vec<&HookConfig> {
        self.hooks.iter().collect()
    }

    /// 获取指定事件类型的钩子。
    pub fn by_event_type(&self, event_type: &HookEventType) -> Vec<&HookConfig> {
        self.hooks
            .iter()
            .filter(|h| &h.event_type == event_type && h.enabled)
            .collect()
    }

    /// 获取匹配指定事件类型和工具名称的钩子。
    ///
    /// 对齐 TS `getSortedMatchersForEvent()` 逻辑：
    /// 先按事件类型过滤，再按工具名称模式匹配。
    pub fn matching_hooks(&self, event_type: &HookEventType, tool_name: &str) -> Vec<&HookConfig> {
        let hooks = self
            .hooks
            .iter()
            .filter(|h| h.enabled && h.event_type == *event_type && h.matches_tool(tool_name))
            .collect();
        crate::aggregation::dedupe_matched_hooks(hooks)
    }

    /// 获取钩子数量。
    pub fn len(&self) -> usize {
        self.hooks.len()
    }

    /// 判断注册表是否为空。
    pub fn is_empty(&self) -> bool {
        self.hooks.is_empty()
    }
}

impl Default for HookRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{HookEventType, HookExecType};

    #[test]
    fn test_hook_registry() {
        let mut registry = HookRegistry::new();
        let hook = HookConfig {
            name: "test_hook".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo hello".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        };
        registry.register(hook);
        assert_eq!(registry.len(), 1);
        assert!(registry.get("test_hook").is_some());
    }

    #[test]
    fn test_hook_registry_by_event_type() {
        let mut registry = HookRegistry::new();
        registry.register(HookConfig {
            name: "pre_tool".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo pre".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        });
        registry.register(HookConfig {
            name: "post_tool".to_string(),
            event_type: HookEventType::PostToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo post".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        });
        let pre_hooks = registry.by_event_type(&HookEventType::PreToolUse);
        assert_eq!(pre_hooks.len(), 1);
        let post_hooks = registry.by_event_type(&HookEventType::PostToolUse);
        assert_eq!(post_hooks.len(), 1);
    }

    #[test]
    fn test_hook_registry_matching_hooks() {
        let mut registry = HookRegistry::new();
        registry.register(HookConfig {
            name: "bash_hook".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo bash".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: Some("Bash".to_string()),
            skill_root: None,
        });
        registry.register(HookConfig {
            name: "all_hook".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo all".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        });

        // Bash 工具匹配两个钩子
        let bash_hooks = registry.matching_hooks(&HookEventType::PreToolUse, "Bash");
        assert_eq!(bash_hooks.len(), 2);

        // Read 工具只匹配无模式的钩子
        let read_hooks = registry.matching_hooks(&HookEventType::PreToolUse, "Read");
        assert_eq!(read_hooks.len(), 1);
        assert_eq!(read_hooks[0].name, "all_hook");
    }

    #[test]
    fn matching_hooks_use_registration_order_and_ts_dedup_semantics() {
        let mut registry = HookRegistry::new();
        registry.register(HookConfig {
            name: "first".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo same".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: Some("Bash".to_string()),
            skill_root: None,
        });
        registry.register(HookConfig {
            name: "prompt".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Prompt,
            exec_target: "review".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: Some("Bash".to_string()),
            skill_root: None,
        });
        registry.register(HookConfig {
            name: "second".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo same".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: Some("Bash".to_string()),
            skill_root: None,
        });

        let hooks = registry.matching_hooks(&HookEventType::PreToolUse, "Bash");
        assert_eq!(
            hooks
                .iter()
                .map(|hook| hook.name.as_str())
                .collect::<Vec<_>>(),
            vec!["second", "prompt"]
        );
    }

    #[test]
    fn test_hook_registry_unregister() {
        let mut registry = HookRegistry::new();
        registry.register(HookConfig {
            name: "test".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo test".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        });
        assert_eq!(registry.len(), 1);
        registry.unregister("test");
        assert_eq!(registry.len(), 0);
    }
}
