//! Linux 发行版检测模块。
//!
//! 借鉴 PoemAI TypeScript 项目的 distro 检测模式：
//! - 解析 /etc/os-release
//! - 获取内核版本

use std::fs;

/// Linux 发行版信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistroInfo {
    /// 发行版 ID（如 "ubuntu", "debian", "fedora"）。
    pub id: String,
    /// 发行版版本（如 "22.04", "11"）。
    pub version_id: String,
    /// 发行版名称（如 "Ubuntu", "Debian GNU/Linux"）。
    pub name: String,
    /// 内核版本。
    pub kernel_version: String,
}

/// 检测 Linux 发行版信息。
///
/// 解析 /etc/os-release 文件。
pub fn detect_distro() -> Option<DistroInfo> {
    if !cfg!(target_os = "linux") {
        return None;
    }

    let content = fs::read_to_string("/etc/os-release").ok()?;

    let mut id = String::new();
    let mut version_id = String::new();
    let mut name = String::new();

    for line in content.lines() {
        if line.starts_with("ID=") {
            id = line.trim_start_matches("ID=").trim_matches('"').to_string();
        } else if line.starts_with("VERSION_ID=") {
            version_id = line
                .trim_start_matches("VERSION_ID=")
                .trim_matches('"')
                .to_string();
        } else if line.starts_with("NAME=") {
            name = line
                .trim_start_matches("NAME=")
                .trim_matches('"')
                .to_string();
        }
    }

    if id.is_empty() {
        return None;
    }

    // 获取内核版本
    let kernel_version = get_kernel_version();

    Some(DistroInfo {
        id,
        version_id,
        name,
        kernel_version,
    })
}

/// 获取内核版本。
fn get_kernel_version() -> String {
    // 使用 uname -r 的 Rust 实现
    #[cfg(target_os = "linux")]
    {
        // 尝试从 /proc/version 获取
        if let Ok(content) = fs::read_to_string("/proc/version") {
            // 格式: Linux version 5.15.0-... (...)
            if let Some(version_part) = content.split_whitespace().nth(2) {
                return version_part.to_string();
            }
        }
    }

    // 回退到默认值
    "unknown".to_string()
}

/// 检测是否为特定发行版。
pub fn is_distro(distro_id: &str) -> bool {
    detect_distro()
        .map(|info| info.id == distro_id)
        .unwrap_or(false)
}

/// 检测是否为 Debian 系发行版（Debian, Ubuntu, Mint 等）。
pub fn is_debian_family() -> bool {
    detect_distro()
        .map(|info| {
            matches!(
                info.id.as_str(),
                "debian" | "ubuntu" | "linuxmint" | "pop" | "raspbian"
            )
        })
        .unwrap_or(false)
}

/// 检测是否为 RedHat 系发行版（Fedora, CentOS, RHEL 等）。
pub fn is_redhat_family() -> bool {
    detect_distro()
        .map(|info| {
            matches!(
                info.id.as_str(),
                "fedora" | "centos" | "rhel" | "rocky" | "alma"
            )
        })
        .unwrap_or(false)
}

/// 检测是否为 Arch 系发行版。
pub fn is_arch_family() -> bool {
    detect_distro()
        .map(|info| matches!(info.id.as_str(), "arch" | "manjaro" | "endeavouros"))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_distro_detection_on_non_linux() {
        if !cfg!(target_os = "linux") {
            assert!(detect_distro().is_none());
        }
    }

    #[test]
    fn test_is_debian_family() {
        if !cfg!(target_os = "linux") {
            assert!(!is_debian_family());
        }
    }

    #[test]
    fn test_is_redhat_family() {
        if !cfg!(target_os = "linux") {
            assert!(!is_redhat_family());
        }
    }
}
