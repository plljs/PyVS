//! 备份模块。
//!
//! 迁移前备份原文件。

use crate::{BackupManifest, MigrationError};
use poem_i18n::{t, t_with_params};
use std::path::{Path, PathBuf};

/// 备份管理器。
///
/// 负责创建和管理迁移备份。
pub struct BackupManager {
    /// 备份目录。
    backup_dir: PathBuf,
    /// 是否预演模式。
    dry_run: bool,
}

impl BackupManager {
    /// 创建备份管理器。
    ///
    /// `backup_dir` 是备份目录；`dry_run` 是否预演模式。
    pub fn new(backup_dir: impl Into<PathBuf>, dry_run: bool) -> Self {
        Self {
            backup_dir: backup_dir.into(),
            dry_run,
        }
    }

    /// 备份单个文件。
    ///
    /// `source` 是源文件路径；返回备份路径。
    pub fn backup_file(&self, source: &str) -> Result<String, MigrationError> {
        let source_path = Path::new(source);
        if !source_path.exists() {
            return Err(MigrationError::BackupFailed(format!(
                "源文件不存在: {}",
                source
            )));
        }

        let filename = source_path.file_name().ok_or_else(|| {
            MigrationError::BackupFailed(t("migration.backup.filenameUnavailable"))
        })?;
        let backup_path = self.backup_dir.join(filename);

        if self.dry_run {
            return Ok(backup_path.to_string_lossy().to_string());
        }

        // 创建备份目录
        std::fs::create_dir_all(&self.backup_dir).map_err(|e| {
            MigrationError::BackupFailed(t_with_params(
                "migration.cannotCreateBackupDir",
                &[("error", &e.to_string())],
            ))
        })?;

        // 复制文件
        std::fs::copy(source_path, &backup_path).map_err(|e| {
            MigrationError::BackupFailed(t_with_params(
                "migration.backupFileFailed",
                &[("error", &e.to_string())],
            ))
        })?;

        Ok(backup_path.to_string_lossy().to_string())
    }

    /// 备份多个文件。
    ///
    /// `sources` 是源文件路径列表；返回备份清单。
    pub fn backup_files(&self, sources: &[&str]) -> Result<BackupManifest, MigrationError> {
        let timestamp = current_timestamp();
        let backup_id = format!("backup-{}", timestamp);
        let mut manifest = BackupManifest::new(
            &backup_id,
            &timestamp,
            self.backup_dir.to_string_lossy().to_string(),
        );

        for source in sources {
            let backup_path = self.backup_file(source)?;
            manifest.add_file(*source, backup_path);
        }

        Ok(manifest)
    }

    /// 获取备份目录。
    pub fn backup_dir(&self) -> &Path {
        &self.backup_dir
    }
}

/// 获取当前时间戳。
fn current_timestamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}", now.as_secs())
}

/// 检查备份是否存在。
pub fn backup_exists(backup_path: &str) -> bool {
    Path::new(backup_path).exists()
}

/// 从备份恢复文件。
///
/// `backup_path` 是备份文件路径；`target` 是恢复目标路径。
pub fn restore_from_backup(backup_path: &str, target: &str) -> Result<(), MigrationError> {
    let source = Path::new(backup_path);
    if !source.exists() {
        return Err(MigrationError::BackupFailed(format!(
            "备份文件不存在: {}",
            backup_path
        )));
    }

    std::fs::copy(source, target).map_err(|e| {
        MigrationError::BackupFailed(t_with_params(
            "migration.restoreFileFailed",
            &[("error", &e.to_string())],
        ))
    })?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验备份管理器创建。
    #[test]
    fn backup_manager_creation() {
        let manager = BackupManager::new("/tmp/backups", false);
        assert_eq!(manager.backup_dir().to_string_lossy(), "/tmp/backups");
    }

    /// 校验备份清单。
    #[test]
    fn backup_manifest() {
        let mut manifest = BackupManifest::new("test", "1234567890", "/backups");
        manifest.add_file("config.json", "/backups/config.json");
        assert_eq!(manifest.file_count(), 1);
    }

    /// 校验备份存在检查。
    #[test]
    fn backup_exists_check() {
        // 不存在的路径应该返回 false
        assert!(!backup_exists("/nonexistent/path/file.bak"));
    }

    /// 校验时间戳生成。
    #[test]
    fn timestamp_generation() {
        let ts = current_timestamp();
        assert!(!ts.is_empty());
        // 应该是数字
        assert!(ts.chars().all(|c| c.is_ascii_digit()));
    }
}
