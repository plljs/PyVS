//! JSONL 到 SQLite 的迁移工具。

use crate::error::DatabaseResult;
use std::{
    fs,
    path::{Path, PathBuf},
};
#[path = "migration_atomic.rs"]
mod atomic;

/// 迁移结果。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MigrationResult {
    /// 迁移的线程数量。
    pub threads_count: usize,
    /// 迁移的事件数量。
    pub events_count: usize,
    /// 迁移的目标数量。
    pub goals_count: usize,
    /// 迁移的记忆数量。
    pub memories_count: usize,
    /// 是否已创建备份。
    pub backup_created: bool,
    /// 备份目录路径。
    pub backup_path: Option<PathBuf>,
    /// 迁移过程中遇到的错误。
    pub errors: Vec<String>,
}

impl MigrationResult {
    /// 检查迁移是否成功。
    pub fn is_success(&self) -> bool {
        self.errors.is_empty()
    }

    /// 获取迁移的总条目数。
    pub fn total_migrated(&self) -> usize {
        self.threads_count + self.events_count + self.goals_count + self.memories_count
    }
}

/// JSONL 到 SQLite 的迁移运行器。
pub struct MigrationRunner {
    /// JSONL 根目录。
    jsonl_root: PathBuf,
    /// SQLite 数据库路径。
    db_path: PathBuf,
    /// 是否在迁移前创建备份。
    create_backup: bool,
    /// 兼容选项：迁移成功后写入标记，原始文件始终保留。
    delete_jsonl: bool,
}

impl MigrationRunner {
    /// 创建新的迁移运行器。
    pub fn new(jsonl_root: impl AsRef<Path>, db_path: impl AsRef<Path>) -> Self {
        Self {
            jsonl_root: jsonl_root.as_ref().to_path_buf(),
            db_path: db_path.as_ref().to_path_buf(),
            create_backup: true,
            delete_jsonl: false,
        }
    }

    /// 设置是否创建备份。
    pub fn with_backup(mut self, create_backup: bool) -> Self {
        self.create_backup = create_backup;
        self
    }

    /// 兼容旧 API：启用后写入已迁移标记，不删除原始文件。
    pub fn with_delete_jsonl(mut self, delete: bool) -> Self {
        self.delete_jsonl = delete;
        self
    }

    /// 检查是否存在 JSONL 数据。
    pub fn has_jsonl_data(&self) -> bool {
        if !self.jsonl_root.exists() {
            return false;
        }

        // 检查会话目录
        if let Ok(entries) = fs::read_dir(&self.jsonl_root) {
            for entry in entries.flatten() {
                if entry.path().is_dir() {
                    if [
                        "transcript.jsonl",
                        "transcript.poemai.txt",
                        "goals.jsonl",
                        "memories.jsonl",
                    ]
                    .iter()
                    .any(|file| entry.path().join(file).is_file())
                    {
                        return true;
                    }
                }
            }
        }

        false
    }

    /// 检查 SQLite 数据库是否存在。
    pub fn has_sqlite_db(&self) -> bool {
        self.db_path.exists()
    }

    /// Import into a private database and publish only after complete validation.
    pub async fn run(&self) -> DatabaseResult<MigrationResult> {
        atomic::run(self).await
    }

    /// Stage and validate a backup before restoring, preserving previous live data.
    pub fn rollback(&self, backup_path: &Path) -> DatabaseResult<()> {
        atomic::rollback(self, backup_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_migration_runner() {
        let dir = tempdir().unwrap();
        let jsonl_root = dir.path().join("sessions");
        let db_path = dir.path().join("poemai.db");

        let runner = MigrationRunner::new(&jsonl_root, &db_path);

        // 尚无数据存在
        assert!(!runner.has_jsonl_data());
        assert!(!runner.has_sqlite_db());
    }

    #[test]
    fn test_migration_result() {
        let result = MigrationResult {
            threads_count: 10,
            events_count: 100,
            goals_count: 5,
            memories_count: 20,
            backup_created: true,
            backup_path: Some(PathBuf::from("/backup")),
            errors: vec![],
        };

        assert!(result.is_success());
        assert_eq!(result.total_migrated(), 135);
    }
}
