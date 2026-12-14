//! 路径检查模块。
//!
//! 检查数据目录、插件目录、技能目录是否存在且可写。

use crate::{DoctorCheck, DoctorStatus};
use poem_i18n::{t, t_with_params};

/// 路径检查器。
///
/// 检查关键目录的存在性和可写性。
pub struct PathChecker {
    /// 检查项列表。
    entries: Vec<PathEntry>,
}

/// 路径检查条目。
struct PathEntry {
    /// 目录名称。
    name: String,
    /// 目录路径。
    path: String,
    /// 是否必需。
    required: bool,
}

impl PathChecker {
    /// 创建路径检查器。
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// 添加检查路径。
    ///
    /// `name` 是目录名称；`path` 是路径；`required` 是否必需。
    pub fn add(&mut self, name: impl Into<String>, path: impl Into<String>, required: bool) {
        self.entries.push(PathEntry {
            name: name.into(),
            path: path.into(),
            required,
        });
    }

    /// 添加默认检查路径。
    pub fn with_defaults(mut self) -> Self {
        // 数据目录
        if let Some(home) = std::env::var("HOME")
            .ok()
            .or_else(|| std::env::var("USERPROFILE").ok())
        {
            let data_dir = format!("{}/.poemai", home);
            self.add(t("doctor.path.dataDir"), data_dir, true);
        }
        self
    }

    /// 执行所有路径检查。
    pub fn run_all(&self) -> Vec<DoctorCheck> {
        let mut checks = Vec::new();
        for entry in &self.entries {
            checks.push(check_directory(&entry.name, &entry.path, entry.required));
        }
        checks
    }
}

impl Default for PathChecker {
    fn default() -> Self {
        Self::new().with_defaults()
    }
}

/// 检查单个目录。
///
/// `name` 是目录名称；`path` 是路径；`required` 是否必需。
fn check_directory(name: &str, path: &str, required: bool) -> DoctorCheck {
    let p = std::path::Path::new(path);
    if p.exists() {
        if p.is_dir() {
            // 检查是否可写
            let test_file = p.join(".poemai_write_test");
            match std::fs::write(&test_file, "test") {
                Ok(_) => {
                    let _ = std::fs::remove_file(&test_file);
                    DoctorCheck::new(
                        "path",
                        name,
                        DoctorStatus::Ok,
                        t_with_params("doctor.path.existsWritable", &[("path", path)]),
                    )
                }
                Err(e) => DoctorCheck::new(
                    "path",
                    name,
                    DoctorStatus::Warn,
                    t_with_params(
                        "doctor.path.existsNotWritable",
                        &[("path", path), ("error", &e.to_string())],
                    ),
                )
                .with_suggestion(t("doctor.path.checkPermissions")),
            }
        } else {
            DoctorCheck::new(
                "path",
                name,
                DoctorStatus::Error,
                t_with_params("doctor.path.notADirectory", &[("path", path)]),
            )
            .with_suggestion(t("doctor.path.removeConflictingFile"))
        }
    } else if required {
        DoctorCheck::new(
            "path",
            name,
            DoctorStatus::Warn,
            t_with_params("doctor.path.notExists", &[("path", path)]),
        )
        .with_suggestion(t_with_params(
            "doctor.path.createDirHint",
            &[("path", path)],
        ))
    } else {
        DoctorCheck::new(
            "path",
            name,
            DoctorStatus::Skipped,
            t_with_params("doctor.path.optionalNotExists", &[("path", path)]),
        )
    }
}

/// 检查路径是否在工作区内。
///
/// `path` 是目标路径；`workspace_root` 是工作区根目录。
/// 返回是否在工作区内。
pub fn is_within_workspace(path: &str, workspace_root: &str) -> bool {
    let normalized_path = path.replace('\\', "/");
    let normalized_root = workspace_root.replace('\\', "/");
    normalized_path.starts_with(&normalized_root)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验路径检查器创建。
    #[test]
    fn path_checker_creation() {
        let checker = PathChecker::new();
        assert!(checker.entries.is_empty());
    }

    /// 校验工作区边界判断。
    #[test]
    fn workspace_boundary_check() {
        assert!(is_within_workspace("/workspace/src/main.rs", "/workspace"));
        assert!(!is_within_workspace("/other/file.rs", "/workspace"));
    }

    /// 校验 Windows 路径归一化。
    #[test]
    fn windows_path_normalization() {
        assert!(is_within_workspace(
            "C:\\Users\\test\\file.txt",
            "C:\\Users\\test"
        ));
    }

    /// 校验不存在目录的检查。
    #[test]
    fn nonexistent_directory_check() {
        let check = check_directory("测试目录", "/nonexistent/path", true);
        assert_eq!(check.status, DoctorStatus::Warn);
    }

    /// 校验可选目录跳过。
    #[test]
    fn optional_directory_skip() {
        let check = check_directory("可选目录", "/nonexistent/path", false);
        assert_eq!(check.status, DoctorStatus::Skipped);
    }
}
