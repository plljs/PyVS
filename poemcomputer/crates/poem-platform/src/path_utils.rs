//! 路径规范化模块。
//!
//! 统一路径分隔符、处理 ~ 展开。

use crate::PlatformKind;
use std::path::{Path, PathBuf};

/// 路径规范化器。
pub struct PathNormalizer {
    /// 平台类型。
    kind: PlatformKind,
}

impl PathNormalizer {
    /// 创建路径规范化器。
    pub fn new(kind: PlatformKind) -> Self {
        Self { kind }
    }

    /// 从当前平台创建。
    pub fn detect() -> Self {
        Self::new(PlatformKind::detect())
    }

    /// 规范化路径分隔符。
    ///
    /// `path` 是输入路径；返回值统一分隔符。
    pub fn normalize(&self, path: &str) -> String {
        match self.kind {
            PlatformKind::Windows => path.replace('/', "\\"),
            _ => path.replace('\\', "/"),
        }
    }

    /// 转换为跨平台标准形式（使用 `/`）。
    pub fn to_forward_slash(path: &str) -> String {
        path.replace('\\', "/")
    }

    /// 展开 ~ 为用户主目录。
    ///
    /// `path` 是输入路径；返回值展开 ~ 前缀。
    pub fn expand_tilde(&self, path: &str) -> PathBuf {
        if (path.starts_with("~/") || path == "~")
            && let Some(home) = self.home_dir()
        {
            let rest = if path == "~" { "" } else { &path[2..] };
            return home.join(rest);
        }
        PathBuf::from(path)
    }

    /// 获取用户主目录。
    fn home_dir(&self) -> Option<PathBuf> {
        match self.kind {
            PlatformKind::Windows => std::env::var("USERPROFILE").ok().map(PathBuf::from),
            _ => std::env::var("HOME").ok().map(PathBuf::from),
        }
    }

    /// 判断路径是否为绝对路径。
    pub fn is_absolute(&self, path: &str) -> bool {
        let p = Path::new(path);
        if p.is_absolute() {
            return true;
        }
        // Windows 盘符路径
        if self.kind.is_windows() && path.len() >= 2 && path.as_bytes()[1] == b':' {
            return true;
        }
        false
    }

    /// 获取路径的文件名。
    pub fn filename(path: &str) -> Option<&str> {
        Path::new(path).file_name().and_then(|f| f.to_str())
    }

    /// 获取路径的扩展名。
    pub fn extension(path: &str) -> Option<&str> {
        Path::new(path).extension().and_then(|e| e.to_str())
    }
}

/// 连接路径。
///
/// `base` 是基础路径；`relative` 是相对路径。返回统一分隔符的结果。
pub fn join_paths(base: &str, relative: &str) -> String {
    let base_path = Path::new(base);
    let joined = base_path.join(relative).to_string_lossy().to_string();
    PathNormalizer::to_forward_slash(&joined)
}

/// 获取相对路径。
///
/// `path` 是目标路径；`base` 是基础路径。
pub fn relative_path(path: &str, base: &str) -> Option<String> {
    let path = Path::new(path);
    let base = Path::new(base);
    diff_paths(path, base).map(|p| p.to_string_lossy().to_string())
}

/// 简单的相对路径计算。
fn diff_paths(path: &Path, base: &Path) -> Option<PathBuf> {
    let path_components: Vec<_> = path.components().collect();
    let base_components: Vec<_> = base.components().collect();

    // 找到共同前缀
    let common_len = path_components
        .iter()
        .zip(base_components.iter())
        .take_while(|(a, b)| a == b)
        .count();

    if common_len == 0 {
        return Some(path.to_path_buf());
    }

    let mut result = PathBuf::new();
    // 添加 .. 以跳出 base
    for _ in common_len..base_components.len() {
        result.push("..");
    }
    // 添加 path 的剩余部分
    for component in &path_components[common_len..] {
        result.push(component);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验路径规范化。
    #[test]
    fn path_normalization() {
        let normalizer = PathNormalizer::new(PlatformKind::Windows);
        assert_eq!(normalizer.normalize("a/b/c"), "a\\b\\c");

        let normalizer = PathNormalizer::new(PlatformKind::Linux);
        assert_eq!(normalizer.normalize("a\\b\\c"), "a/b/c");
    }

    /// 校验 ~ 展开。
    #[test]
    fn tilde_expansion() {
        let normalizer = PathNormalizer::detect();
        let expanded = normalizer.expand_tilde("~/test");
        // 在有 HOME 环境变量的系统上应该展开
        if std::env::var("HOME").is_ok() || std::env::var("USERPROFILE").is_ok() {
            assert!(!expanded.to_string_lossy().starts_with("~"));
        }
    }

    /// 校验绝对路径判断。
    #[test]
    fn absolute_path_check() {
        let normalizer = PathNormalizer::new(PlatformKind::Windows);
        assert!(normalizer.is_absolute("C:\\Users"));
        assert!(!normalizer.is_absolute("relative/path"));
    }

    /// 校验文件名提取。
    #[test]
    fn filename_extraction() {
        assert_eq!(
            PathNormalizer::filename("/path/to/file.txt"),
            Some("file.txt")
        );
        // Windows 上 "/path/to/" 仍返回 "to"，Linux 上返回 None
        #[cfg(not(windows))]
        assert_eq!(PathNormalizer::filename("/path/to/"), None);
        #[cfg(windows)]
        assert_eq!(PathNormalizer::filename("/path/to/"), Some("to"));
    }

    /// 校验扩展名提取。
    #[test]
    fn extension_extraction() {
        assert_eq!(PathNormalizer::extension("file.txt"), Some("txt"));
        assert_eq!(PathNormalizer::extension("file"), None);
    }

    /// 校验路径连接。
    #[test]
    fn path_join() {
        assert_eq!(join_paths("/base", "relative"), "/base/relative");
    }
}
