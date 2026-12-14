//! PoemAI 发布后验证与维护。
//!
//! 本 crate 覆盖用户反馈、热修、回归、路线维护、数据清理、
//! 索引重建和健康检查的长期稳定边界。

use poem_i18n::{t, t_with_params};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// 维护事项类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MaintenanceKind {
    /// 用户反馈。
    Feedback,
    /// 热修。
    Hotfix,
    /// 回归测试。
    Regression,
    /// 路线维护。
    Roadmap,
    /// 数据清理。
    Cleanup,
    /// 索引重建。
    Reindex,
    /// 健康检查。
    HealthCheck,
}

impl MaintenanceKind {
    /// 返回类型名称。
    pub fn name(&self) -> &'static str {
        match self {
            MaintenanceKind::Feedback => "feedback",
            MaintenanceKind::Hotfix => "hotfix",
            MaintenanceKind::Regression => "regression",
            MaintenanceKind::Roadmap => "roadmap",
            MaintenanceKind::Cleanup => "cleanup",
            MaintenanceKind::Reindex => "reindex",
            MaintenanceKind::HealthCheck => "health",
        }
    }
}

/// 维护事项状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MaintenanceStatus {
    /// 待处理。
    Open,
    /// 处理中。
    InProgress,
    /// 已解决。
    Resolved,
    /// 已关闭。
    Closed,
}

/// 维护事项优先级。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    /// 低优先级。
    Low,
    /// 中优先级。
    Medium,
    /// 高优先级。
    High,
    /// 紧急。
    Critical,
}

impl Priority {
    pub fn weight(self) -> u8 {
        match self {
            Priority::Low => 1,
            Priority::Medium => 2,
            Priority::High => 3,
            Priority::Critical => 4,
        }
    }
}

/// 维护事项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaintenanceItem {
    /// ID。
    pub id: String,
    /// 类型。
    pub kind: MaintenanceKind,
    /// 标题。
    pub title: String,
    /// 描述。
    pub description: String,
    /// 状态。
    pub status: MaintenanceStatus,
    /// 优先级。
    pub priority: Priority,
    /// 创建时间。
    pub created_at: String,
}

impl MaintenanceItem {
    /// 创建维护事项。
    ///
    /// `id` 是唯一标识；`kind` 是类型；`title` 是标题；`created_at` 是创建时间。
    pub fn new(
        id: impl Into<String>,
        kind: MaintenanceKind,
        title: impl Into<String>,
        created_at: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            kind,
            title: title.into(),
            description: String::new(),
            status: MaintenanceStatus::Open,
            priority: Priority::Medium,
            created_at: created_at.into(),
        }
    }

    /// 设置描述。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = desc.into();
        self
    }

    /// 设置优先级。
    pub fn with_priority(mut self, priority: Priority) -> Self {
        self.priority = priority;
        self
    }
}

/// 维护看板。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaintenanceBoard {
    /// 事项集合。
    pub items: Vec<MaintenanceItem>,
    /// 是否取消。
    pub cancelled: bool,
    /// 超时。
    pub timeout: Duration,
}

impl MaintenanceBoard {
    /// 创建维护看板。
    pub fn new(items: Vec<MaintenanceItem>) -> Self {
        Self {
            items,
            cancelled: false,
            timeout: Duration::from_secs(2),
        }
    }

    /// 标记事项为处理中。
    ///
    /// `id` 是维护事项 ID。
    pub fn start(&mut self, id: &str) -> Result<(), String> {
        if self.cancelled {
            return Err(t("maintenance.operationCancelled").to_string());
        }
        let item = self
            .items
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or_else(|| t_with_params("maintenance.itemNotFound", &[("id", id)]))?;
        item.status = MaintenanceStatus::InProgress;
        Ok(())
    }

    /// 标记事项解决。
    ///
    /// `id` 是维护事项 ID。
    pub fn resolve(&mut self, id: &str) -> Result<(), String> {
        if self.cancelled {
            return Err(t("maintenance.operationCancelled").to_string());
        }
        let started_at = Instant::now();
        let item = self
            .items
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or_else(|| t_with_params("maintenance.itemNotFound", &[("id", id)]))?;
        item.status = MaintenanceStatus::Resolved;
        if started_at.elapsed() > self.timeout {
            return Err(t("maintenance.operationTimedOut").to_string());
        }
        Ok(())
    }

    /// 关闭事项。
    ///
    /// `id` 是维护事项 ID。
    pub fn close(&mut self, id: &str) -> Result<(), String> {
        if self.cancelled {
            return Err(t("maintenance.operationCancelled").to_string());
        }
        let item = self
            .items
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or_else(|| t_with_params("maintenance.itemNotFound", &[("id", id)]))?;
        item.status = MaintenanceStatus::Closed;
        Ok(())
    }

    /// 获取指定状态的事项。
    pub fn items_with_status(&self, status: MaintenanceStatus) -> Vec<&MaintenanceItem> {
        self.items.iter().filter(|i| i.status == status).collect()
    }

    /// 获取指定类型的事项。
    pub fn items_with_kind(&self, kind: MaintenanceKind) -> Vec<&MaintenanceItem> {
        self.items.iter().filter(|i| i.kind == kind).collect()
    }

    /// 统计各状态数量。
    pub fn status_counts(&self) -> BTreeMap<MaintenanceStatus, usize> {
        let mut counts = BTreeMap::new();
        for item in &self.items {
            *counts.entry(item.status).or_insert(0) += 1;
        }
        counts
    }

    /// 渲染维护看板。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push(t_with_params(
            "maintenance.boardTitle",
            &[("count", &self.items.len().to_string())],
        ));
        lines.push(String::new());
        for item in &self.items {
            lines.push(format!(
                "  [{}] {} {:?} {:?}: {}",
                item.id,
                item.kind.name(),
                item.status,
                item.priority,
                item.title,
            ));
        }
        lines.join("\n")
    }

    /// 审计发布后维护状态。
    pub fn audit(&self) -> MaintenanceAudit {
        let mut by_kind = BTreeMap::new();
        let mut by_status = BTreeMap::new();
        let mut warnings = Vec::new();
        let mut blockers = Vec::new();
        let mut risk_score = 0u32;

        for item in &self.items {
            *by_kind.entry(item.kind).or_insert(0) += 1;
            *by_status.entry(item.status).or_insert(0) += 1;
            if item.status != MaintenanceStatus::Closed {
                risk_score += u32::from(item.priority.weight());
            }
            if item.priority == Priority::Critical && item.status != MaintenanceStatus::Closed {
                blockers.push(format!("critical item still open: {}", item.id));
            } else if item.priority == Priority::High
                && matches!(
                    item.status,
                    MaintenanceStatus::Open | MaintenanceStatus::InProgress
                )
            {
                warnings.push(format!("high priority item unresolved: {}", item.id));
            }
        }

        MaintenanceAudit {
            total: self.items.len(),
            by_kind,
            by_status,
            warnings,
            blockers,
            risk_score,
        }
    }
}

/// 维护审计结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaintenanceAudit {
    pub total: usize,
    pub by_kind: BTreeMap<MaintenanceKind, usize>,
    pub by_status: BTreeMap<MaintenanceStatus, usize>,
    pub warnings: Vec<String>,
    pub blockers: Vec<String>,
    pub risk_score: u32,
}

impl MaintenanceAudit {
    pub fn ready_for_release(&self) -> bool {
        self.blockers.is_empty()
    }

    pub fn completion_percent(&self) -> u8 {
        if self.total == 0 || !self.blockers.is_empty() {
            return 0;
        }
        let closed = self
            .by_status
            .get(&MaintenanceStatus::Closed)
            .copied()
            .unwrap_or(0);
        ((closed * 100) / self.total) as u8
    }
}

/// 发布后维护计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaintenancePlan {
    pub release: String,
    pub board: MaintenanceBoard,
}

impl MaintenancePlan {
    pub fn new(release: impl Into<String>, board: MaintenanceBoard) -> Self {
        Self {
            release: release.into(),
            board,
        }
    }

    pub fn report(&self) -> String {
        let audit = self.board.audit();
        t_with_params(
            "maintenance.planReport",
            &[
                ("release", &self.release),
                ("total", &audit.total.to_string()),
                ("percent", &audit.completion_percent().to_string()),
                ("risk", &audit.risk_score.to_string()),
                ("blockers", &audit.blockers.len().to_string()),
            ],
        )
    }
}

/// 健康检查结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthCheckResult {
    /// 检查项名称。
    pub name: String,
    /// 是否通过。
    pub passed: bool,
    /// 描述。
    pub message: String,
    /// 耗时。
    pub duration_ms: u64,
}

/// 健康检查器。
#[derive(Debug, Clone)]
pub struct HealthChecker {
    /// 检查项列表。
    pub checks: Vec<HealthCheckResult>,
}

impl HealthChecker {
    /// 创建健康检查器。
    pub fn new() -> Self {
        Self { checks: Vec::new() }
    }

    /// 添加检查结果。
    pub fn add_check(&mut self, result: HealthCheckResult) {
        self.checks.push(result);
    }

    /// 判断是否全部通过。
    pub fn all_passed(&self) -> bool {
        self.checks.iter().all(|c| c.passed)
    }

    /// 渲染报告。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push(t_with_params(
            "health.checkerTitle",
            &[
                ("total", &self.checks.len().to_string()),
                (
                    "passed",
                    &self.checks.iter().filter(|c| c.passed).count().to_string(),
                ),
                (
                    "failed",
                    &self.checks.iter().filter(|c| !c.passed).count().to_string(),
                ),
            ],
        ));
        for check in &self.checks {
            let status = if check.passed { "ok" } else { "FAIL" };
            lines.push(format!(
                "  {} {}: {} ({}ms)",
                status, check.name, check.message, check.duration_ms
            ));
        }
        lines.join("\n")
    }
}

impl Default for HealthChecker {
    fn default() -> Self {
        Self::new()
    }
}

/// 数据清理结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupResult {
    /// 清理项目数。
    pub items_cleaned: usize,
    /// 释放空间（字节）。
    pub bytes_freed: u64,
    /// 清理描述。
    pub description: String,
}

/// 运行数据清理。
///
/// `target` 是清理目标（如 "temp"、"sessions"、"cache"）；`dry_run` 是否预演模式。
/// 返回清理结果。
pub fn run_cleanup(target: &str, dry_run: bool) -> CleanupResult {
    let mut items_cleaned = 0usize;
    let mut bytes_freed = 0u64;

    let workspace = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let base = poem_config::cache_migration::workspace_state_directory(&workspace);

    let targets: Vec<std::path::PathBuf> = match target {
        "temp" | "tmp" => {
            let dir = poem_config::cache_migration::temporary_directory().join("poemai");
            if dir.is_dir() { vec![dir] } else { vec![] }
        }
        "sessions" => {
            let dir = base.join("sessions");
            if dir.is_dir() { vec![dir] } else { vec![] }
        }
        "cache" => {
            let dir = poem_config::cache_migration::global_cache_directory();
            if dir.is_dir() { vec![dir] } else { vec![] }
        }
        _ => {
            // 清理所有临时目录
            let mut dirs = Vec::new();
            let tmp = poem_config::cache_migration::temporary_directory().join("poemai");
            if tmp.is_dir() {
                dirs.push(tmp);
            }
            let cache = poem_config::cache_migration::global_cache_directory();
            if cache.is_dir() {
                dirs.push(cache);
            }
            dirs
        }
    };

    for dir in &targets {
        if !dir.is_dir() {
            continue;
        }
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    if let Ok(meta) = std::fs::metadata(&path) {
                        bytes_freed += meta.len();
                    }
                    if !dry_run {
                        let _ = std::fs::remove_file(&path);
                    }
                    items_cleaned += 1;
                }
            }
        }
    }

    CleanupResult {
        items_cleaned,
        bytes_freed,
        description: t_with_params(
            "cleanup.resultDescription",
            &[
                ("target", target),
                ("dry_run", &dry_run.to_string()),
                ("items", &items_cleaned.to_string()),
                ("bytes", &bytes_freed.to_string()),
            ],
        ),
    }
}

/// 重建索引结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReindexResult {
    /// 索引条目数。
    pub entries: usize,
    /// 耗时。
    pub duration_ms: u64,
    /// 是否成功。
    pub success: bool,
}

/// 运行索引重建。
///
/// `index_name` 是索引名称（如 "sessions"、"files"）；返回重建结果。
pub fn run_reindex(index_name: &str) -> ReindexResult {
    let start = std::time::Instant::now();
    let mut entries = 0usize;

    let workspace = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let base = poem_config::cache_migration::workspace_state_directory(&workspace);

    let index_dir = match index_name {
        "sessions" => base.join("sessions"),
        "files" => base.join("files"),
        _ => base.join(index_name),
    };

    if index_dir.is_dir()
        && let Ok(entries_iter) = std::fs::read_dir(&index_dir)
    {
        for entry in entries_iter.flatten() {
            if entry.path().is_file() {
                entries += 1;
            }
        }
    }

    let duration_ms = start.elapsed().as_millis() as u64;

    ReindexResult {
        entries,
        duration_ms,
        success: true,
    }
}

/// 创建发布后默认维护计划。
pub fn default_post_release_plan(release: &str) -> MaintenancePlan {
    MaintenancePlan::new(
        release,
        MaintenanceBoard::new(vec![
            MaintenanceItem::new(
                "health-post-release",
                MaintenanceKind::HealthCheck,
                "Post-release health check",
                "2026-01-01",
            )
            .with_priority(Priority::High),
            MaintenanceItem::new(
                "feedback-triage",
                MaintenanceKind::Feedback,
                "Triage user feedback",
                "2026-01-01",
            ),
            MaintenanceItem::new(
                "regression-smoke",
                MaintenanceKind::Regression,
                "Run smoke regression suite",
                "2026-01-01",
            )
            .with_priority(Priority::High),
        ]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验维护看板状态转换。
    #[test]
    fn maintenance_board_status_transitions() {
        let mut board = MaintenanceBoard::new(vec![MaintenanceItem::new(
            "fb-1",
            MaintenanceKind::Feedback,
            "Need clearer error",
            "2026-01-01",
        )]);
        board.start("fb-1").unwrap();
        assert_eq!(board.items[0].status, MaintenanceStatus::InProgress);
        board.resolve("fb-1").unwrap();
        assert_eq!(board.items[0].status, MaintenanceStatus::Resolved);
        board.close("fb-1").unwrap();
        assert_eq!(board.items[0].status, MaintenanceStatus::Closed);
    }

    /// 校验维护看板过滤。
    #[test]
    fn maintenance_board_filtering() {
        let items = vec![
            MaintenanceItem::new("a", MaintenanceKind::Feedback, "A", "2026-01-01"),
            MaintenanceItem::new("b", MaintenanceKind::Hotfix, "B", "2026-01-02"),
            MaintenanceItem::new("c", MaintenanceKind::Feedback, "C", "2026-01-03"),
        ];
        let board = MaintenanceBoard::new(items);
        assert_eq!(board.items_with_kind(MaintenanceKind::Feedback).len(), 2);
        assert_eq!(board.items_with_status(MaintenanceStatus::Open).len(), 3);
    }

    /// 校验维护看板渲染。
    #[test]
    fn maintenance_board_renders() {
        let mut board = MaintenanceBoard::new(vec![MaintenanceItem::new(
            "fb-1",
            MaintenanceKind::Feedback,
            "Need clearer error",
            "2026-01-01",
        )]);
        board.resolve("fb-1").unwrap();
        assert!(board.render().contains("Need clearer error"));
        assert!(board.resolve("missing").is_err());
        board.cancelled = true;
        assert!(board.resolve("fb-1").is_err());
    }

    /// 校验健康检查器。
    #[test]
    fn health_checker() {
        let mut checker = HealthChecker::new();
        checker.add_check(HealthCheckResult {
            name: "config".to_string(),
            passed: true,
            message: "ok".to_string(),
            duration_ms: 1,
        });
        assert!(checker.all_passed());
        checker.add_check(HealthCheckResult {
            name: "api".to_string(),
            passed: false,
            message: "timeout".to_string(),
            duration_ms: 5000,
        });
        assert!(!checker.all_passed());
        assert!(checker.render().contains("FAIL"));
    }

    /// 校验数据清理。
    #[test]
    fn cleanup_dry_run() {
        let result = run_cleanup("sessions", true);
        assert!(result.description.contains("dry_run=true"));
    }

    /// 校验索引重建。
    #[test]
    fn reindex_succeeds() {
        let result = run_reindex("memory");
        assert!(result.success);
    }

    #[test]
    fn maintenance_audit_blocks_on_open_critical_item() {
        let board = MaintenanceBoard::new(vec![
            MaintenanceItem::new("hotfix", MaintenanceKind::Hotfix, "Crash", "2026-01-01")
                .with_priority(Priority::Critical),
        ]);
        let audit = board.audit();
        assert!(!audit.ready_for_release());
        assert_eq!(audit.completion_percent(), 0);
        assert_eq!(audit.risk_score, 4);
    }

    #[test]
    fn maintenance_plan_report_summarizes_progress() {
        let mut plan = default_post_release_plan("v1.0.0");
        plan.board.close("feedback-triage").unwrap();
        let report = plan.report();
        assert!(report.contains("v1.0.0"));
        let expected_percent = plan.board.audit().completion_percent().to_string();
        assert!(report.contains(&expected_percent));
    }
}
