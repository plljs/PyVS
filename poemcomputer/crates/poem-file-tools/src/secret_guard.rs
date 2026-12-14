//! PoemAI 文件工具模块。
//!
//! 提供文件读取、写入、编辑等核心文件操作功能。
//!
//! 文件名称：secret_guard.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::FileToolError;
use poem_security::secret_scan::CuratedSecretScanner;
use std::path::{Path, PathBuf};

/// 团队记忆 secret 防护配置。
///
/// 该结构只保存团队记忆根目录；未配置时保持与 TS `feature('TEAMMEM')` 关闭一致，不拦截普通文件写入。
#[derive(Debug, Clone, Default)]
pub(crate) struct TeamMemorySecretGuard {
    /// 团队记忆根目录。
    team_memory_root: Option<PathBuf>,
}

impl TeamMemorySecretGuard {
    /// 创建未启用的团队记忆 secret 防护。
    pub(crate) fn disabled() -> Self {
        Self {
            team_memory_root: None,
        }
    }

    /// 创建启用团队记忆 secret 防护的配置。
    ///
    /// `root` 是团队记忆根目录；返回值会把路径规范化为绝对路径并用于后续包含判断。
    pub(crate) fn with_root(root: impl Into<PathBuf>) -> Self {
        Self {
            team_memory_root: Some(normalize_path(root.into())),
        }
    }

    /// 检查写入内容是否会把 secret 写入团队记忆。
    ///
    /// `path` 是规范化后的目标路径；`content` 是即将写入磁盘的完整内容。
    pub(crate) fn validate_write(&self, path: &Path, content: &str) -> Result<(), FileToolError> {
        if !self.is_team_memory_path(path) {
            return Ok(());
        }
        let matches = scan_for_secret_labels(content);
        if matches.is_empty() {
            return Ok(());
        }
        Err(FileToolError::Io {
            context: format!(
                "Content contains potential secrets ({}) and cannot be written to team memory",
                matches.join(", ")
            ),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "team memory secret guard rejected content",
            ),
        })
    }

    /// 判断路径是否位于团队记忆目录中。
    ///
    /// `path` 是目标路径；返回值要求路径等于根目录或位于根目录子树内，避免 `team-evil` 前缀绕过。
    fn is_team_memory_path(&self, path: &Path) -> bool {
        let Some(root) = &self.team_memory_root else {
            return false;
        };
        let normalized_path = normalize_path(path);
        normalized_path == *root || normalized_path.starts_with(root)
    }
}

/// 规范化路径。
///
/// `path` 是输入路径；返回值消除 `.`、`..` 并在 Windows 上按小写比较，匹配 TS 路径安全检查的大小写防护。
fn normalize_path(path: impl AsRef<Path>) -> PathBuf {
    let mut normalized =
        std::path::absolute(path.as_ref()).unwrap_or_else(|_| path.as_ref().to_path_buf());
    if cfg!(windows) {
        normalized = PathBuf::from(normalized.to_string_lossy().to_ascii_lowercase());
    }
    normalized
}

/// 扫描文本中的高置信 secret。
///
/// `content` 是待写入内容；返回值只包含规则标签，不包含 secret 原文。
fn scan_for_secret_labels(content: &str) -> Vec<String> {
    CuratedSecretScanner::new()
        .scan(content)
        .into_iter()
        .map(|secret_match| secret_match.label)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// 创建测试根目录。
    fn test_root() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("poem-team-memory-guard-{nonce}"))
    }

    /// 校验未启用团队记忆根目录时不拦截普通写入。
    #[test]
    fn disabled_guard_does_not_scan() {
        let guard = TeamMemorySecretGuard::disabled();
        guard
            .validate_write(
                Path::new("MEMORY.md"),
                "ghp_123456789012345678901234567890123456",
            )
            .unwrap();
    }

    /// 校验团队记忆路径中的高置信 secret 会被拒绝。
    #[test]
    fn guard_rejects_github_pat_inside_team_memory() {
        let root = test_root();
        let guard = TeamMemorySecretGuard::with_root(root.join("team"));
        let path = root.join("team").join("MEMORY.md");
        let token = "ghp_123456789012345678901234567890123456";
        let error = guard
            .validate_write(&path, &format!("token {token}"))
            .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("GitHub PAT"));
        assert!(!message.contains(token));
    }

    /// 校验团队记忆路径之外不触发团队记忆 secret guard。
    #[test]
    fn guard_ignores_paths_outside_team_memory() {
        let root = test_root();
        let guard = TeamMemorySecretGuard::with_root(root.join("team"));
        let path = root.join("team-evil").join("MEMORY.md");
        guard
            .validate_write(&path, "ghp_123456789012345678901234567890123456")
            .unwrap();
    }

    /// 校验 TS curated 规则表中的新增云服务和开发工具规则会被拦截。
    #[test]
    fn guard_rejects_full_curated_rule_set_examples() {
        let root = test_root();
        let team_root = root.join("team");
        let guard = TeamMemorySecretGuard::with_root(&team_root);
        let path = team_root.join("MEMORY.md");
        let examples = [
            ("DigitalOcean PAT", format!("dop_v1_{}", "a".repeat(64))),
            (
                "OpenAI API Key",
                format!("sk-proj-{}T3BlbkFJ{} ", "A".repeat(74), "B".repeat(74)),
            ),
            (
                "HuggingFace Access Token",
                format!("hf_{} ", "a".repeat(34)),
            ),
            ("Slack App Token", "xapp-1-ABCDEF-2-abcdef".to_string()),
            ("SendGrid API Token", format!("SG.{} ", "a".repeat(66))),
            (
                "Stripe Access Token",
                "sk_live_1234567890abcdef".to_string(),
            ),
            ("Shopify Access Token", format!("shpat_{}", "a".repeat(32))),
        ];
        for (label, content) in examples {
            let error = guard.validate_write(&path, &content).unwrap_err();
            assert!(
                error.to_string().contains(label),
                "expected label {label} in error {error}"
            );
            assert!(
                !error.to_string().contains(&content),
                "error should not leak matched content"
            );
        }
    }

    /// 校验同一规则多次命中时只报告一次标签。
    #[test]
    fn scan_deduplicates_labels_by_rule() {
        let matches = scan_for_secret_labels(
            "ghp_123456789012345678901234567890123456 ghp_abcdefghijklmnopqrstuvwx123456789012",
        );
        assert_eq!(matches, vec!["GitHub PAT"]);
    }
}
