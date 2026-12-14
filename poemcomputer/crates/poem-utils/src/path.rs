//! 路径工具函数。
//!
//! 本模块对齐 TS 路径工具，提供路径操作工具。

use std::path::{Component, Path, PathBuf};

/// 获取文件名。
pub fn filename(path: &Path) -> Option<&str> {
    path.file_name().and_then(|n| n.to_str())
}

/// 获取文件扩展名。
pub fn extension(path: &Path) -> Option<&str> {
    path.extension().and_then(|e| e.to_str())
}

/// 获取不带扩展名的文件名。
pub fn stem(path: &Path) -> Option<&str> {
    path.file_stem().and_then(|s| s.to_str())
}

/// 获取父目录。
pub fn parent(path: &Path) -> Option<&Path> {
    path.parent()
}

/// 连接路径。
pub fn join(base: &Path, component: &str) -> PathBuf {
    base.join(component)
}

/// 判断路径是否为绝对路径。
pub fn is_absolute(path: &Path) -> bool {
    path.is_absolute()
}

/// 判断路径是否为相对路径。
pub fn is_relative(path: &Path) -> bool {
    path.is_relative()
}

/// 规范化路径（去除 `.` 和 `..`）。
pub fn normalize(path: &Path) -> PathBuf {
    let mut output = PathBuf::new();
    let mut normal_depth = 0usize;
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if normal_depth > 0 {
                    output.pop();
                    normal_depth -= 1;
                } else if !has_root_or_prefix(&output) {
                    output.push(Component::ParentDir.as_os_str());
                }
            }
            Component::Normal(value) => {
                output.push(value);
                normal_depth += 1;
            }
            Component::RootDir | Component::Prefix(_) => {
                output.push(component.as_os_str());
                normal_depth = 0;
            }
        }
    }
    output
}

fn has_root_or_prefix(path: &Path) -> bool {
    path.components()
        .any(|component| matches!(component, Component::RootDir | Component::Prefix(_)))
}

/// 获取相对路径。
pub fn relative_to(path: &Path, base: &Path) -> Option<PathBuf> {
    pathdiff::diff_paths(path, base)
}

/// 判断路径是否以指定前缀开头。
pub fn starts_with(path: &Path, prefix: &Path) -> bool {
    path.starts_with(prefix)
}

/// 将路径转换为字符串。
pub fn to_string(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

/// 从字符串创建路径。
pub fn from_string(s: &str) -> PathBuf {
    PathBuf::from(s)
}

/// 判断路径是否存在。
pub fn exists(path: &Path) -> bool {
    path.exists()
}

/// 判断路径是否为文件。
pub fn is_file(path: &Path) -> bool {
    path.is_file()
}

/// 判断路径是否为目录。
pub fn is_dir(path: &Path) -> bool {
    path.is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_filename() {
        assert_eq!(filename(Path::new("/home/user/file.txt")), Some("file.txt"));
    }

    #[test]
    fn test_extension() {
        assert_eq!(extension(Path::new("file.txt")), Some("txt"));
    }

    #[test]
    fn test_stem() {
        assert_eq!(stem(Path::new("file.txt")), Some("file"));
    }

    #[test]
    fn test_normalize() {
        assert_eq!(
            normalize(Path::new("/home/user/../user/./file.txt")),
            PathBuf::from("/home/user/file.txt")
        );
    }

    #[test]
    fn normalize_preserves_unresolved_parent_segments_like_node_path_normalize() {
        assert_eq!(
            normalize(Path::new("../file.txt")),
            PathBuf::from("../file.txt")
        );
        assert_eq!(normalize(Path::new("a/../../b")), PathBuf::from("../b"));
    }

    #[test]
    fn normalize_does_not_drop_root_when_parent_segment_crosses_above_root() {
        let normalized = normalize(Path::new("/../file.txt"));
        assert!(matches!(
            normalized.components().next(),
            Some(Component::RootDir)
        ));
        assert!(normalized.ends_with("file.txt"));

        #[cfg(windows)]
        {
            assert_eq!(
                normalize(Path::new(r"C:\..\file.txt")),
                PathBuf::from(r"C:\file.txt")
            );
        }
    }

    #[test]
    fn test_join() {
        assert_eq!(
            join(Path::new("/home"), "user"),
            PathBuf::from("/home/user")
        );
    }
}
