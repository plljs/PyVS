//! Admission control for tool executions that overlap provider streaming.
//!
//! Execution itself remains in `real_loop`, where the complete permission, sandbox,
//! ledger, tracing, timeout, and cancellation chain is available. This coordinator
//! only guarantees per-turn idempotent admission and the configured concurrency cap.

use poem_protocol::{ToolUse, ToolUseId};
use std::collections::HashSet;

/// Per-provider-turn admission state for streamed tool execution.
pub(crate) struct StreamingToolExecutor {
    max_concurrent: usize,
    started_ids: HashSet<ToolUseId>,
}

impl StreamingToolExecutor {
    pub(crate) fn new(max_concurrent: usize) -> Self {
        Self {
            max_concurrent: max_concurrent.max(1),
            started_ids: HashSet::new(),
        }
    }

    /// Returns true exactly once for an id while capacity remains.
    ///
    /// Calls rejected because capacity is full are intentionally not recorded. They
    /// can be executed by the verified post-stream batch after the final response is
    /// checked against the streamed tool calls.
    pub(crate) fn admit(&mut self, tool_use: &ToolUse) -> bool {
        if self.started_ids.contains(&tool_use.id) || self.started_ids.len() >= self.max_concurrent
        {
            return false;
        }
        self.started_ids.insert(tool_use.id.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(id: &str) -> ToolUse {
        ToolUse::new(
            ToolUseId::new(id).expect("valid tool id"),
            "Read",
            r#"{"path":"input.txt"}"#,
        )
        .expect("valid tool use")
    }

    #[test]
    fn admits_each_id_once_within_the_configured_cap() {
        let mut executor = StreamingToolExecutor::new(2);
        assert!(executor.admit(&tool("one")));
        assert!(!executor.admit(&tool("one")));
        assert!(executor.admit(&tool("two")));
        assert!(!executor.admit(&tool("three")));
    }

    #[test]
    fn zero_capacity_is_normalized_to_one() {
        let mut executor = StreamingToolExecutor::new(0);
        assert!(executor.admit(&tool("one")));
        assert!(!executor.admit(&tool("two")));
    }
}
