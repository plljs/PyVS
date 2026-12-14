//! 路径守卫模块。
//!
//! 运行时检查文件访问是否在沙箱内。

use crate::common::resolved_path_is_under;
use crate::{FsPermission, SandboxError};
use std::path::PathBuf;

/// 路径守卫。
///
/// 在运行时检查文件访问是否在沙箱边界内。
pub struct PathGuard {
    /// 工作区根目录。
    workspace_root: PathBuf,
    /// 文件系统权限。
    fs_permission: FsPermission,
    /// 额外允许的路径。
    allowed_paths: Vec<PathBuf>,
}

impl PathGuard {
    /// 创建路径守卫。
    ///
    /// `workspace_root` 是工作区根目录；`fs_permission` 是文件系统权限。
    pub fn new(workspace_root: impl Into<PathBuf>, fs_permission: FsPermission) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            fs_permission,
            allowed_paths: Vec::new(),
        }
    }

    /// 添加允许的路径。
    ///
    /// `path` 是额外允许访问的路径。
    pub fn allow_path(&mut self, path: impl Into<PathBuf>) {
        self.allowed_paths.push(path.into());
    }

    /// 检查路径是否允许访问。
    ///
    /// `path` 是目标路径；`write` 是否为写操作。
    pub fn check(&self, path: &str, write: bool) -> Result<(), SandboxError> {
        if self.fs_permission == FsPermission::FullAccess {
            return Ok(());
        }

        if self.fs_permission == FsPermission::None {
            return Err(SandboxError::PermissionDenied(format!(
                "沙箱文件系统禁止访问: {}",
                path
            )));
        }

        if write && self.fs_permission == FsPermission::ReadOnly {
            return Err(SandboxError::PermissionDenied(format!(
                "沙箱文件系统为只读，不允许写入: {}",
                path
            )));
        }

        // 检查是否在工作区内
        if resolved_path_is_under(path, &self.workspace_root) {
            return Ok(());
        }

        // 检查额外允许的路径
        for allowed in &self.allowed_paths {
            if resolved_path_is_under(path, allowed) {
                return Ok(());
            }
        }

        // 检查临时目录
        if !write && resolved_path_is_under(path, std::env::temp_dir()) {
            return Ok(());
        }

        Err(SandboxError::PathEscape(format!(
            "路径 {} 超出沙箱边界",
            path
        )))
    }

    /// 检查路径是否在沙箱内（不区分读写）。
    pub fn is_within_sandbox(&self, path: &str) -> bool {
        self.check(path, false).is_ok()
    }

    /// 渲染守卫状态。
    pub fn render_status(&self) -> String {
        format!(
            "PathGuard: root={}, permission={:?}, extra_paths={}",
            self.workspace_root.display(),
            self.fs_permission,
            self.allowed_paths.len()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_test_directory(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "poem-sandbox-guard-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    /// 校验工作区内路径。
    #[test]
    fn path_within_workspace() {
        let workspace = temporary_test_directory("inside");
        let target = workspace.join("src/main.rs");
        let guard = PathGuard::new(&workspace, FsPermission::ReadWrite);
        assert!(guard.check(target.to_str().unwrap(), false).is_ok());
        assert!(guard.check(target.to_str().unwrap(), true).is_ok());
        std::fs::remove_dir_all(workspace).unwrap();
    }

    /// 校验工作区外路径。
    #[test]
    fn path_outside_workspace() {
        let guard = PathGuard::new("/workspace", FsPermission::ReadWrite);
        assert!(guard.check("/etc/passwd", false).is_err());
        assert!(guard.check("/workspace2/file.txt", false).is_err());
        assert!(guard.check("/workspace/../etc/passwd", false).is_err());
    }

    /// 校验只读权限。
    #[test]
    fn readonly_permission() {
        let workspace = temporary_test_directory("readonly");
        let target = workspace.join("file.txt");
        let guard = PathGuard::new(&workspace, FsPermission::ReadOnly);
        assert!(guard.check(target.to_str().unwrap(), false).is_ok());
        assert!(guard.check(target.to_str().unwrap(), true).is_err());
        std::fs::remove_dir_all(workspace).unwrap();
    }

    #[test]
    fn readonly_permission_applies_to_extra_and_temp_paths() {
        let base = temporary_test_directory("readonly-extra");
        let workspace = base.join("workspace");
        let shared = base.join("shared");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&shared).unwrap();
        let mut guard = PathGuard::new(&workspace, FsPermission::ReadOnly);
        guard.allow_path(&shared);
        assert!(
            guard
                .check(shared.join("file.txt").to_str().unwrap(), true)
                .is_err()
        );
        assert!(
            guard
                .check(
                    std::env::temp_dir()
                        .join("poem-readonly.txt")
                        .to_str()
                        .unwrap(),
                    true
                )
                .is_err()
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn no_filesystem_permission_denies_reads_and_writes() {
        let workspace = temporary_test_directory("none");
        let guard = PathGuard::new(&workspace, FsPermission::None);
        assert!(
            guard
                .check(workspace.join("file.txt").to_str().unwrap(), false)
                .is_err()
        );
        assert!(
            guard
                .check(workspace.join("file.txt").to_str().unwrap(), true)
                .is_err()
        );
        std::fs::remove_dir_all(workspace).unwrap();
    }
    /// 校验完全访问权限。
    #[test]
    fn full_access_permission() {
        let guard = PathGuard::new("/workspace", FsPermission::FullAccess);
        assert!(guard.check("/etc/passwd", false).is_ok());
    }

    /// 校验额外允许路径。
    #[test]
    fn extra_allowed_paths() {
        let base = temporary_test_directory("extra");
        let workspace = base.join("workspace");
        let shared = base.join("shared");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&shared).unwrap();
        let mut guard = PathGuard::new(&workspace, FsPermission::ReadWrite);
        guard.allow_path(&shared);
        assert!(
            guard
                .check(shared.join("file.txt").to_str().unwrap(), false)
                .is_ok()
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    /// 校验临时目录允许。
    #[test]
    fn temp_dir_allowed() {
        let guard = PathGuard::new("/workspace", FsPermission::ReadWrite);
        let temp = std::env::temp_dir().join("test.txt");
        assert!(guard.check(&temp.to_string_lossy(), false).is_ok());
    }

    /// 校验 Windows 路径。
    #[test]
    fn windows_path_handling() {
        let workspace = temporary_test_directory("windows-path");
        let guard = PathGuard::new(&workspace, FsPermission::ReadWrite);
        assert!(
            guard
                .check(workspace.join("src/main.rs").to_str().unwrap(), false)
                .is_ok()
        );
        assert!(guard.check("C:\\Windows\\system32", false).is_err());
        std::fs::remove_dir_all(workspace).unwrap();
    }
}
