//! PoemAI Git Worktree管理系统模块。
//!
//! 实现隔离的Git worktree管理，用于并行开发。
//!
//! 文件名称：worktree.rs
//! 作者：JensenLi
//! 时间：2026/6

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use thiserror::Error;

/// Worktree错误枚举。
///
/// 错误码占用 poem-core worktree 子范围 0xP000Y001–0xP000Y007。每个变体在
/// `#[error(...)]` 展示串中内联错误码，并由 `error_code()` 返回同一稳定字符串，
/// 与其它 crate 的错误类型约定保持一致。
#[derive(Debug, Error)]
pub enum WorktreeError {
    /// 不是git仓库。
    #[error("[0xP000Y001] Not a git repository")]
    NotAGitRepo,

    /// Worktree已存在。
    #[error("[0xP000Y002] Worktree already exists: {0}")]
    AlreadyExists(String),

    /// Worktree未找到。
    #[error("[0xP000Y003] Worktree not found: {0}")]
    NotFound(String),

    /// Git命令失败。
    #[error("[0xP000Y004] Git command failed: {0}")]
    GitCommandFailed(String),

    /// IO错误。
    #[error("[0xP000Y005] IO error: {0}")]
    IoError(#[from] std::io::Error),

    /// 有未提交的更改。
    #[error("[0xP000Y006] Cannot remove worktree with uncommitted changes")]
    UncommittedChanges,

    /// 路径包含非 UTF-8 字符，无法传给 git 命令。
    #[error("[0xP000Y007] Worktree path is not valid UTF-8: {0}")]
    InvalidPath(String),
}

impl WorktreeError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            WorktreeError::NotAGitRepo => "0xP000Y001",
            WorktreeError::AlreadyExists(_) => "0xP000Y002",
            WorktreeError::NotFound(_) => "0xP000Y003",
            WorktreeError::GitCommandFailed(_) => "0xP000Y004",
            WorktreeError::IoError(_) => "0xP000Y005",
            WorktreeError::UncommittedChanges => "0xP000Y006",
            WorktreeError::InvalidPath(_) => "0xP000Y007",
        }
    }
}

/// Worktree结果类型别名。
pub type WorktreeResult<T> = std::result::Result<T, WorktreeError>;

/// Worktree信息结构体。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Worktree {
    /// Worktree名称。
    pub name: String,
    /// Worktree路径。
    pub path: PathBuf,
    /// 分支名称。
    pub branch: Option<String>,
    /// 提交SHA。
    pub commit: Option<String>,
    /// 是否为主worktree。
    pub is_main: bool,
    /// 创建时间戳。
    pub created_at: Option<String>,
}

/// Worktree管理器结构体。
pub struct WorktreeManager {
    /// 仓库根目录。
    repo_root: PathBuf,
    /// Worktrees目录。
    worktrees_dir: PathBuf,
}

impl WorktreeManager {
    /// 创建新的worktree管理器。
    ///
    /// # 参数
    /// - `repo_root`: 仓库根目录路径
    ///
    /// # 返回值
    /// 返回WorktreeManager实例
    pub fn new(repo_root: impl Into<PathBuf>) -> Self {
        let repo_root = repo_root.into();
        let worktrees_dir = repo_root.join(".poem").join("worktrees");
        Self {
            repo_root,
            worktrees_dir,
        }
    }

    /// 检查是否在git仓库中。
    ///
    /// # 返回值
    /// 如果是git仓库返回true，否则返回false
    pub fn is_git_repo(&self) -> bool {
        self.repo_root.join(".git").exists()
    }

    /// List all worktrees.
    pub fn list(&self) -> WorktreeResult<Vec<Worktree>> {
        let output = Command::new("git")
            .args(["worktree", "list", "--porcelain"])
            .current_dir(&self.repo_root)
            .output()
            .map_err(|e| WorktreeError::GitCommandFailed(e.to_string()))?;

        if !output.status.success() {
            return Err(WorktreeError::GitCommandFailed(
                String::from_utf8_lossy(&output.stderr).to_string(),
            ));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut worktrees = Vec::new();
        let mut current: Option<Worktree> = None;

        for line in stdout.lines() {
            if line.is_empty() {
                if let Some(wt) = current.take() {
                    worktrees.push(wt);
                }
                continue;
            }

            let parts: Vec<&str> = line.splitn(2, ' ').collect();
            if parts.is_empty() {
                continue;
            }

            match parts[0] {
                "worktree" => {
                    current = Some(Worktree {
                        name: Path::new(parts.get(1).unwrap_or(&""))
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("unknown")
                            .to_string(),
                        path: PathBuf::from(parts.get(1).unwrap_or(&"")),
                        branch: None,
                        commit: None,
                        is_main: false,
                        created_at: None,
                    });
                }
                "HEAD" => {
                    if let Some(ref mut wt) = current {
                        wt.commit = Some(parts.get(1).unwrap_or(&"").to_string());
                    }
                }
                "branch" => {
                    if let Some(ref mut wt) = current {
                        let branch = parts.get(1).unwrap_or(&"");
                        // Strip refs/heads/ prefix if present
                        wt.branch = Some(
                            branch
                                .strip_prefix("refs/heads/")
                                .unwrap_or(branch)
                                .to_string(),
                        );
                    }
                }
                "detached" => {
                    // HEAD 已分离，没有分支
                }
                _ => {}
            }
        }

        if let Some(wt) = current {
            worktrees.push(wt);
        }

        // Mark main worktree
        if let Some(main) = worktrees.first_mut() {
            main.is_main = true;
            main.name = "main".to_string();
        }

        Ok(worktrees)
    }

    /// Create a new worktree.
    pub fn create(&self, name: &str, branch: Option<&str>) -> WorktreeResult<Worktree> {
        let worktree_path = self.worktrees_dir.join(name);

        if worktree_path.exists() {
            return Err(WorktreeError::AlreadyExists(name.to_string()));
        }

        // Create worktrees directory
        std::fs::create_dir_all(&self.worktrees_dir)?;

        // 构建 git worktree add 命令
        let mut args = vec!["worktree", "add"];

        // 如果指定了分支，则创建新分支
        if let Some(branch_name) = branch {
            args.push("-b");
            args.push(branch_name);
        }

        args.push(worktree_path.to_str().ok_or_else(|| {
            WorktreeError::InvalidPath(worktree_path.to_string_lossy().into_owned())
        })?);

        // 如果正在创建分支，则指定基线
        if branch.is_some() {
            // Use HEAD as base
            args.push("HEAD");
        }

        let output = Command::new("git")
            .args(&args)
            .current_dir(&self.repo_root)
            .output()
            .map_err(|e| WorktreeError::GitCommandFailed(e.to_string()))?;

        if !output.status.success() {
            return Err(WorktreeError::GitCommandFailed(
                String::from_utf8_lossy(&output.stderr).to_string(),
            ));
        }

        // 获取创建的工作树信息
        let worktrees = self.list()?;
        worktrees
            .into_iter()
            .find(|wt| wt.path == worktree_path)
            .ok_or_else(|| WorktreeError::NotFound(name.to_string()))
    }

    /// Remove a worktree.
    pub fn remove(&self, name: &str, force: bool) -> WorktreeResult<()> {
        let worktree_path = self.worktrees_dir.join(name);

        if !worktree_path.exists() {
            return Err(WorktreeError::NotFound(name.to_string()));
        }

        // 除非强制，否则检查未提交的更改
        if !force {
            let status = Command::new("git")
                .args(["status", "--porcelain"])
                .current_dir(&worktree_path)
                .output()
                .map_err(|e| WorktreeError::GitCommandFailed(e.to_string()))?;

            if !status.stdout.is_empty() {
                return Err(WorktreeError::UncommittedChanges);
            }
        }

        let mut args = vec!["worktree", "remove"];
        if force {
            args.push("--force");
        }
        args.push(worktree_path.to_str().ok_or_else(|| {
            WorktreeError::InvalidPath(worktree_path.to_string_lossy().into_owned())
        })?);

        let output = Command::new("git")
            .args(&args)
            .current_dir(&self.repo_root)
            .output()
            .map_err(|e| WorktreeError::GitCommandFailed(e.to_string()))?;

        if !output.status.success() {
            return Err(WorktreeError::GitCommandFailed(
                String::from_utf8_lossy(&output.stderr).to_string(),
            ));
        }

        // 如果分支是随工作树创建的，则删除该分支
        let branch_name = format!("poem/{}", name);
        let _ = Command::new("git")
            .args(["branch", "-D", &branch_name])
            .current_dir(&self.repo_root)
            .output();

        Ok(())
    }

    /// Get a specific worktree by name or path.
    pub fn get(&self, name_or_path: &str) -> WorktreeResult<Option<Worktree>> {
        let worktrees = self.list()?;

        Ok(worktrees.into_iter().find(|wt| {
            wt.name == name_or_path || wt.path.to_str().map(|p| p == name_or_path).unwrap_or(false)
        }))
    }

    /// Get current worktree (if in a worktree).
    pub fn current(&self) -> WorktreeResult<Option<Worktree>> {
        let cwd = std::env::current_dir()?;
        let worktrees = self.list()?;

        Ok(worktrees.into_iter().find(|wt| cwd.starts_with(&wt.path)))
    }

    /// Prune deleted worktrees.
    pub fn prune(&self) -> WorktreeResult<()> {
        let output = Command::new("git")
            .args(["worktree", "prune"])
            .current_dir(&self.repo_root)
            .output()
            .map_err(|e| WorktreeError::GitCommandFailed(e.to_string()))?;

        if !output.status.success() {
            return Err(WorktreeError::GitCommandFailed(
                String::from_utf8_lossy(&output.stderr).to_string(),
            ));
        }

        Ok(())
    }
}

/// Validate worktree name.
pub fn is_valid_worktree_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 {
        return false;
    }

    // 仅允许字母、数字、点、下划线和短横线
    name.chars()
        .all(|c| c.is_alphanumeric() || c == '.' || c == '_' || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_valid_worktree_name() {
        assert!(is_valid_worktree_name("feature-1"));
        assert!(is_valid_worktree_name("bugfix_123"));
        assert!(is_valid_worktree_name("test.branch"));

        assert!(!is_valid_worktree_name(""));
        assert!(!is_valid_worktree_name("test/branch"));
        assert!(!is_valid_worktree_name("test branch"));
    }
}
