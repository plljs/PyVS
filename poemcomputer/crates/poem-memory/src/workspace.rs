//! 记忆工作区 git diff baseline 集成。
//!
//! 提供两阶段记忆管道的 git baseline 功能：
//! - 准备 memory workspace（初始化 git 仓库）
//! - 检查 workspace 变更（git diff）
//! - 重置 baseline（git add -A + commit）
//! - 验证整合产物
//!
//! 参考：Codex `memories/write/src/workspace.rs`。

use git2::{Repository, StatusOptions};
use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;
use tracing::{debug, warn};

/// 工作区变更差异。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceDiff {
    /// 新增文件数。
    pub added: usize,
    /// 删除文件数。
    pub deleted: usize,
    /// 修改文件数。
    pub modified: usize,
    /// 总变更行数（近似）。
    pub total_lines: usize,
    /// 变更文件列表。
    pub files: Vec<String>,
}

impl Default for WorkspaceDiff {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkspaceDiff {
    /// 创建空的差异。
    pub fn new() -> Self {
        Self {
            added: 0,
            deleted: 0,
            modified: 0,
            total_lines: 0,
            files: Vec::new(),
        }
    }

    /// 是否有任何变更。
    pub fn has_changes(&self) -> bool {
        self.added > 0 || self.deleted > 0 || self.modified > 0
    }
}

/// 准备记忆工作区（初始化 git 仓库）。
///
/// 如果目录不存在则创建；如果 git 仓库不存在则初始化。
pub async fn prepare_memory_workspace(root: &Path) -> io::Result<()> {
    if !root.exists() {
        tokio::fs::create_dir_all(root).await?;
        debug!(
            "{}",
            t_with_params(
                "memory.workspaceCreated",
                &[("path", &format!("{:?}", root))]
            )
        );
    }

    let git_dir = root.join(".git");
    if !git_dir.exists() {
        // 初始化 git 仓库
        let repo = Repository::init(root).map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;

        // 配置 git 用户（必须）
        let mut config = repo
            .config()
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        config
            .set_str("user.name", "PoemAI Memory Pipeline")
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        config
            .set_str("user.email", "memory@poemai.local")
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;

        // 创建初始空提交
        let sig = repo
            .signature()
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        let tree_id = {
            let mut index = repo
                .index()
                .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
            index
                .write_tree()
                .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?
        };
        let tree = repo
            .find_tree(tree_id)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        repo.commit(Some("HEAD"), &sig, &sig, "Initial baseline", &tree, &[])
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;

        debug!(
            "{}",
            t_with_params(
                "memory.workspaceGitInitialized",
                &[("path", &format!("{:?}", root))]
            )
        );
    }

    Ok(())
}

/// 检查工作区变更。
pub async fn memory_workspace_diff(root: &Path) -> io::Result<WorkspaceDiff> {
    let repo = Repository::open(root).map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;

    // 获取 HEAD 提交
    let head = match repo.head() {
        Ok(h) => h,
        Err(_) => {
            // 无 HEAD，仓库刚初始化
            return Ok(WorkspaceDiff::new());
        }
    };
    let head_commit = head
        .peel_to_commit()
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    let _head_tree = head_commit
        .tree()
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;

    // 获取工作目录状态
    let mut status_opts = StatusOptions::new();
    status_opts.include_untracked(true);
    status_opts.include_ignored(false);
    status_opts.recurse_untracked_dirs(true);

    let statuses = repo
        .statuses(Some(&mut status_opts))
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;

    let mut diff = WorkspaceDiff::new();
    diff.total_lines = diff.added * 50 + diff.deleted * 30 + diff.modified * 20; // 计算变更
    for entry in statuses.iter() {
        let status = entry.status();
        let path = entry.path().unwrap_or("unknown").to_string();

        if status.contains(git2::Status::INDEX_NEW) || status.contains(git2::Status::WT_NEW) {
            diff.added += 1;
            diff.files.push(format!("A: {}", path));
        } else if status.contains(git2::Status::INDEX_DELETED)
            || status.contains(git2::Status::WT_DELETED)
        {
            diff.deleted += 1;
            diff.files.push(format!("D: {}", path));
        } else if status.contains(git2::Status::INDEX_MODIFIED)
            || status.contains(git2::Status::WT_MODIFIED)
        {
            diff.modified += 1;
            diff.files.push(format!("M: {}", path));
        }
    }

    diff.total_lines = diff.added * 50 + diff.deleted * 30 + diff.modified * 20;

    debug!(
        "{}",
        t_with_params(
            "memory.workspaceDiffSummary",
            &[
                ("added", &diff.added.to_string()),
                ("deleted", &diff.deleted.to_string()),
                ("modified", &diff.modified.to_string()),
                ("total", &diff.files.len().to_string()),
            ]
        )
    );

    Ok(diff)
}

/// 写入差异文件供 Agent 查看。
pub async fn write_workspace_diff(root: &Path, diff: &WorkspaceDiff) -> io::Result<()> {
    let diff_path = root.join("MEMORY_DIFF.md");

    let content = if diff.has_changes() {
        format!(
            r#"# Memory Workspace Changes

## Summary
- Added: {} files
- Deleted: {} files
- Modified: {} files
- Estimated lines: {}

## Files
{}
"#,
            diff.added,
            diff.deleted,
            diff.modified,
            diff.total_lines,
            diff.files
                .iter()
                .map(|f| format!("- {}", f))
                .collect::<Vec<_>>()
                .join("\n")
        )
    } else {
        "# Memory Workspace Changes\n\nNo changes detected.\n".to_string()
    };

    tokio::fs::write(&diff_path, content).await?;
    debug!(
        "{}",
        t_with_params(
            "memory.diffFileWritten",
            &[("path", &format!("{:?}", diff_path))]
        )
    );

    Ok(())
}

/// 重置 baseline（git add -A + commit）。
pub async fn reset_memory_workspace_baseline(root: &Path) -> io::Result<()> {
    let repo = Repository::open(root).map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;

    // git add -A
    let mut index = repo
        .index()
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    index
        .add_all(["."].iter(), git2::IndexAddOption::DEFAULT, None)
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    index
        .write()
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;

    // 创建提交
    let sig = repo
        .signature()
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    let tree_id = index
        .write_tree()
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    let tree = repo
        .find_tree(tree_id)
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;

    let head = repo
        .head()
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    let parent = head
        .peel_to_commit()
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;

    repo.commit(
        Some("HEAD"),
        &sig,
        &sig,
        "Memory consolidation baseline update",
        &tree,
        &[&parent],
    )
    .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;

    debug!("{}", t("memory.workspaceBaselineReset"));

    Ok(())
}

/// 验证整合产物。
pub async fn validate_consolidation_artifacts(root: &Path) -> io::Result<Vec<String>> {
    let mut artifacts = Vec::new();

    // 检查 MEMORY.md
    let memory_md = root.join("MEMORY.md");
    if memory_md.exists() {
        artifacts.push("MEMORY.md".to_string());
    } else {
        warn!("{}", t("memory.consolidationArtifactMissing"));
    }

    // 检查 memory_summary.md（可选）
    let summary_md = root.join("memory_summary.md");
    if summary_md.exists() {
        artifacts.push("memory_summary.md".to_string());
    }

    debug!(
        "{}",
        t_with_params(
            "memory.validatingArtifacts",
            &[("artifacts", &format!("{:?}", artifacts))]
        )
    );

    Ok(artifacts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn test_prepare_and_diff() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        prepare_memory_workspace(root).await.unwrap();
        assert!(root.join(".git").exists());

        let diff = memory_workspace_diff(root).await.unwrap();
        assert!(!diff.has_changes());
    }

    #[tokio::test]
    async fn test_write_diff_file() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        let diff = WorkspaceDiff {
            added: 1,
            deleted: 0,
            modified: 2,
            total_lines: 50,
            files: vec!["A: test.md".to_string()],
        };

        write_workspace_diff(root, &diff).await.unwrap();
        assert!(root.join("MEMORY_DIFF.md").exists());
    }
}
