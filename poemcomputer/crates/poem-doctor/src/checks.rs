//! Doctor 诊断检查项定义。
//!
//! 本模块定义所有诊断检查的 trait 和通用检查逻辑。

use crate::{DoctorCheck, DoctorStatus};

/// 诊断检查 trait。
///
/// 所有检查项必须实现此 trait。
pub trait DiagnosticCheck {
    /// 检查名称。
    fn name(&self) -> &str;

    /// 检查类别。
    fn category(&self) -> &str;

    /// 执行检查，返回检查结果。
    fn run(&self) -> DoctorCheck;
}

/// 检查项注册表。
///
/// 管理所有已注册的诊断检查项。
pub struct CheckRegistry {
    /// 已注册的检查项。
    checks: Vec<Box<dyn DiagnosticCheck>>,
}

impl CheckRegistry {
    /// 创建空注册表。
    pub fn new() -> Self {
        Self { checks: Vec::new() }
    }

    /// 注册检查项。
    ///
    /// `check` 是要注册的检查项。
    pub fn register(&mut self, check: Box<dyn DiagnosticCheck>) {
        self.checks.push(check);
    }

    /// 执行所有检查项。
    ///
    /// 返回所有检查结果。
    pub fn run_all(&self) -> Vec<DoctorCheck> {
        self.checks.iter().map(|c| c.run()).collect()
    }

    /// 获取检查项数量。
    pub fn count(&self) -> usize {
        self.checks.len()
    }
}

impl Default for CheckRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// 检查结果汇总。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckSummary {
    /// 总检查数。
    pub total: usize,
    /// 通过数。
    pub passed: usize,
    /// 警告数。
    pub warnings: usize,
    /// 失败数。
    pub errors: usize,
    /// 跳过数。
    pub skipped: usize,
}

impl CheckSummary {
    /// 从检查结果列表创建汇总。
    ///
    /// `checks` 是检查结果列表。
    pub fn from_checks(checks: &[DoctorCheck]) -> Self {
        Self {
            total: checks.len(),
            passed: checks
                .iter()
                .filter(|c| c.status == DoctorStatus::Ok)
                .count(),
            warnings: checks
                .iter()
                .filter(|c| c.status == DoctorStatus::Warn)
                .count(),
            errors: checks
                .iter()
                .filter(|c| c.status == DoctorStatus::Error)
                .count(),
            skipped: checks
                .iter()
                .filter(|c| c.status == DoctorStatus::Skipped)
                .count(),
        }
    }

    /// 判断是否全部通过（无错误）。
    pub fn is_healthy(&self) -> bool {
        self.errors == 0
    }

    /// 渲染为一行摘要。
    pub fn render_one_line(&self) -> String {
        format!(
            "{} checks: {} passed, {} warnings, {} errors, {} skipped",
            self.total, self.passed, self.warnings, self.errors, self.skipped
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验检查汇总统计。
    #[test]
    fn check_summary_counts() {
        let checks = vec![
            DoctorCheck::new("a", "a1", DoctorStatus::Ok, "ok"),
            DoctorCheck::new("a", "a2", DoctorStatus::Warn, "warn"),
            DoctorCheck::new("b", "b1", DoctorStatus::Error, "err"),
            DoctorCheck::new("b", "b2", DoctorStatus::Skipped, "skip"),
        ];
        let summary = CheckSummary::from_checks(&checks);
        assert_eq!(summary.total, 4);
        assert_eq!(summary.passed, 1);
        assert_eq!(summary.warnings, 1);
        assert_eq!(summary.errors, 1);
        assert_eq!(summary.skipped, 1);
        assert!(!summary.is_healthy());
    }

    /// 校验健康判断。
    #[test]
    fn check_summary_healthy() {
        let checks = vec![
            DoctorCheck::new("a", "a1", DoctorStatus::Ok, "ok"),
            DoctorCheck::new("a", "a2", DoctorStatus::Warn, "warn"),
        ];
        let summary = CheckSummary::from_checks(&checks);
        assert!(summary.is_healthy());
    }

    /// 校验注册表。
    #[test]
    fn check_registry_runs_all() {
        let registry = CheckRegistry::new();
        assert_eq!(registry.count(), 0);
        assert!(registry.run_all().is_empty());
    }
}
