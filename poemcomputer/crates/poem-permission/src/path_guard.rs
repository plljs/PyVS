//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：path_guard.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::error::PermissionError;
use std::path::{Component, Path, PathBuf};

/// 禁止访问的系统目录模式。
///
/// 这些目录包含系统配置和内核接口，不应被工具访问。
const FORBIDDEN_PATHS: &[&str] = &[
    "/etc",
    "/sys",
    "/proc",
    "/dev",
    "C:\\Windows",
    "C:\\Program Files",
    "C:\\Program Files (x86)",
];

/// 通过权限守卫校验后的路径。
///
/// 调用方只能通过 `PathGuard` 构造该类型，避免工具层直接使用未校验路径。
#[derive(Debug, Clone)]
pub struct GuardedPath {
    /// 规范化后的路径。
    pub normalized: PathBuf,
    #[cfg(windows)]
    _directory_pins: std::sync::Arc<Vec<std::fs::File>>,
}

impl PartialEq for GuardedPath {
    fn eq(&self, other: &Self) -> bool {
        self.normalized == other.normalized
    }
}
impl Eq for GuardedPath {}

impl GuardedPath {
    /// Read from a verified handle, never reopen a path after handle validation.
    pub fn read_bytes(&self) -> std::io::Result<Vec<u8>> {
        self.read_bytes_limited(usize::MAX)
    }

    /// Bound both metadata-declared size and streamed bytes using the same
    /// authorized handle, including files that grow while being read.
    pub fn read_bytes_limited(&self, limit: usize) -> std::io::Result<Vec<u8>> {
        use std::io::Read;
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(1).custom_flags(0x00200000); // OPEN_REPARSE_POINT
        }
        let file = options.open(&self.normalized)?;
        #[cfg(windows)]
        {
            let actual = final_handle_path(&file)?;
            if normalize_path(&actual) != normalize_path(&self.normalized) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "file changed after authorization",
                ));
            }
            if file.metadata()?.file_type().is_symlink() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "reparse target changed after authorization",
                ));
            }
        }
        if file.metadata()?.len() > limit as u64 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "file exceeds read size limit",
            ));
        }
        let mut bytes = Vec::new();
        let bound = (limit as u64).saturating_add(1);
        file.take(bound).read_to_end(&mut bytes)?;
        if bytes.len() > limit {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "file exceeds read size limit",
            ));
        }
        Ok(bytes)
    }
}

#[cfg(windows)]
fn final_handle_path(file: &std::fs::File) -> std::io::Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            handle: *mut std::ffi::c_void,
            buffer: *mut u16,
            length: u32,
            flags: u32,
        ) -> u32;
    }
    let mut buffer = vec![0u16; 32768];
    let count = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            0,
        )
    };
    if count == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if count as usize >= buffer.len() {
        return Err(std::io::Error::other("verified handle path exceeds buffer"));
    }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(
        &buffer[..count as usize],
    )))
}

#[cfg(windows)]
fn pin_existing_parents(path: &Path, create_parents: bool) -> std::io::Result<Vec<std::fs::File>> {
    use std::os::windows::fs::OpenOptionsExt;
    let mut parents = path
        .parent()
        .into_iter()
        .flat_map(|parent| parent.ancestors())
        .collect::<Vec<_>>();
    parents.reverse();
    let mut pins = Vec::new();
    for parent in parents {
        if parent.as_os_str().is_empty() {
            continue;
        }
        let mut options = std::fs::OpenOptions::new();
        // Excluding FILE_SHARE_DELETE pins directory names until I/O finishes.
        options.read(true).share_mode(3).custom_flags(0x02200000);
        let file = match options.open(parent) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && create_parents => {
                // The previous directory is pinned, so create/open one level at a time.
                std::fs::create_dir(parent)?;
                options.open(parent)?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(error),
        };
        if normalize_path(&final_handle_path(&file)?) != normalize_path(parent)
            || file.metadata()?.file_type().is_symlink()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "directory changed after authorization",
            ));
        }
        pins.push(file);
    }
    Ok(pins)
}

/// 路径守卫。
///
/// 守卫保存允许根目录，并提供纯字符串级别的跨平台规范化和根目录检查。
/// 支持符号链接解析和禁止目录检查。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathGuard {
    system_path_access: bool,
    /// 允许访问的根目录。
    roots: Vec<PathBuf>,
}

impl PathGuard {
    /// 创建路径守卫。
    ///
    /// `roots` 是允许根目录集合；返回值会保存规范化后的根目录。
    /// 当根目录为空时返回错误。
    pub fn new(roots: impl IntoIterator<Item = PathBuf>) -> Result<Self, PermissionError> {
        let roots: Vec<PathBuf> = roots
            .into_iter()
            .map(|root| normalize_path(&root))
            .collect();
        if roots.is_empty() {
            return Err(PermissionError::EmptyRoots);
        }
        Ok(Self {
            roots,
            system_path_access: false,
        })
    }

    /// Opt-in for an already authorized full-access policy. Root confinement remains.
    pub fn with_system_path_access(mut self) -> Self {
        self.system_path_access = true;
        self
    }

    /// 校验路径是否位于允许根目录内。
    ///
    /// `path` 是待访问路径；返回值是规范化后的安全路径。
    /// 该函数不检查文件是否存在，也不创建文件。
    pub fn guard(&self, path: impl AsRef<Path>) -> Result<GuardedPath, PermissionError> {
        let normalized = normalize_path(path.as_ref());

        // 检查是否在禁止目录中
        if !self.system_path_access && is_forbidden_path(&normalized) {
            return Err(PermissionError::OutsideAllowedRoots {
                path: normalized.display().to_string(),
            });
        }

        if self
            .roots
            .iter()
            .any(|root| path_starts_with(&normalized, root))
        {
            return Ok(GuardedPath {
                normalized,
                #[cfg(windows)]
                _directory_pins: Default::default(),
            });
        }
        Err(PermissionError::OutsideAllowedRoots {
            path: normalized.display().to_string(),
        })
    }

    /// 校验路径并解析符号链接、Windows junction 和其他重解析点。
    ///
    /// 对已存在目标直接 canonicalize；对尚不存在的写入目标，解析最近存在的
    /// 父目录后再拼接剩余路径。解析后的目标必须位于解析后的允许根目录中。
    pub fn guard_resolve(&self, path: impl AsRef<Path>) -> Result<GuardedPath, PermissionError> {
        self.resolve_with_parent_pins(path.as_ref(), false)
    }

    /// Writer variant: create and pin missing parents one directory at a time.
    pub fn guard_resolve_for_write(
        &self,
        path: impl AsRef<Path>,
    ) -> Result<GuardedPath, PermissionError> {
        self.resolve_with_parent_pins(path.as_ref(), true)
    }

    fn resolve_with_parent_pins(
        &self,
        path: &Path,
        _create_parents: bool,
    ) -> Result<GuardedPath, PermissionError> {
        let lexical = self.guard(path)?;
        let resolved = resolve_existing_ancestor(&lexical.normalized)?;

        if !self.system_path_access && is_forbidden_path(&resolved) {
            return Err(outside_allowed_roots(&resolved));
        }

        let allowed = self.roots.iter().any(|root| {
            resolve_existing_ancestor(root)
                .map(|resolved_root| path_starts_with(&resolved, &resolved_root))
                .unwrap_or(false)
        });
        if !allowed {
            return Err(outside_allowed_roots(&resolved));
        }

        #[cfg(windows)]
        let directory_pins = pin_existing_parents(&resolved, _create_parents)
            .map_err(|_| outside_allowed_roots(&resolved))?;
        Ok(GuardedPath {
            #[cfg(windows)]
            _directory_pins: std::sync::Arc::new(directory_pins),
            normalized: resolved,
        })
    }

    /// 判断路径是否位于系统硬拒绝目录中。
    ///
    /// 普通工作区外路径可以通过上层权限询问临时授权；系统目录仍然不可授权。
    pub fn is_forbidden(path: impl AsRef<Path>) -> bool {
        is_forbidden_path(&normalize_path(path.as_ref()))
    }

    /// 返回允许根目录。
    ///
    /// 返回值是内部根目录切片，不允许调用方修改守卫状态。
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }
}

fn resolve_existing_ancestor(path: &Path) -> Result<PathBuf, PermissionError> {
    let normalized = normalize_path(path);
    let mut existing = normalized.as_path();
    let mut missing = Vec::new();

    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            return Err(outside_allowed_roots(&normalized));
        };
        missing.push(name.to_os_string());
        let Some(parent) = existing.parent() else {
            return Err(outside_allowed_roots(&normalized));
        };
        existing = parent;
    }

    let mut resolved = std::fs::canonicalize(existing)
        .map(normalize_windows_verbatim_path)
        .map_err(|_| outside_allowed_roots(&normalized))?;
    for component in missing.iter().rev() {
        resolved.push(component);
    }
    Ok(normalize_path(&resolved))
}

fn outside_allowed_roots(path: &Path) -> PermissionError {
    PermissionError::OutsideAllowedRoots {
        path: path.display().to_string(),
    }
}

/// 检查路径是否在禁止目录中。
///
/// 禁止目录包括系统配置目录（/etc、/sys、/proc）和 Windows 系统目录。
fn is_forbidden_path(path: &Path) -> bool {
    let path_str = path.to_string_lossy().replace('\\', "/");
    let lower = path_str.to_lowercase();
    FORBIDDEN_PATHS.iter().any(|forbidden| {
        let normalized_forbidden = forbidden.replace('\\', "/");
        let forbidden_lower = normalized_forbidden.to_lowercase();
        lower == forbidden_lower
            || lower.starts_with(&(forbidden_lower.trim_end_matches('/').to_string() + "/"))
    })
}

/// 规范化路径。
///
/// `path` 是输入路径；返回值移除 `.` 并折叠普通 `..`。
/// 函数不访问文件系统，因此不会解析符号链接。
pub fn normalize_path(path: &Path) -> PathBuf {
    let mut output = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                output.pop();
            }
            other => output.push(other.as_os_str()),
        }
    }
    normalize_windows_verbatim_path(output)
}

/// 规整 Windows `canonicalize` 产生的 verbatim 路径前缀。
///
/// `path` 是已经折叠 `.` / `..` 后的路径；Windows 上把 `\\?\C:\repo`
/// 还原为 `C:\repo`，把 `\\?\UNC\server\share` 还原为 `\\server\share`。
/// 非 Windows 平台保持原样。
fn normalize_windows_verbatim_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

/// 判断路径是否以根目录为前缀。
///
/// `path` 是规范化路径；`root` 是规范化根目录。
/// Windows 下比较采用大小写不敏感文本，其他平台使用组件比较。
pub fn path_starts_with(path: &Path, root: &Path) -> bool {
    #[cfg(windows)]
    {
        let path_text = path.to_string_lossy().replace('\\', "/").to_lowercase();
        let root_text = root.to_string_lossy().replace('\\', "/").to_lowercase();
        path_text == root_text || path_text.starts_with(&(root_text + "/"))
    }
    #[cfg(not(windows))]
    {
        path.starts_with(root)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn resolved_guard_pins_parent_until_operation_finishes() {
        let root = temporary_test_directory("pinned-parent");
        let parent = root.join("data");
        std::fs::create_dir_all(&parent).unwrap();
        let path = parent.join("input.txt");
        std::fs::write(&path, "safe").unwrap();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let checked = guard.guard_resolve(&path).unwrap();
        assert!(std::fs::rename(&parent, root.join("moved")).is_err());
        assert_eq!(checked.read_bytes().unwrap(), b"safe");
        drop(checked);
        std::fs::rename(&parent, root.join("moved")).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn full_access_system_opt_in_keeps_root_confinement() {
        let root = if cfg!(windows) {
            std::path::PathBuf::from("C:/Windows")
        } else {
            std::path::PathBuf::from("/etc")
        };
        let path = root.join("hosts");
        let restricted = super::PathGuard::new([root.clone()]).unwrap();
        assert!(restricted.guard(&path).is_err());
        let full = restricted.with_system_path_access();
        assert!(full.guard(&path).is_ok());
        assert!(full.guard(root.join("../outside.txt")).is_err());
    }
    use super::*;
    use crate::PermissionError;
    use std::path::{Path, PathBuf};

    /// 校验根目录内路径允许通过。
    #[test]
    fn allows_path_inside_root() {
        let guard = PathGuard::new([PathBuf::from("/workspace")]).unwrap();
        let path = guard.guard("/workspace/src/lib.rs").unwrap();
        assert!(path.normalized.ends_with("src/lib.rs"));
    }

    /// 校验根目录外路径被拒绝。
    #[test]
    fn denies_path_outside_root() {
        let guard = PathGuard::new([PathBuf::from("/workspace")]).unwrap();
        assert!(matches!(
            guard.guard("/other/file.txt"),
            Err(PermissionError::OutsideAllowedRoots { .. })
        ));
    }

    /// 校验点号路径会被折叠。
    #[test]
    fn normalizes_dot_segments() {
        assert_eq!(
            normalize_path(&PathBuf::from("/workspace/a/../b")),
            PathBuf::from("/workspace/b")
        );
    }

    /// 校验禁止目录被拒绝。
    #[test]
    fn denies_forbidden_paths() {
        let guard = PathGuard::new([PathBuf::from("/workspace")]).unwrap();
        // Unix 系统目录
        assert!(guard.guard("/etc/passwd").is_err());
        assert!(guard.guard("/sys/kernel").is_err());
        assert!(guard.guard("/proc/1/status").is_err());
    }

    /// 校验 guard_resolve 在文件不存在时回退。
    #[test]
    fn guard_resolve_falls_back_on_missing() {
        let guard = PathGuard::new([PathBuf::from("/workspace")]).unwrap();
        // 不存在的文件应返回原始校验结果
        let result = guard.guard_resolve("/workspace/nonexistent.txt");
        assert!(result.is_ok());
    }

    fn temporary_test_directory(label: &str) -> PathBuf {
        let unique = format!(
            "poem-path-guard-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let path = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn guard_resolve_denies_symlink_escape_for_existing_target() {
        use std::os::unix::fs::symlink;

        let base = temporary_test_directory("existing");
        let workspace = base.join("workspace");
        let outside = base.join("outside");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), b"secret").unwrap();
        symlink(&outside, workspace.join("link")).unwrap();

        let guard = PathGuard::new([workspace.clone()]).unwrap();
        assert!(matches!(
            guard.guard_resolve(workspace.join("link/secret.txt")),
            Err(PermissionError::OutsideAllowedRoots { .. })
        ));
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn guard_resolve_denies_symlink_escape_for_missing_write_target() {
        use std::os::unix::fs::symlink;

        let base = temporary_test_directory("missing");
        let workspace = base.join("workspace");
        let outside = base.join("outside");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        symlink(&outside, workspace.join("link")).unwrap();

        let guard = PathGuard::new([workspace.clone()]).unwrap();
        assert!(matches!(
            guard.guard_resolve(workspace.join("link/new/deep/file.txt")),
            Err(PermissionError::OutsideAllowedRoots { .. })
        ));
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn guard_resolve_denies_windows_directory_reparse_escape() {
        use std::os::windows::fs::symlink_dir;

        let base = temporary_test_directory("windows-reparse");
        let workspace = base.join("workspace");
        let outside = base.join("outside");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        if symlink_dir(&outside, workspace.join("link")).is_err() {
            let _ = std::fs::remove_dir_all(base);
            return;
        }

        let guard = PathGuard::new([workspace.clone()]).unwrap();
        assert!(matches!(
            guard.guard_resolve(workspace.join("link/new.txt")),
            Err(PermissionError::OutsideAllowedRoots { .. })
        ));
        std::fs::remove_dir_all(base).unwrap();
    }

    /// 校验 Windows 路径禁止目录。
    #[test]
    fn is_forbidden_detects_windows_paths() {
        assert!(is_forbidden_path(Path::new("C:\\Windows\\System32")));
        assert!(is_forbidden_path(Path::new("C:\\Program Files\\app")));
        assert!(!is_forbidden_path(Path::new("C:\\Users\\user")));
    }

    /// 校验禁止目录前缀必须按路径段匹配。
    #[test]
    fn forbidden_paths_require_component_boundary() {
        assert!(!is_forbidden_path(Path::new("/etcetera/project")));
        assert!(!is_forbidden_path(Path::new("C:\\WindowsApps\\tool")));
        assert!(is_forbidden_path(Path::new("/etc/passwd")));
    }
}
#[cfg(test)]
mod bounded_read_tests {
    use super::*;
    #[test]
    fn verified_handle_read_enforces_size_and_root() {
        let root = std::env::temp_dir().join(format!("poem-bounded-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("document.txt");
        std::fs::write(&path, b"document").unwrap();
        let guard = PathGuard::new([root.clone()]).unwrap();
        let checked = guard.guard_resolve(&path).unwrap();
        assert_eq!(checked.read_bytes_limited(8).unwrap(), b"document");
        assert_eq!(
            checked.read_bytes_limited(7).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        assert!(
            guard
                .guard_resolve(root.parent().unwrap().join("outside.txt"))
                .is_err()
        );
        drop(checked);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
