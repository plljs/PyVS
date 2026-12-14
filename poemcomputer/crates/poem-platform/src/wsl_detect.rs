//! WSL (Windows Subsystem for Linux) 检测模块。
//!
//! 借鉴 PoemAI TypeScript 项目的 WSL 检测模式：
//! - 解析 /proc/version 检测 WSL
//! - 检测 WSL 版本（1 或 2）

use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

/// WSL 检测结果缓存。
static WSL_STATE: OnceLock<Option<WslInfo>> = OnceLock::new();

/// WSL 信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WslInfo {
    /// WSL 版本（1 或 2）。
    pub version: u8,
    /// WSL 发行版名称。
    pub distro: String,
    /// 是否在 WSL 中。
    pub is_wsl: bool,
}

/// 检测是否在 WSL 中。
///
/// 通过解析 /proc/version 检测。
pub fn is_wsl() -> bool {
    detect_wsl().is_some()
}

/// 获取 WSL 信息。
///
/// 返回 WSL 版本和发行版信息，如果不是 WSL 则返回 None。
pub fn detect_wsl() -> Option<WslInfo> {
    WSL_STATE
        .get_or_init(|| {
            if !cfg!(target_os = "linux") {
                return None;
            }

            // 读取 /proc/version
            let version_content = fs::read_to_string("/proc/version").ok()?;

            // WSL 标记：Microsoft 或 WSL
            if !version_content.contains("Microsoft") && !version_content.contains("WSL") {
                return None;
            }

            // 检测 WSL 版本
            let version = detect_wsl_version(&version_content);

            // 检测发行版
            let distro = detect_wsl_distro();

            Some(WslInfo {
                version,
                distro,
                is_wsl: true,
            })
        })
        .clone()
}

/// 检测 WSL 版本。
fn detect_wsl_version(version_content: &str) -> u8 {
    // WSL2 通常有 "WSL2" 或 "microsoft-standard-WSL2" 标记
    if version_content.contains("WSL2") || version_content.contains("microsoft-standard-WSL2") {
        return 2;
    }

    // 通过其他方式检测 WSL2
    // WSL2 有 /proc/sys/fs/binfmt_misc/WSLInterop_interpreter
    if fs::read_to_string("/proc/sys/fs/binfmt_misc/WSLInterop_interpreter").is_ok() {
        return 2;
    }

    // 默认为 WSL1
    1
}

/// 检测 WSL 发行版名称。
fn detect_wsl_distro() -> String {
    // 从 /etc/os-release 获取
    if let Ok(content) = fs::read_to_string("/etc/os-release") {
        for line in content.lines() {
            if line.starts_with("NAME=") {
                let name = line.trim_start_matches("NAME=").trim_matches('"');
                return name.to_string();
            }
        }
    }

    // 从 /proc/version 获取
    if let Ok(content) = fs::read_to_string("/proc/version") {
        // 例如: Linux version 5.15.0-... (user@host) (gcc version ...) #1 SMP Wed Apr 26 17:15:38 UTC 2023
        // 可能包含 Ubuntu, Debian 等
        for distro in &[
            "Ubuntu", "Debian", "Kali", "Alpine", "Arch", "Fedora", "CentOS",
        ] {
            if content.contains(distro) {
                return distro.to_string();
            }
        }
    }

    "Unknown".to_string()
}

/// 获取 Windows 用户目录路径（从 WSL）。
///
/// 在 WSL2 中，可以通过 /mnt/c/Users/... 访问 Windows 文件。
pub fn get_windows_user_dir() -> Option<PathBuf> {
    if !is_wsl() {
        return None;
    }

    // 从 WSL 环境变量获取 Windows 用户目录
    if let Ok(winpath) = std::env::var("WINPATH") {
        return Some(PathBuf::from(winpath));
    }

    // 尝试从 USERPROFILE 环境变量获取
    if let Ok(userprofile) = std::env::var("USERPROFILE") {
        // 需要转换为 WSL 路径
        let wsl_path = convert_windows_path_to_wsl(&userprofile);
        return Some(PathBuf::from(wsl_path));
    }

    // 默认假设 C:\Users\<username>
    if let Ok(username) = std::env::var("USER") {
        let wsl_path = format!("/mnt/c/Users/{}/", username);
        if PathBuf::from(&wsl_path).exists() {
            return Some(PathBuf::from(wsl_path));
        }
    }

    None
}

/// 将 Windows 路径转换为 WSL 路径。
///
/// 例如: C:\Users\test -> /mnt/c/Users/test
pub fn convert_windows_path_to_wsl(path: &str) -> String {
    let path = path.replace('\\', "/");

    // 处理盘符
    if path.len() >= 2 && path.as_bytes()[1] == b':' {
        let drive = path.as_bytes()[0].to_ascii_lowercase();
        let rest = &path[2..];
        format!("/mnt/{}/{}", drive as char, rest.trim_start_matches('/'))
    } else {
        path
    }
}

/// 将 WSL 路径转换为 Windows 路径。
///
/// 例如: /mnt/c/Users/test -> C:\Users\test
pub fn convert_wsl_path_to_windows(path: &str) -> String {
    if let Some(mounted) = path.strip_prefix("/mnt/") {
        let bytes = mounted.as_bytes();
        if let Some(drive) = bytes.first().copied().filter(u8::is_ascii_alphabetic)
            && (bytes.len() == 1 || bytes.get(1) == Some(&b'/'))
        {
            let rest = mounted[1..].trim_start_matches('/').replace('/', "\\");
            let drive = drive.to_ascii_uppercase() as char;
            return if rest.is_empty() {
                format!("{drive}:\\")
            } else {
                format!("{drive}:\\{rest}")
            };
        }
    }
    path.replace('/', "\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_windows_path_conversion() {
        let wsl_path = convert_windows_path_to_wsl("C:\\Users\\test");
        assert_eq!(wsl_path, "/mnt/c/Users/test");

        let wsl_path = convert_windows_path_to_wsl("D:\\Projects\\app");
        assert_eq!(wsl_path, "/mnt/d/Projects/app");
    }

    #[test]
    fn test_wsl_path_conversion() {
        let win_path = convert_wsl_path_to_windows("/mnt/c/Users/test");
        assert_eq!(win_path, "C:\\Users\\test");

        let win_path = convert_wsl_path_to_windows("/mnt/d/Projects/app");
        assert_eq!(win_path, "D:\\Projects\\app");

        assert_eq!(convert_wsl_path_to_windows("/mnt/c"), "C:\\");
        assert_eq!(convert_wsl_path_to_windows("/mnt/c/"), "C:\\");
        assert_eq!(
            convert_wsl_path_to_windows("/mnt/not-a-drive/path"),
            "\\mnt\\not-a-drive\\path"
        );
    }

    #[test]
    fn test_is_wsl_on_non_linux() {
        // 在非 Linux 平台上，应该返回 false（或 None）
        if !cfg!(target_os = "linux") {
            assert!(!is_wsl());
            assert!(detect_wsl().is_none());
        }
    }
}
