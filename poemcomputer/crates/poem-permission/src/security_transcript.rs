//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：security_transcript.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 安全转录追踪。
//!
//! 记录工具操作历史用于自动模式决策。对齐 TS 中的 security transcript 概念，
//! 跟踪工具调用和权限决策，为 auto-mode 分类器提供上下文。

use std::time::SystemTime;

/// 安全操作记录。
#[derive(Debug, Clone)]
pub struct SecurityOperation {
    /// 工具名称。
    pub tool_name: String,
    /// 命令内容（仅 Shell/Bash/PowerShell）。
    pub command: Option<String>,
    /// 操作时间。
    pub timestamp: SystemTime,
    /// 是否被批准执行。
    pub was_approved: bool,
    /// 风险级别（0=安全, 1=低, 2=中, 3=高）。
    pub risk_level: u8,
}

impl SecurityOperation {
    /// 创建新的安全操作记录。
    pub fn new(tool_name: impl Into<String>, was_approved: bool, risk_level: u8) -> Self {
        Self {
            tool_name: tool_name.into(),
            command: None,
            timestamp: SystemTime::now(),
            was_approved,
            risk_level,
        }
    }

    /// 创建带命令内容的安全操作记录。
    pub fn with_command(
        tool_name: impl Into<String>,
        command: impl Into<String>,
        was_approved: bool,
        risk_level: u8,
    ) -> Self {
        Self {
            tool_name: tool_name.into(),
            command: Some(command.into()),
            timestamp: SystemTime::now(),
            was_approved,
            risk_level,
        }
    }
}

/// 安全转录追踪器。
///
/// 记录工具操作历史，用于自动模式的上下文决策。
/// 支持容量限制，防止内存无限增长。
#[derive(Debug, Clone)]
pub struct SecurityTranscript {
    /// 操作记录列表。
    operations: Vec<SecurityOperation>,
    /// 最大记录数量（默认 1000）。
    max_entries: usize,
    /// 被拒绝的操作计数。
    denied_count: usize,
    /// 高风险操作计数。
    high_risk_count: usize,
}

impl SecurityTranscript {
    /// 创建新的安全转录追踪器。
    pub fn new() -> Self {
        Self {
            operations: Vec::new(),
            max_entries: 1000,
            denied_count: 0,
            high_risk_count: 0,
        }
    }

    /// 创建带容量限制的安全转录追踪器。
    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            operations: Vec::with_capacity(max_entries.min(100)),
            max_entries,
            denied_count: 0,
            high_risk_count: 0,
        }
    }

    /// 记录一个操作。
    pub fn record(&mut self, operation: SecurityOperation) {
        // 更新统计
        if !operation.was_approved {
            self.denied_count += 1;
        }
        if operation.risk_level >= 3 {
            self.high_risk_count += 1;
        }

        // 添加记录
        self.operations.push(operation);

        // 容量限制：移除最旧的记录
        if self.operations.len() > self.max_entries {
            let removed = self.operations.remove(0);
            // 更新统计
            if !removed.was_approved {
                self.denied_count = self.denied_count.saturating_sub(1);
            }
            if removed.risk_level >= 3 {
                self.high_risk_count = self.high_risk_count.saturating_sub(1);
            }
        }
    }

    /// 记录一个工具操作（快捷方法）。
    pub fn record_tool(&mut self, tool_name: &str, was_approved: bool, risk_level: u8) {
        self.record(SecurityOperation::new(tool_name, was_approved, risk_level));
    }

    /// 记录一个 Shell 命令操作（快捷方法）。
    pub fn record_command(
        &mut self,
        tool_name: &str,
        command: &str,
        was_approved: bool,
        risk_level: u8,
    ) {
        self.record(SecurityOperation::with_command(
            tool_name,
            command,
            was_approved,
            risk_level,
        ));
    }

    /// 获取操作记录数量。
    pub fn len(&self) -> usize {
        self.operations.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.operations.is_empty()
    }

    /// 获取被拒绝的操作数量。
    pub fn denied_count(&self) -> usize {
        self.denied_count
    }

    /// 获取高风险操作数量。
    pub fn high_risk_count(&self) -> usize {
        self.high_risk_count
    }

    /// 计算拒绝率（0.0 - 1.0）。
    pub fn denial_rate(&self) -> f64 {
        if self.operations.is_empty() {
            return 0.0;
        }
        self.denied_count as f64 / self.operations.len() as f64
    }

    /// 判断是否应该退出自动模式。
    ///
    /// 对齐 TS `shouldExitAutoMode`：当拒绝率超过阈值时退出。
    pub fn should_exit_auto_mode(&self) -> bool {
        // 至少 5 次操作后才开始判断
        if self.operations.len() < 5 {
            return false;
        }
        // 拒绝率超过 20% 时退出自动模式
        self.denial_rate() > 0.2
    }

    /// 获取最近的 N 条操作记录。
    pub fn recent_operations(&self, n: usize) -> &[SecurityOperation] {
        let start = self.operations.len().saturating_sub(n);
        &self.operations[start..]
    }

    /// 获取指定工具的操作记录。
    pub fn operations_for_tool(&self, tool_name: &str) -> Vec<&SecurityOperation> {
        self.operations
            .iter()
            .filter(|op| op.tool_name == tool_name)
            .collect()
    }

    /// 清空所有记录。
    pub fn clear(&mut self) {
        self.operations.clear();
        self.denied_count = 0;
        self.high_risk_count = 0;
    }
}

impl Default for SecurityTranscript {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_operations() {
        let mut transcript = SecurityTranscript::new();
        transcript.record_tool("Read", true, 0);
        transcript.record_tool("Bash", true, 2);
        transcript.record_command("Bash", "ls -la", true, 1);

        assert_eq!(transcript.len(), 3);
        assert_eq!(transcript.denied_count(), 0);
    }

    #[test]
    fn tracks_denied_operations() {
        let mut transcript = SecurityTranscript::new();
        transcript.record_tool("Read", true, 0);
        transcript.record_tool("Bash", false, 3);
        transcript.record_tool("Write", false, 2);

        assert_eq!(transcript.denied_count(), 2);
        assert!((transcript.denial_rate() - 0.667).abs() < 0.01);
    }

    #[test]
    fn should_exit_auto_mode_when_high_denial_rate() {
        let mut transcript = SecurityTranscript::new();

        // 低于 5 次操作不判断
        transcript.record_tool("Bash", false, 3);
        assert!(!transcript.should_exit_auto_mode());

        // 5 次操作，2 次拒绝 = 40% > 20%
        transcript.record_tool("Read", true, 0);
        transcript.record_tool("Read", true, 0);
        transcript.record_tool("Bash", false, 3);
        transcript.record_tool("Read", true, 0);
        assert!(transcript.should_exit_auto_mode());
    }

    #[test]
    fn respects_capacity_limit() {
        let mut transcript = SecurityTranscript::with_capacity(3);
        transcript.record_tool("Read", true, 0);
        transcript.record_tool("Read", true, 0);
        transcript.record_tool("Bash", false, 2);
        transcript.record_tool("Write", true, 1); // 超出容量

        assert_eq!(transcript.len(), 3);
        // 移除了第一个被批准的记录
        assert_eq!(transcript.denied_count(), 1);
    }

    #[test]
    fn gets_recent_operations() {
        let mut transcript = SecurityTranscript::new();
        transcript.record_tool("Read", true, 0);
        transcript.record_tool("Bash", true, 2);
        transcript.record_tool("Write", true, 1);

        let recent = transcript.recent_operations(2);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].tool_name, "Bash");
        assert_eq!(recent[1].tool_name, "Write");
    }

    #[test]
    fn filters_by_tool() {
        let mut transcript = SecurityTranscript::new();
        transcript.record_tool("Read", true, 0);
        transcript.record_tool("Bash", true, 2);
        transcript.record_tool("Read", true, 0);
        transcript.record_tool("Bash", false, 3);

        let bash_ops = transcript.operations_for_tool("Bash");
        assert_eq!(bash_ops.len(), 2);
    }

    #[test]
    fn clear_resets_everything() {
        let mut transcript = SecurityTranscript::new();
        transcript.record_tool("Bash", false, 3);
        transcript.clear();

        assert!(transcript.is_empty());
        assert_eq!(transcript.denied_count(), 0);
        assert_eq!(transcript.high_risk_count(), 0);
    }
}
