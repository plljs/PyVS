//! 路径安全审计模块。
//!
//! 检测路径穿越、符号链接攻击。

use crate::{RiskLevel, SecurityFinding};
use poem_i18n::{t, t_with_params};
use poem_permission::{
    FileOperationType, contains_shell_expansion, contains_vulnerable_unc_path, glob_base_directory,
    is_dangerous_removal_path, precheck_path,
};
use std::path::PathBuf;

/// 路径审计器。
pub struct PathAuditor {
    /// 工作区根目录。
    workspace_root: String,
    /// 用户主目录。
    home_dir: PathBuf,
}

impl PathAuditor {
    /// 创建路径审计器。
    ///
    /// `workspace_root` 是工作区根目录。
    pub fn new(workspace_root: impl Into<String>) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            home_dir: std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("~")),
        }
    }

    /// 使用显式 home 目录创建路径审计器。
    ///
    /// `workspace_root` 是工作区根目录；`home_dir` 用于复刻旧 TS 的 `~` 展开和危险删除判断。
    pub fn with_home(workspace_root: impl Into<String>, home_dir: impl Into<PathBuf>) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            home_dir: home_dir.into(),
        }
    }

    /// 审计路径安全性。
    ///
    /// `path` 是待审计路径；返回安全发现列表。
    pub fn audit(&self, path: &str) -> Vec<SecurityFinding> {
        let mut findings = Vec::new();
        let normalized = normalize_path(path);
        let normalized_root = normalize_path(&self.workspace_root);

        let precheck = precheck_path(path, FileOperationType::Read, &self.home_dir);
        if !precheck.allowed {
            findings.push(
                SecurityFinding::new(
                    "path",
                    RiskLevel::High,
                    precheck
                        .reason
                        .unwrap_or_else(|| t("security.path.needsManualReview")),
                )
                .with_suggestion(t("security.path.avoidShellExpand")),
            );
        }

        // 检测路径穿越
        if normalized.contains("..") {
            findings.push(
                SecurityFinding::new(
                    "path",
                    RiskLevel::High,
                    t_with_params("security.path.traversalSequence", &[("path", path)]),
                )
                .with_suggestion(t("security.path.useAbsolutePath")),
            );
        }

        // 检测波浪号路径
        if path.starts_with("~") && !path.starts_with("~/") {
            findings.push(SecurityFinding::new(
                "path",
                RiskLevel::Low,
                t_with_params("security.path.tildeUsage", &[("path", path)]),
            ));
        }

        if contains_vulnerable_unc_path(path) {
            findings.push(
                SecurityFinding::new(
                    "path",
                    RiskLevel::High,
                    t("security.path.uncRequiresReview"),
                )
                .with_suggestion(t("security.path.avoidUnc")),
            );
        }

        if contains_shell_expansion(path) {
            findings.push(
                SecurityFinding::new(
                    "path",
                    RiskLevel::High,
                    t("security.path.containsShellExpansion"),
                )
                .with_suggestion(t("security.path.toctouBypass")),
            );
        }

        // 检测是否越过工作区边界
        if !is_path_within(&normalized, &normalized_root)
            && !is_path_within(&normalized, "/tmp")
            && !is_path_within(
                &normalized,
                &normalize_path(&std::env::temp_dir().to_string_lossy()),
            )
        {
            findings.push(
                SecurityFinding::new(
                    "path",
                    RiskLevel::High,
                    t_with_params("security.path.boundaryCrossing", &[("path", path)]),
                )
                .with_suggestion(t("security.path.ensureWithinWorkspace")),
            );
        }

        // 检测绝对路径到敏感目录
        let sensitive_dirs = ["/etc", "/sys", "/proc", "/dev", "C:\\Windows", "C:\\System"];
        for dir in &sensitive_dirs {
            if normalized.starts_with(&dir.to_ascii_lowercase()) {
                findings.push(
                    SecurityFinding::new(
                        "path",
                        RiskLevel::Medium,
                        t_with_params("security.path.sensitiveDirectory", &[("path", path)]),
                    )
                    .with_suggestion(t("security.path.avoidSensitiveDir")),
                );
                break;
            }
        }

        findings
    }

    /// 审计删除目标路径。
    ///
    /// `path` 是 rm/rmdir/Remove-Item 等删除操作的目标路径。
    /// 返回值会额外检查根目录、home、驱动器根和通配删除。
    pub fn audit_removal_target(&self, path: &str) -> Vec<SecurityFinding> {
        let mut findings = self.audit(path);
        if is_dangerous_removal_path(path, &self.home_dir) {
            findings.push(
                SecurityFinding::new(
                    "path",
                    RiskLevel::Critical,
                    t("security.path.dangerousRemoval"),
                )
                .with_suggestion(t("security.path.dangerousRemovalSuggestion")),
            );
        }
        findings
    }

    /// 返回 glob 模式的基础目录。
    ///
    /// `path` 是可能包含 glob 的路径；返回值用于调用方审计实际展开目录。
    pub fn glob_base(path: &str) -> String {
        glob_base_directory(path)
    }

    /// 判断路径是否在工作区内。
    pub fn is_within_workspace(&self, path: &str) -> bool {
        let normalized = normalize_path(path);
        let normalized_root = normalize_path(&self.workspace_root);
        is_path_within(&normalized, &normalized_root)
    }
}

/// 规范化路径（统一分隔符，移除末尾分隔符）。
fn normalize_path(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_string()
}

/// 在组件边界处比较路径，使 `/workspace-evil` 不会被视为
/// `/workspace` 的子路径。
fn is_path_within(path: &str, root: &str) -> bool {
    let path = path.trim_end_matches('/');
    let root = root.trim_end_matches('/');
    if path.is_empty() || root.is_empty() {
        return false;
    }
    if cfg!(windows) {
        path.eq_ignore_ascii_case(root)
            || path
                .to_ascii_lowercase()
                .starts_with(&(root.to_ascii_lowercase() + "/"))
    } else {
        path == root || path.starts_with(&(root.to_string() + "/"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验路径穿越检测。
    #[test]
    fn path_traversal_detection() {
        let auditor = PathAuditor::with_home("/workspace", "/home/me");
        let findings = auditor.audit("../../../etc/passwd");
        assert!(findings.iter().any(|f| f.risk == RiskLevel::High));
    }

    /// 校验工作区边界检测。
    #[test]
    fn workspace_boundary_detection() {
        let auditor = PathAuditor::with_home("/workspace", "/home/me");
        let findings = auditor.audit("/other/file.txt");
        assert!(findings.iter().any(|f| f.message.contains("工作区")));
    }

    /// 校验工作区内路径。
    #[test]
    fn path_within_workspace() {
        let auditor = PathAuditor::with_home("/workspace", "/home/me");
        assert!(auditor.is_within_workspace("/workspace/src/main.rs"));
        assert!(!auditor.is_within_workspace("/other/file.rs"));
    }

    /// 校验敏感目录检测。
    #[test]
    fn sensitive_directory_detection() {
        let auditor = PathAuditor::with_home("/workspace", "/home/me");
        let findings = auditor.audit("/etc/passwd");
        assert!(findings.iter().any(|f| f.message.contains("敏感目录")));
    }

    /// 校验 Windows 路径。
    #[test]
    fn windows_path_handling() {
        let auditor = PathAuditor::with_home("C:\\Users\\test\\workspace", "C:\\Users\\test");
        assert!(auditor.is_within_workspace("C:\\Users\\test\\workspace\\src\\main.rs"));
        assert!(!auditor.is_within_workspace("C:\\Windows\\system32"));
    }

    /// 校验危险删除路径检测。
    #[test]
    fn dangerous_removal_detection() {
        let auditor = PathAuditor::with_home("/workspace", "/home/me");
        let findings = auditor.audit_removal_target("/usr");
        assert!(
            findings
                .iter()
                .any(|finding| finding.risk == RiskLevel::Critical)
        );
    }

    /// 校验 shell expansion 路径检测。
    #[test]
    fn shell_expansion_path_detection() {
        let auditor = PathAuditor::with_home("/workspace", "/home/me");
        let findings = auditor.audit("$HOME/.ssh/id_rsa");
        assert!(
            findings
                .iter()
                .any(|finding| finding.risk == RiskLevel::High)
        );
    }
}
