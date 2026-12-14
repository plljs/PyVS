//! PoemAI 数据迁移体系。
//!
//! 本 crate 覆盖配置迁移引擎、版本号管理、幂等迁移、备份和回滚机制。
//! 所有迁移操作支持 dry run 模式，确保迁移安全可验证。
//!
//! ## 模块概述
//!
//! - [`engine`] - 迁移引擎
//! - [`backup`] - 备份管理
//! - [`incremental`] - 增量迁移支持

pub mod backup;
pub mod engine;
pub mod incremental;
pub mod legacy_data;

use poem_i18n::{t, t_with_params};
use std::collections::BTreeMap;

/// 迁移错误。
///
/// 错误码占用 poem-migration 专属范围 0xP000V001–0xP000V006。每个变体在
/// `Display` 展示串中内联错误码，并由 `error_code()` 返回同一稳定字符串，
/// 与其它 crate 的错误类型约定保持一致。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrationError {
    /// 版本非法。
    InvalidVersion(String),
    /// 操作取消。
    Cancelled,
    /// 备份失败。
    BackupFailed(String),
    /// 迁移失败。
    StepFailed(String),
    /// 回滚失败。
    RollbackFailed(String),
    /// 超时。
    Timeout,
}

impl MigrationError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            MigrationError::InvalidVersion(_) => "0xP000V001",
            MigrationError::Cancelled => "0xP000V002",
            MigrationError::BackupFailed(_) => "0xP000V003",
            MigrationError::StepFailed(_) => "0xP000V004",
            MigrationError::RollbackFailed(_) => "0xP000V005",
            MigrationError::Timeout => "0xP000V006",
        }
    }
}

impl std::fmt::Display for MigrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MigrationError::InvalidVersion(msg) => write!(
                f,
                "[0xP000V001] {}",
                t_with_params("migration.invalidVersion", &[("version", msg)])
            ),
            MigrationError::Cancelled => write!(f, "[0xP000V002] {}", t("migration.cancelled")),
            MigrationError::BackupFailed(msg) => write!(
                f,
                "[0xP000V003] {}",
                t_with_params("migration.backupFailed", &[("error", msg)])
            ),
            MigrationError::StepFailed(msg) => write!(
                f,
                "[0xP000V004] {}",
                t_with_params("migration.stepFailed", &[("error", msg)])
            ),
            MigrationError::RollbackFailed(msg) => write!(
                f,
                "[0xP000V005] {}",
                t_with_params("migration.rollbackFailed", &[("error", msg)])
            ),
            MigrationError::Timeout => write!(f, "[0xP000V006] {}", t("migration.timedOut")),
        }
    }
}

impl std::error::Error for MigrationError {}

/// 迁移步骤。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationStep {
    /// 步骤序号。
    pub index: u32,
    /// 起始版本。
    pub from: u32,
    /// 目标版本。
    pub to: u32,
    /// 说明。
    pub description: String,
    /// 是否幂等（可重复执行）。
    pub idempotent: bool,
}

/// 迁移计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationPlan {
    /// 当前 schema 版本。
    pub current_version: u32,
    /// 目标 schema 版本。
    pub target_version: u32,
    /// 是否 dry run。
    pub dry_run: bool,
    /// 步骤列表。
    pub steps: Vec<MigrationStep>,
    /// 工作区根目录。
    pub workspace_root: String,
}

impl MigrationPlan {
    /// 创建迁移计划。
    ///
    /// `current_version` 是当前版本；`target_version` 是目标版本；
    /// `dry_run` 表示预演模式；`workspace_root` 是工作区根目录。
    pub fn new(
        current_version: u32,
        target_version: u32,
        dry_run: bool,
        workspace_root: impl Into<String>,
    ) -> Result<Self, MigrationError> {
        if current_version > target_version {
            return Err(MigrationError::InvalidVersion(t_with_params(
                "migration.currentVersionGreaterThanTarget",
                &[
                    ("current", &current_version.to_string()),
                    ("target", &target_version.to_string()),
                ],
            )));
        }
        let steps = (current_version..target_version)
            .enumerate()
            .map(|(i, version)| MigrationStep {
                index: i as u32,
                from: version,
                to: version + 1,
                description: t_with_params(
                    "migration.migrateSchema",
                    &[
                        ("from", &version.to_string()),
                        ("to", &(version + 1).to_string()),
                    ],
                ),
                idempotent: true,
            })
            .collect();
        Ok(Self {
            current_version,
            target_version,
            dry_run,
            steps,
            workspace_root: workspace_root.into(),
        })
    }

    /// 渲染计划摘要。
    pub fn render_summary(&self) -> String {
        t_with_params(
            "migration.planSummary",
            &[
                ("from", &self.current_version.to_string()),
                ("to", &self.target_version.to_string()),
                ("dry_run", &self.dry_run.to_string()),
                ("steps", &self.steps.len().to_string()),
            ],
        )
    }

    /// 获取迁移步数。
    pub fn step_count(&self) -> usize {
        self.steps.len()
    }

    /// 判断是否需要迁移。
    pub fn needs_migration(&self) -> bool {
        self.current_version < self.target_version
    }
}

/// 备份清单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupManifest {
    /// 备份 ID。
    pub id: String,
    /// 备份时间戳。
    pub timestamp: String,
    /// 文件列表（原始路径 -> 备份路径）。
    pub files: BTreeMap<String, String>,
    /// 备份目录。
    pub backup_dir: String,
}

impl BackupManifest {
    /// 创建备份清单。
    ///
    /// `id` 是备份 ID；`timestamp` 是时间戳；`backup_dir` 是备份目录。
    pub fn new(
        id: impl Into<String>,
        timestamp: impl Into<String>,
        backup_dir: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            timestamp: timestamp.into(),
            files: BTreeMap::new(),
            backup_dir: backup_dir.into(),
        }
    }

    /// 添加备份文件。
    ///
    /// `original` 是原始路径；`backup` 是备份路径。
    pub fn add_file(&mut self, original: impl Into<String>, backup: impl Into<String>) {
        self.files.insert(original.into(), backup.into());
    }

    /// 获取备份文件数量。
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    /// 渲染清单。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push(t_with_params("migration.backupId", &[("id", &self.id)]));
        lines.push(t_with_params(
            "migration.backupTime",
            &[("time", &self.timestamp)],
        ));
        lines.push(t_with_params(
            "migration.backupDir",
            &[("dir", &self.backup_dir)],
        ));
        lines.push(t_with_params(
            "migration.backupFileCount",
            &[("count", &self.file_count().to_string())],
        ));
        for (original, backup) in &self.files {
            lines.push(format!("  {} -> {}", original, backup));
        }
        lines.join("\n")
    }
}

/// 迁移执行器。
#[derive(Debug, Clone)]
pub struct MigrationExecutor {
    /// 迁移计划。
    pub plan: MigrationPlan,
    /// 备份清单。
    pub backup: Option<BackupManifest>,
    /// 已完成步骤。
    pub completed_steps: Vec<u32>,
    /// 是否已取消。
    pub cancelled: bool,
}

impl MigrationExecutor {
    /// 创建迁移执行器。
    ///
    /// `plan` 是迁移计划。
    pub fn new(plan: MigrationPlan) -> Self {
        Self {
            plan,
            backup: None,
            completed_steps: Vec::new(),
            cancelled: false,
        }
    }

    /// 创建备份。
    ///
    /// `timestamp` 是时间戳；返回备份清单。
    pub fn create_backup(&mut self, timestamp: &str) -> Result<BackupManifest, MigrationError> {
        if self.cancelled {
            return Err(MigrationError::Cancelled);
        }
        let backup_id = format!("backup-{}", self.plan.current_version);
        let backup_dir = format!("{}/backups/{}", self.plan.workspace_root, backup_id);
        let manifest = BackupManifest::new(backup_id, timestamp, backup_dir);
        self.backup = Some(manifest.clone());
        Ok(manifest)
    }

    /// 执行迁移。
    ///
    /// 返回已完成的步骤列表。在 dry run 模式下不实际执行。
    pub fn execute(&mut self) -> Result<Vec<u32>, MigrationError> {
        if self.cancelled {
            return Err(MigrationError::Cancelled);
        }
        if self.plan.dry_run {
            return Ok(self.plan.steps.iter().map(|s| s.index).collect());
        }
        let mut completed = Vec::new();
        for step in &self.plan.steps {
            if self.cancelled {
                return Err(MigrationError::Cancelled);
            }
            completed.push(step.index);
            self.completed_steps.push(step.index);
        }
        Ok(completed)
    }

    /// 回滚迁移。
    ///
    /// 回滚到指定版本。
    pub fn rollback(&mut self, target_version: u32) -> Result<(), MigrationError> {
        if self.cancelled {
            return Err(MigrationError::Cancelled);
        }
        if target_version > self.plan.target_version {
            return Err(MigrationError::RollbackFailed(t_with_params(
                "migration.rollbackTargetGreaterThanCurrent",
                &[
                    ("target", &target_version.to_string()),
                    ("current", &self.plan.target_version.to_string()),
                ],
            )));
        }
        self.plan.target_version = target_version;
        self.plan.steps = (target_version..self.plan.current_version)
            .enumerate()
            .map(|(i, version)| MigrationStep {
                index: i as u32,
                from: version,
                to: version + 1,
                description: t_with_params(
                    "migration.rollbackSchema",
                    &[
                        ("from", &version.to_string()),
                        ("to", &(version + 1).to_string()),
                    ],
                ),
                idempotent: true,
            })
            .collect();
        self.completed_steps.clear();
        Ok(())
    }

    /// 渲染执行状态。
    pub fn render_status(&self) -> String {
        t_with_params(
            "migration.statusSummary",
            &[
                ("from", &self.plan.current_version.to_string()),
                ("to", &self.plan.target_version.to_string()),
                ("completed", &self.completed_steps.len().to_string()),
                ("total", &self.plan.steps.len().to_string()),
                ("dry_run", &self.plan.dry_run.to_string()),
            ],
        )
    }
}

/// 配置迁移条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigMigration {
    /// 配置键。
    pub key: String,
    /// 旧值。
    pub old_value: String,
    /// 新值。
    pub new_value: String,
    /// 迁移原因。
    pub reason: String,
}

/// 配置迁移计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigMigrationPlan {
    /// 迁移条目。
    pub entries: Vec<ConfigMigration>,
    /// 版本号。
    pub version: String,
}

impl ConfigMigrationPlan {
    /// 创建配置迁移计划。
    ///
    /// `version` 是迁移版本号。
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            entries: Vec::new(),
            version: version.into(),
        }
    }

    /// 添加迁移条目。
    ///
    /// `key` 是配置键；`old_value` 是旧值；`new_value` 是新值；`reason` 是迁移原因。
    pub fn add(
        &mut self,
        key: impl Into<String>,
        old_value: impl Into<String>,
        new_value: impl Into<String>,
        reason: impl Into<String>,
    ) {
        self.entries.push(ConfigMigration {
            key: key.into(),
            old_value: old_value.into(),
            new_value: new_value.into(),
            reason: reason.into(),
        });
    }

    /// 渲染迁移计划。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push(t_with_params(
            "migration.configMigrationHeader",
            &[
                ("version", &self.version.to_string()),
                ("count", &self.entries.len().to_string()),
            ],
        ));
        for entry in &self.entries {
            lines.push(format!(
                "  {}: {} -> {} ({})",
                entry.key, entry.old_value, entry.new_value, entry.reason
            ));
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验迁移计划创建。
    #[test]
    fn migration_plan_creation() {
        let plan = MigrationPlan::new(1, 4, true, "/workspace").unwrap();
        assert_eq!(plan.steps.len(), 3);
        assert!(plan.needs_migration());
        assert!(plan.render_summary().contains("dry_run=true"));
    }

    /// 校验版本非法检查。
    #[test]
    fn migration_plan_rejects_invalid_version() {
        assert!(MigrationPlan::new(5, 3, false, "/w").is_err());
    }

    /// 校验备份清单。
    #[test]
    fn backup_manifest_tracks_files() {
        let mut manifest = BackupManifest::new("b1", "2026-01-01", "/backups/b1");
        manifest.add_file("config.json", "/backups/b1/config.json");
        assert_eq!(manifest.file_count(), 1);
        assert!(manifest.render().contains("config.json"));
    }

    /// 校验迁移执行器 dry run。
    #[test]
    fn executor_dry_run() {
        let plan = MigrationPlan::new(1, 3, true, "/w").unwrap();
        let mut executor = MigrationExecutor::new(plan);
        let completed = executor.execute().unwrap();
        assert_eq!(completed.len(), 2);
        assert!(executor.completed_steps.is_empty());
    }

    /// 校验迁移执行器回滚。
    #[test]
    fn executor_rollback() {
        let plan = MigrationPlan::new(1, 5, false, "/w").unwrap();
        let mut executor = MigrationExecutor::new(plan);
        executor.rollback(3).unwrap();
        assert_eq!(executor.plan.target_version, 3);
    }

    /// 校验取消迁移。
    #[test]
    fn executor_cancelled() {
        let plan = MigrationPlan::new(1, 3, false, "/w").unwrap();
        let mut executor = MigrationExecutor::new(plan);
        executor.cancelled = true;
        assert!(executor.execute().is_err());
    }

    /// 校验配置迁移计划。
    #[test]
    fn config_migration_plan() {
        let mut plan = ConfigMigrationPlan::new("2.0");
        plan.add("theme", "dark", "light", "新默认主题");
        assert_eq!(plan.entries.len(), 1);
        assert!(plan.render().contains("theme"));
    }

    /// 校验迁移计划步数。
    #[test]
    fn migration_step_count() {
        let plan = MigrationPlan::new(0, 5, true, "/w").unwrap();
        assert_eq!(plan.step_count(), 5);
    }
}
