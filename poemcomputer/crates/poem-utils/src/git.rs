//! Git 工具函数。
//!
//! 本模块对齐 TS `utils/git.ts`，提供 git 操作工具。

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// 解析出的 Git 仓库标识。
///
/// 对齐 TS `utils/detectRepository.ts` 的 `ParsedRepository`，保留 host 以支持
/// github.com 与 GHE 的差异化调用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedRepository {
    /// Git host，例如 `github.com` 或 GHE 域名。
    pub host: String,
    /// 仓库 owner/org。
    pub owner: String,
    /// 仓库名称，不含 `.git` 后缀。
    pub name: String,
}

/// Git 状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitStatus {
    /// 当前分支。
    pub branch: String,
    /// 是否有未提交的更改。
    pub has_changes: bool,
    /// 是否在 rebase 中。
    pub is_rebasing: bool,
    /// 是否在合并中。
    pub is_merging: bool,
}

/// Git 提交信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitCommit {
    /// 提交哈希。
    pub hash: String,
    /// 提交消息。
    pub message: String,
    /// 作者。
    pub author: String,
    /// 时间戳。
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

/// 执行 git 命令。
fn run_git(args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).to_string())
    }
}

/// 获取当前分支。
pub fn current_branch() -> Result<String, String> {
    let output = run_git(&["rev-parse", "--abbrev-ref", "HEAD"])?;
    Ok(output.trim().to_string())
}

/// 获取 git 状态。
pub fn status() -> Result<GitStatus, String> {
    let branch = current_branch()?;
    let status_output = run_git(&["status", "--porcelain"])?;
    let has_changes = !status_output.trim().is_empty();
    let is_rebasing =
        PathBuf::from(".git/rebase-merge").exists() || PathBuf::from(".git/rebase-apply").exists();
    let is_merging = PathBuf::from(".git/MERGE_HEAD").exists();
    Ok(GitStatus {
        branch,
        has_changes,
        is_rebasing,
        is_merging,
    })
}

/// 获取最近的提交。
pub fn recent_commits(count: usize) -> Result<Vec<GitCommit>, String> {
    let output = run_git(&["log", &format!("-{}", count), "--format=%H|%s|%aI|%an"])?;
    let mut commits = Vec::new();
    for line in output.lines() {
        let parts: Vec<&str> = line.splitn(4, '|').collect();
        if parts.len() >= 4 {
            commits.push(GitCommit {
                hash: parts[0].to_string(),
                message: parts[1].to_string(),
                author: parts[3].to_string(),
                timestamp: chrono::DateTime::parse_from_rfc3339(parts[2])
                    .map(|dt| dt.with_timezone(&chrono::Utc))
                    .unwrap_or_else(|_| chrono::Utc::now()),
            });
        }
    }
    Ok(commits)
}

/// 获取工作目录的根目录。
pub fn root() -> Result<PathBuf, String> {
    let output = run_git(&["rev-parse", "--show-toplevel"])?;
    Ok(PathBuf::from(output.trim()))
}

/// 获取当前仓库的 origin remote URL。
///
/// 对齐 TS `getRemoteUrl()` 的核心语义：没有 remote 或 git 命令失败时由调用方处理错误。
pub fn remote_url() -> Result<String, String> {
    let output = run_git(&["config", "--get", "remote.origin.url"])?;
    let remote = output.trim().to_string();
    if remote.is_empty() {
        Err("remote.origin.url is empty".to_string())
    } else {
        Ok(remote)
    }
}

/// 从当前 git remote 推导 github.com `owner/repo`。
///
/// GHE 或无法解析的 remote 返回 `Ok(None)`，与 TS `getGithubRepo()` 只接受
/// `github.com` 的行为一致。
pub fn github_repo() -> Result<Option<String>, String> {
    let remote = remote_url()?;
    Ok(github_repo_from_remote_url(&remote))
}

/// 从 remote URL 推导 github.com `owner/repo`。
pub fn github_repo_from_remote_url(remote_url: &str) -> Option<String> {
    let parsed = parse_git_remote(remote_url)?;
    if parsed.host == "github.com" {
        Some(format!("{}/{}", parsed.owner, parsed.name))
    } else {
        None
    }
}

/// 解析 git remote URL。
///
/// 支持 TS `parseGitRemote()` 覆盖的格式：
/// `https://host/owner/repo.git`、`git@host:owner/repo.git`、
/// `ssh://git@host/owner/repo.git` 和 `git://host/owner/repo.git`。
pub fn parse_git_remote(input: &str) -> Option<ParsedRepository> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some((host, path)) = parse_scp_like_remote(trimmed) {
        let (owner, name) = split_owner_repo(path)?;
        if !looks_like_real_hostname(host) {
            return None;
        }
        return Some(ParsedRepository {
            host: host.to_string(),
            owner: owner.to_string(),
            name: strip_git_suffix(name).to_string(),
        });
    }

    let (protocol, rest) = split_protocol(trimmed)?;
    if !matches!(protocol, "http" | "https" | "ssh" | "git") {
        return None;
    }
    let rest = rest.split_once('@').map(|(_, after)| after).unwrap_or(rest);
    let (host_with_port, path) = rest.split_once('/')?;
    let host_without_port = host_with_port.split(':').next().unwrap_or_default();
    if !looks_like_real_hostname(host_without_port) {
        return None;
    }
    let (owner, name) = split_owner_repo(path)?;
    let host = if matches!(protocol, "http" | "https") {
        host_with_port
    } else {
        host_without_port
    };
    Some(ParsedRepository {
        host: host.to_string(),
        owner: owner.to_string(),
        name: strip_git_suffix(name).to_string(),
    })
}

/// 解析 GitHub.com 仓库字符串。
///
/// 对齐 TS `parseGitHubRepository()`：完整 remote URL 只接受 github.com；
/// 同时兼容纯 `owner/repo` 输入。
pub fn parse_github_repository(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(repo) = github_repo_from_remote_url(trimmed) {
        return Some(repo);
    }
    if !trimmed.contains("://") && !trimmed.contains('@') {
        let mut parts = trimmed.split('/');
        let owner = parts.next()?;
        let name = parts.next()?;
        if parts.next().is_none() && !owner.is_empty() && !name.is_empty() {
            return Some(format!("{owner}/{}", strip_git_suffix(name)));
        }
    }
    None
}

/// 判断是否在 git 仓库中。
pub fn is_git_repo() -> bool {
    run_git(&["rev-parse", "--is-inside-work-tree"]).is_ok()
}

/// 添加文件到暂存区。
pub fn add(files: &[&str]) -> Result<(), String> {
    let mut args = vec!["add"];
    args.extend(files);
    run_git(&args)?;
    Ok(())
}

/// 提交更改。
pub fn commit(message: &str) -> Result<(), String> {
    run_git(&["commit", "-m", message])?;
    Ok(())
}

/// 获取 diff。
pub fn diff() -> Result<String, String> {
    run_git(&["diff"])
}

/// 获取暂存区的 diff。
pub fn diff_cached() -> Result<String, String> {
    run_git(&["diff", "--cached"])
}

/// 解析 scp-like SSH remote。
fn parse_scp_like_remote(input: &str) -> Option<(&str, &str)> {
    let rest = input.strip_prefix("git@")?;
    let (host, path) = rest.split_once(':')?;
    if path.matches('/').count() != 1 {
        return None;
    }
    Some((host, path))
}

/// 拆分 URL protocol。
fn split_protocol(input: &str) -> Option<(&str, &str)> {
    input.split_once("://")
}

/// 拆分 owner/repo path。
fn split_owner_repo(path: &str) -> Option<(&str, &str)> {
    let mut parts = path.split('/');
    let owner = parts.next()?;
    let name = parts.next()?;
    if parts.next().is_some() || owner.is_empty() || name.is_empty() {
        return None;
    }
    Some((owner, name))
}

/// 去掉仓库名末尾的 `.git`。
fn strip_git_suffix(name: &str) -> &str {
    name.strip_suffix(".git").unwrap_or(name)
}

/// 判断 host 是否像真实域名而非 SSH config alias。
///
/// 对齐 TS `looksLikeRealHostname()`：必须包含点，且最后一个段必须纯字母。
fn looks_like_real_hostname(host: &str) -> bool {
    if !host.contains('.') {
        return false;
    }
    let Some(last_segment) = host.split('.').next_back() else {
        return false;
    };
    !last_segment.is_empty()
        && last_segment
            .chars()
            .all(|character| character.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_git_repo() {
        // 这个测试在 git 仓库中应该返回 true
        // 在非 git 仓库中应该返回 false
        let _ = is_git_repo();
    }

    #[test]
    fn test_current_branch() {
        // 这个测试在 git 仓库中应该返回分支名
        let _ = current_branch();
    }

    #[test]
    fn parse_git_remote_supports_ts_remote_formats() {
        let cases = [
            (
                "git@github.com:owner/repo.git",
                "github.com",
                "owner",
                "repo",
            ),
            (
                "https://github.com/owner/repo.git",
                "github.com",
                "owner",
                "repo",
            ),
            (
                "ssh://git@github.com/owner/repo.git",
                "github.com",
                "owner",
                "repo",
            ),
            (
                "git://github.com/owner/repo.git",
                "github.com",
                "owner",
                "repo",
            ),
            (
                "https://ghe.example.com:8443/org/repo",
                "ghe.example.com:8443",
                "org",
                "repo",
            ),
            (
                "ssh://git@ghe.example.com:2222/org/repo.git",
                "ghe.example.com",
                "org",
                "repo",
            ),
        ];

        for (input, host, owner, name) in cases {
            let parsed = parse_git_remote(input).unwrap();
            assert_eq!(parsed.host, host, "{input}");
            assert_eq!(parsed.owner, owner, "{input}");
            assert_eq!(parsed.name, name, "{input}");
        }
    }

    #[test]
    fn parse_git_remote_rejects_aliases_and_nested_paths_like_ts() {
        for input in [
            "git@github:owner/repo.git",
            "git@github.com-work:owner/repo.git",
            "https://github.com/owner/repo/extra.git",
            "not a remote",
            "https://github.com/owner",
        ] {
            assert!(parse_git_remote(input).is_none(), "{input}");
        }
    }

    #[test]
    fn parse_github_repository_filters_ghe_and_accepts_owner_repo() {
        assert_eq!(
            parse_github_repository("https://github.com/owner/repo.git").as_deref(),
            Some("owner/repo")
        );
        assert_eq!(
            parse_github_repository("owner/repo.git").as_deref(),
            Some("owner/repo")
        );
        assert!(parse_github_repository("https://ghe.example.com/owner/repo.git").is_none());
        assert!(parse_github_repository("owner/repo/extra").is_none());
    }

    #[test]
    fn github_repo_from_remote_url_only_returns_github_dot_com() {
        assert_eq!(
            github_repo_from_remote_url("git@github.com:poemai/poem.git").as_deref(),
            Some("poemai/poem")
        );
        assert!(github_repo_from_remote_url("git@ghe.example.com:poemai/poem.git").is_none());
    }
}
