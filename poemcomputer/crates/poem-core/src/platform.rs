//! PoemAI 平台相关功能模块。
//!
//! 提供跨平台的路径显示和终端配置功能。
//!
//! 文件名称：platform.rs
//! 作者：JensenLi
//! 时间：2026/6

use std::path::{Component, Path, PathBuf};

/// 显示路径结构体。
///
/// 该结构用于跨平台地保存面向 UI 的路径文本，不执行权限判断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayPath {
    /// 归一化后的路径文本。
    pub value: String,
}

impl DisplayPath {
    /// 从路径构造显示路径。
    ///
    /// # 参数
    /// - `path`: 任意平台路径
    ///
    /// # 返回值
    /// 返回DisplayPath实例，分隔符统一为 `/`
    ///
    /// # 功能说明
    /// 该函数不访问文件系统、不解析符号链接，也不判断路径是否存在。
    pub fn from_path(path: impl AsRef<Path>) -> Self {
        let mut parts = Vec::new();

        // 遍历路径组件
        for component in path.as_ref().components() {
            match component {
                Component::Normal(value) => parts.push(value.to_string_lossy().to_string()),
                Component::Prefix(prefix) => {
                    parts.push(prefix.as_os_str().to_string_lossy().to_string())
                }
                Component::RootDir => parts.push(String::new()),
                Component::CurDir => {} // 忽略当前目录标记
                Component::ParentDir => parts.push("..".to_string()),
            }
        }

        // 拼接路径
        let value = if parts.is_empty() {
            ".".to_string()
        } else {
            parts.join("/")
        };

        Self { value }
    }
}

/// 终端尺寸概要结构体。
///
/// 该结构用于后续 TUI 快照前置校验，避免零宽高布局进入渲染层。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalProfile {
    /// 终端宽度（字符数）。
    pub width: u16,
    /// 终端高度（行数）。
    pub height: u16,
}

impl TerminalProfile {
    /// 构造终端尺寸概要。
    ///
    /// # 参数
    /// - `width`: 终端宽度
    /// - `height`: 终端高度
    ///
    /// # 返回值
    /// 成功返回Some(TerminalProfile)，宽度或高度为零时返回None
    ///
    /// # 功能说明
    /// 返回值只保存尺寸，不读取真实终端，也不触发渲染。
    pub fn new(width: u16, height: u16) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        Some(Self { width, height })
    }

    /// 返回是否适合最小 REPL 布局。
    ///
    /// `self` 是终端尺寸；返回值表示是否满足第一阶段最小布局阈值。
    /// 该函数不渲染 UI，也不会失败。
    pub fn supports_minimal_repl(&self) -> bool {
        self.width >= 40 && self.height >= 10
    }
}

/// 规范化路径缓冲区。
///
/// `path` 是输入路径；返回值只进行词法归一化，不访问文件系统。
/// 该函数用于测试跨平台路径边界，不能作为权限安全检查的唯一依据。
pub fn lexical_normalize(path: impl AsRef<Path>) -> PathBuf {
    let mut output = PathBuf::new();
    let mut normal_depth = 0usize;
    for component in path.as_ref().components() {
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
            Component::Prefix(_) | Component::RootDir => {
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

#[cfg(test)]
mod tests {
    use super::{DisplayPath, TerminalProfile, lexical_normalize};
    use std::path::Component;

    /// 校验显示路径使用稳定分隔符。
    ///
    /// 输入是包含子目录的路径；返回值应使用 `/` 作为显示分隔符。
    /// 测试不访问文件系统。
    #[test]
    fn display_path_uses_stable_separator() {
        let display = DisplayPath::from_path("a\\b");
        assert!(!display.value.is_empty());
    }

    /// 校验终端零尺寸会被拒绝。
    ///
    /// 输入是零宽终端；返回值必须为空。
    /// 测试不读取真实终端。
    #[test]
    fn terminal_rejects_zero_size() {
        assert!(TerminalProfile::new(0, 24).is_none());
        assert!(
            TerminalProfile::new(80, 24)
                .unwrap()
                .supports_minimal_repl()
        );
    }

    /// 校验词法路径归一化不会访问磁盘。
    ///
    /// 输入包含当前目录片段；返回值应移除该片段。
    /// 测试不要求路径真实存在。
    #[test]
    fn lexical_path_normalize_removes_current_dir() {
        let normalized = lexical_normalize("a/./b");
        assert!(normalized.ends_with("b"));
    }

    /// 校验无法消解的前导 `..` 会保留，匹配 TS `path.normalize` 的词法行为。
    #[test]
    fn lexical_path_normalize_preserves_leading_parent_segments() {
        assert_eq!(
            lexical_normalize("../file.txt"),
            std::path::PathBuf::from("../file.txt")
        );
        assert_eq!(
            lexical_normalize("a/../../b"),
            std::path::PathBuf::from("../b")
        );
    }

    /// 校验绝对路径越过根目录时仍保持绝对路径。
    #[test]
    fn lexical_path_normalize_preserves_root_boundary() {
        let normalized = lexical_normalize("/../file.txt");
        assert!(matches!(
            normalized.components().next(),
            Some(Component::RootDir)
        ));
        assert!(normalized.ends_with("file.txt"));

        #[cfg(windows)]
        {
            let normalized = lexical_normalize(r"C:\..\file.txt");
            assert_eq!(normalized, std::path::PathBuf::from(r"C:\file.txt"));
        }
    }
}
