//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：logging.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 权限日志记录。
//!
//! 本模块对齐 TS `hooks/toolPermission/permissionLogging.ts` 的日志功能。

use crate::decision::PermissionEffect;
use std::collections::BTreeMap;

/// 权限决策来源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionSource {
    /// 用户批准。
    User { permanent: bool },
    /// 钩子批准。
    Hook,
    /// 配置批准。
    Config,
    /// 分类器批准。
    Classifier,
    /// 用户中止。
    UserAbort,
}

/// 权限日志条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionLogEntry {
    /// 工具名称。
    pub tool_name: String,
    /// 决策。
    pub decision: PermissionEffect,
    /// 来源。
    pub source: PermissionSource,
    /// 时间戳（毫秒）。
    pub timestamp_ms: u64,
    /// 额外元数据。
    pub metadata: BTreeMap<String, String>,
}

/// 权限日志记录器。
#[derive(Debug, Clone, Default)]
pub struct PermissionLogger {
    /// 日志条目。
    entries: Vec<PermissionLogEntry>,
    /// 最大条目数。
    max_entries: usize,
}

impl PermissionLogger {
    /// 创建权限日志记录器。
    pub fn new(max_entries: usize) -> Self {
        Self {
            entries: Vec::new(),
            max_entries,
        }
    }

    /// 记录权限决策。
    pub fn log(
        &mut self,
        tool_name: impl Into<String>,
        decision: PermissionEffect,
        source: PermissionSource,
        timestamp_ms: u64,
    ) {
        let entry = PermissionLogEntry {
            tool_name: tool_name.into(),
            decision,
            source,
            timestamp_ms,
            metadata: BTreeMap::new(),
        };

        if self.max_entries > 0 && self.entries.len() >= self.max_entries {
            self.entries.remove(0);
        }
        self.entries.push(entry);
    }

    /// 记录带元数据的权限决策。
    pub fn log_with_metadata(
        &mut self,
        tool_name: impl Into<String>,
        decision: PermissionEffect,
        source: PermissionSource,
        timestamp_ms: u64,
        metadata: BTreeMap<String, String>,
    ) {
        let entry = PermissionLogEntry {
            tool_name: tool_name.into(),
            decision,
            source,
            timestamp_ms,
            metadata,
        };

        if self.max_entries > 0 && self.entries.len() >= self.max_entries {
            self.entries.remove(0);
        }
        self.entries.push(entry);
    }

    /// 获取所有日志条目。
    pub fn entries(&self) -> &[PermissionLogEntry] {
        &self.entries
    }

    /// 获取最近 N 条日志。
    pub fn recent(&self, n: usize) -> &[PermissionLogEntry] {
        let start = self.entries.len().saturating_sub(n);
        &self.entries[start..]
    }

    /// 按工具名称过滤。
    pub fn filter_by_tool(&self, tool_name: &str) -> Vec<&PermissionLogEntry> {
        self.entries
            .iter()
            .filter(|e| e.tool_name == tool_name)
            .collect()
    }

    /// 按决策过滤。
    pub fn filter_by_decision(&self, decision: PermissionEffect) -> Vec<&PermissionLogEntry> {
        self.entries
            .iter()
            .filter(|e| e.decision == decision)
            .collect()
    }

    /// 统计批准数。
    pub fn approval_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.decision == PermissionEffect::Allow)
            .count()
    }

    /// 统计拒绝数。
    pub fn rejection_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.decision == PermissionEffect::Deny)
            .count()
    }

    /// 统计各工具使用次数。
    pub fn tool_usage_counts(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for entry in &self.entries {
            *counts.entry(entry.tool_name.clone()).or_insert(0) += 1;
        }
        counts
    }

    /// 清空日志。
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// 日志条目数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logger_basic() {
        let mut logger = PermissionLogger::new(100);
        logger.log(
            "Read",
            PermissionEffect::Allow,
            PermissionSource::User { permanent: false },
            1000,
        );
        logger.log(
            "Write",
            PermissionEffect::Deny,
            PermissionSource::Config,
            2000,
        );
        assert_eq!(logger.len(), 2);
        assert_eq!(logger.approval_count(), 1);
        assert_eq!(logger.rejection_count(), 1);
    }

    #[test]
    fn logger_max_entries() {
        let mut logger = PermissionLogger::new(2);
        logger.log("a", PermissionEffect::Allow, PermissionSource::Config, 1);
        logger.log("b", PermissionEffect::Allow, PermissionSource::Config, 2);
        logger.log("c", PermissionEffect::Allow, PermissionSource::Config, 3);
        assert_eq!(logger.len(), 2);
        assert_eq!(logger.entries()[0].tool_name, "b");
    }

    #[test]
    fn logger_filter_by_tool() {
        let mut logger = PermissionLogger::new(100);
        logger.log("Read", PermissionEffect::Allow, PermissionSource::Config, 1);
        logger.log(
            "Write",
            PermissionEffect::Allow,
            PermissionSource::Config,
            2,
        );
        logger.log("Read", PermissionEffect::Deny, PermissionSource::Config, 3);
        let reads = logger.filter_by_tool("Read");
        assert_eq!(reads.len(), 2);
    }

    #[test]
    fn logger_tool_usage_counts() {
        let mut logger = PermissionLogger::new(100);
        logger.log("Read", PermissionEffect::Allow, PermissionSource::Config, 1);
        logger.log("Read", PermissionEffect::Allow, PermissionSource::Config, 2);
        logger.log(
            "Write",
            PermissionEffect::Allow,
            PermissionSource::Config,
            3,
        );
        let counts = logger.tool_usage_counts();
        assert_eq!(counts["Read"], 2);
        assert_eq!(counts["Write"], 1);
    }
}
