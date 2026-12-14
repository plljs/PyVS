//! VCS (Version Control System) 检测模块。
//!
//! 借鉴 PoemAI TypeScript 项目的 VCS 检测模式：
//! - 检测 git, hg, svn, jj, sl 等版本控制系统
//! - 检测 Perforce 配置

use std::path::PathBuf;

/// VCS 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VcsKind {
    /// Git。
    Git,
    /// Mercurial (hg)。
    Hg,
    /// Subversion (svn)。
    Svn,
    /// Perforce (p4)。
    P4,
    /// Jujutsu (jj)。
    Jj,
    /// Sapling (sl)。
    Sl,
    /// Team Foundation Version Control ($tf)。
    Tfvc,
    /// 无 VCS。
    None,
}

impl VcsKind {
    /// 返回 VCS 名称。
    pub fn name(&self) -> &'static str {
        match self {
            VcsKind::Git => "git",
            VcsKind::Hg => "hg",
            VcsKind::Svn => "svn",
            VcsKind::P4 => "p4",
            VcsKind::Jj => "jj",
            VcsKind::Sl => "sl",
            VcsKind::Tfvc => "tfvc",
            VcsKind::None => "none",
        }
    }
}

/// VCS 检测结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcsInfo {
    /// VCS 类型。
    pub kind: VcsKind,
    /// 根目录。
    pub root: PathBuf,
}

/// VCS 标记目录/文件。
const VCS_MARKERS: &[(&str, VcsKind)] = &[
    (".git", VcsKind::Git),
    (".hg", VcsKind::Hg),
    (".svn", VcsKind::Svn),
    (".p4config", VcsKind::P4),
    ("$tf", VcsKind::Tfvc),
    (".tfvc", VcsKind::Tfvc),
    (".jj", VcsKind::Jj),
    (".sl", VcsKind::Sl),
];

/// 检测当前目录的 VCS。
///
/// 从当前目录向上查找 VCS 标记。
pub fn detect_vcs() -> Option<VcsInfo> {
    detect_vcs_in_dir(std::env::current_dir().ok()?)
}

/// 检测指定目录的 VCS。
///
/// `dir` 是起始目录；向上查找 VCS 标记。
pub fn detect_vcs_in_dir(dir: PathBuf) -> Option<VcsInfo> {
    let mut current = dir;

    loop {
        for (marker, kind) in VCS_MARKERS {
            let marker_path = current.join(marker);
            if marker_path.exists() {
                return Some(VcsInfo {
                    kind: *kind,
                    root: current.clone(),
                });
            }
        }

        // 检查 Perforce 环境变量
        if std::env::var("P4PORT").is_ok() {
            return Some(VcsInfo {
                kind: VcsKind::P4,
                root: current.clone(),
            });
        }

        // 向上一级
        if !current.pop() {
            break;
        }
    }

    None
}

/// 检测是否在 Git 仓库中。
pub fn is_git_repo() -> bool {
    detect_vcs()
        .map(|info| info.kind == VcsKind::Git)
        .unwrap_or(false)
}

/// 检测是否在任何 VCS 仓库中。
pub fn is_vcs_repo() -> bool {
    detect_vcs().is_some()
}

/// 获取 Git 根目录。
pub fn get_git_root() -> Option<PathBuf> {
    detect_vcs_in_dir(std::env::current_dir().ok()?)
        .filter(|info| info.kind == VcsKind::Git)
        .map(|info| info.root)
}

/// 获取 Git 仓库名称。
///
/// 从根目录名称推断。
pub fn get_repo_name() -> Option<String> {
    get_git_root().and_then(|root| {
        root.file_name()
            .map(|name| name.to_string_lossy().to_string())
    })
}

/// 获取 Git 分支名称。
///
/// 解析 .git/HEAD 或调用 git 命令。
pub fn get_git_branch() -> Option<String> {
    let root = get_git_root()?;
    let head_path = root.join(".git").join("HEAD");

    if let Ok(content) = std::fs::read_to_string(&head_path) {
        // 格式: ref: refs/heads/branch-name 或 直接 commit hash
        if content.starts_with("ref: refs/heads/") {
            return Some(
                content
                    .trim_start_matches("ref: refs/heads/")
                    .trim()
                    .to_string(),
            );
        }
        // 否则是 commit hash，可能表示 detached HEAD
        return Some("HEAD".to_string());
    }

    None
}

/// 获取 Git 远程仓库 URL。
///
/// 解析 .git/config。
pub fn get_git_remote_url(remote: &str) -> Option<String> {
    let root = get_git_root()?;
    let config_path = root.join(".git").join("config");

    if let Ok(content) = std::fs::read_to_string(&config_path) {
        // 解析 git config 格式
        let remote_section = format!("[remote \"{}\"]", remote);
        let mut in_remote_section = false;

        for line in content.lines() {
            if line.trim() == remote_section {
                in_remote_section = true;
                continue;
            }
            if in_remote_section {
                if line.starts_with('[') {
                    break;
                }
                if line.trim().starts_with("url =") {
                    return Some(line.trim().trim_start_matches("url =").trim().to_string());
                }
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vcs_kind_names() {
        assert_eq!(VcsKind::Git.name(), "git");
        assert_eq!(VcsKind::Hg.name(), "hg");
        assert_eq!(VcsKind::Svn.name(), "svn");
        assert_eq!(VcsKind::P4.name(), "p4");
    }

    #[test]
    fn test_vcs_markers() {
        assert!(!VCS_MARKERS.is_empty());
        assert!(VCS_MARKERS.iter().any(|(m, _)| *m == ".git"));
    }
}
