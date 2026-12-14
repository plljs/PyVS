//! 循环调用的**只审计**观察器。
//!
//! `poem_agent::DoomLoopDetector` 在生产路径（`real_loop`）上原本没有接入。这里把它以**观察者**
//! 的方式接进来：每个回合的工具调用喂给检测器，命中时只写 `tracing` 日志并累加计数，
//! **不修改提示、不中止查询、不返回任何会改变控制流的值**。
//!
//! 为什么先只审计：检测器的动作会升级到 `ForceStop`，误报等于打断正常任务。先收集真实数据，
//! 看命中是否可信，再决定要不要开启任何会改变行为的动作。
//!
//! 开关：环境变量 `POEM_DOOM_LOOP_AUDIT=1`（或 `true`），**默认关闭**；关闭时 `observe` 是空操作，
//! 不分配、不哈希。
//!
//! 隐私：检测器只保留参数的哈希指纹；日志里只写工具名、动作和截断后的指纹，**不写工具参数**。

use poem_agent::{DoomLoopAction, DoomLoopDetector};
use poem_protocol::ToolUse;

/// 审计观察器。每次查询（每个 `run_query_loop`）一个实例，不跨查询共享。
pub struct DoomLoopAudit {
    detector: Option<DoomLoopDetector>,
    detections: u32,
}

impl DoomLoopAudit {
    /// 按环境变量决定是否启用。
    pub fn from_env() -> Self {
        let enabled = matches!(
            std::env::var("POEM_DOOM_LOOP_AUDIT").as_deref(),
            Ok("1") | Ok("true")
        );
        Self::with_enabled(enabled)
    }

    /// 显式指定是否启用（测试用）。
    pub fn with_enabled(enabled: bool) -> Self {
        Self {
            detector: enabled.then(DoomLoopDetector::new),
            detections: 0,
        }
    }

    /// 是否启用。
    pub fn is_enabled(&self) -> bool {
        self.detector.is_some()
    }

    /// 本次查询里命中循环的次数。
    pub fn detections(&self) -> u32 {
        self.detections
    }

    /// 观察一次工具调用。**没有返回值**：调用方无法、也不应依据它改变控制流。
    pub fn observe(&mut self, tool_use: &ToolUse) {
        let Some(detector) = self.detector.as_mut() else {
            return;
        };
        // 适配：检测器读 OpenAI 风格的 {"function":{"name","arguments"}}，
        // real_loop 里是 ToolUse{name, input_json}。
        let call = serde_json::json!({
            "function": {
                "name": tool_use.name,
                "arguments": tool_use.input_json,
            }
        });
        let (action, warning) = detector.check(std::slice::from_ref(&call));
        if action == DoomLoopAction::None {
            return;
        }
        self.detections += 1;
        tracing::warn!(
            target: "poem_core::doom_loop_audit",
            tool = %tool_use.name,
            action = ?action,
            detections = self.detections,
            // `warning` 里只有截断后的指纹，不含参数。
            note = %warning,
            "possible repeated tool-call loop (audit only; nothing was changed)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::ToolUseId;

    fn call(name: &str, input: &str) -> ToolUse {
        ToolUse::new(ToolUseId::generated(), name, input).unwrap()
    }

    #[test]
    fn disabled_observer_does_nothing() {
        let mut audit = DoomLoopAudit::with_enabled(false);
        assert!(!audit.is_enabled());
        for _ in 0..20 {
            audit.observe(&call("Read", r#"{"file_path":"a.rs"}"#));
        }
        assert_eq!(audit.detections(), 0);
    }

    #[test]
    fn repeating_the_exact_same_call_is_reported() {
        let mut audit = DoomLoopAudit::with_enabled(true);
        for _ in 0..4 {
            audit.observe(&call("Read", r#"{"file_path":"a.rs"}"#));
        }
        assert!(audit.detections() >= 1, "{}", audit.detections());
    }

    /// 修指纹规则的回归：正常的批量查询不是循环。
    #[test]
    fn polling_many_different_tasks_is_not_reported() {
        let mut audit = DoomLoopAudit::with_enabled(true);
        for n in 0..15 {
            audit.observe(&call(
                "TaskOutput",
                &format!(r#"{{"task_id":"task-{n}","block":true}}"#),
            ));
        }
        assert_eq!(audit.detections(), 0);
    }

    #[test]
    fn varied_work_is_not_reported() {
        let mut audit = DoomLoopAudit::with_enabled(true);
        let calls = [
            ("Read", r#"{"file_path":"a.rs"}"#),
            ("Grep", r#"{"pattern":"foo"}"#),
            ("Edit", r#"{"file_path":"a.rs","old":"x","new":"y"}"#),
            ("Bash", r#"{"command":"cargo test"}"#),
            ("Read", r#"{"file_path":"b.rs"}"#),
            ("Edit", r#"{"file_path":"b.rs","old":"x","new":"y"}"#),
        ];
        for (name, input) in calls {
            audit.observe(&call(name, input));
        }
        assert_eq!(audit.detections(), 0);
    }

    /// 同一个工具、只有随机字段不同：仍应判为重复（这些字段被明确忽略）。
    #[test]
    fn calls_differing_only_in_explicit_random_fields_still_count_as_repeats() {
        let mut audit = DoomLoopAudit::with_enabled(true);
        for n in 0..4 {
            audit.observe(&call(
                "Bash",
                &format!(r#"{{"command":"git status","request_id":"r{n}","timestamp":{n}}}"#),
            ));
        }
        assert!(audit.detections() >= 1);
    }

    #[test]
    fn observe_never_panics_on_malformed_input() {
        let mut audit = DoomLoopAudit::with_enabled(true);
        for input in ["", "not json", "[]", "null", "{", r#"{"a":"#, "\u{0}"] {
            audit.observe(&call("Weird", input));
        }
    }
}
