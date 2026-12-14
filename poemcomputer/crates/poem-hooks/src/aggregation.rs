//! 钩子匹配结果聚合。
//!
//! 对齐 TS `utils/hooks.ts` 中 `getMatchingHooks()` 的核心聚合行为：
//! settings/registered/session 来源按顺序合并，命令、prompt、agent、http hook
//! 在同一来源上下文中按执行目标去重，并保留最后一个定义。

use crate::types::{HookConfig, HookExecType};

/// 对匹配到的 hook 做 TS 风格的执行前去重。
///
/// `hooks` 是已经按 TS 来源顺序收集并通过 matcher 过滤后的 hook；返回值先按
/// command、prompt、agent、http 分组，再追加不参与去重的其它类型。当前 Rust 类型
/// 尚未承载 `shell`、`if`、`pluginRoot` 等字段，因此去重上下文使用 `skill_root`
/// 和执行目标表达现有可用的来源边界。
pub fn dedupe_matched_hooks(hooks: Vec<&HookConfig>) -> Vec<&HookConfig> {
    let command_hooks = dedupe_by_target(&hooks, HookExecType::Command);
    let prompt_hooks = dedupe_by_target(&hooks, HookExecType::Prompt);
    let agent_hooks = dedupe_by_target(&hooks, HookExecType::Agent);
    let http_hooks = dedupe_by_target(&hooks, HookExecType::Http);

    command_hooks
        .into_iter()
        .chain(prompt_hooks)
        .chain(agent_hooks)
        .chain(http_hooks)
        .collect()
}

fn dedupe_by_target<'a>(hooks: &[&'a HookConfig], exec_type: HookExecType) -> Vec<&'a HookConfig> {
    let mut slots: Vec<(String, &'a HookConfig)> = Vec::new();
    for hook in hooks {
        if hook.exec_type != exec_type {
            continue;
        }
        let key = hook_dedup_key(hook);
        if let Some((_, existing)) = slots
            .iter_mut()
            .find(|(existing_key, _)| *existing_key == key)
        {
            *existing = *hook;
        } else {
            slots.push((key, *hook));
        }
    }

    slots.into_iter().map(|(_, hook)| hook).collect()
}

fn hook_dedup_key(hook: &HookConfig) -> String {
    format!(
        "{}\0{}",
        hook.skill_root.as_deref().unwrap_or(""),
        hook.exec_target
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{HookEventType, HookExecType};

    fn hook(
        name: &str,
        exec_type: HookExecType,
        exec_target: &str,
        skill_root: Option<&str>,
    ) -> HookConfig {
        HookConfig {
            name: name.to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type,
            exec_target: exec_target.to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: skill_root.map(ToString::to_string),
        }
    }

    #[test]
    fn dedupe_keeps_last_hook_with_same_type_target_and_source_context() {
        let first = hook("first", HookExecType::Command, "echo same", None);
        let second = hook("second", HookExecType::Command, "echo same", None);
        let prompt = hook("prompt", HookExecType::Prompt, "echo same", None);

        let result = dedupe_matched_hooks(vec![&first, &prompt, &second]);

        assert_eq!(
            result
                .iter()
                .map(|hook| hook.name.as_str())
                .collect::<Vec<_>>(),
            vec!["second", "prompt"]
        );
    }

    #[test]
    fn dedupe_keeps_same_target_from_different_skill_contexts() {
        let settings = hook("settings", HookExecType::Command, "echo same", None);
        let skill = hook(
            "skill",
            HookExecType::Command,
            "echo same",
            Some("D:/skill"),
        );

        let result = dedupe_matched_hooks(vec![&settings, &skill]);

        assert_eq!(
            result
                .iter()
                .map(|hook| hook.name.as_str())
                .collect::<Vec<_>>(),
            vec!["settings", "skill"]
        );
    }

    #[test]
    fn dedupe_groups_by_ts_execution_type_order() {
        let http = hook("http", HookExecType::Http, "https://example.test", None);
        let command = hook("command", HookExecType::Command, "echo ok", None);
        let agent = hook("agent", HookExecType::Agent, "verify", None);
        let prompt = hook("prompt", HookExecType::Prompt, "review", None);

        let result = dedupe_matched_hooks(vec![&http, &command, &agent, &prompt]);

        assert_eq!(
            result
                .iter()
                .map(|hook| hook.name.as_str())
                .collect::<Vec<_>>(),
            vec!["command", "prompt", "agent", "http"]
        );
    }
}
