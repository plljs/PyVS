//! 版本检查模块。
//!
//! 检查 Rust 版本、协议版本兼容性。

use crate::{DoctorCheck, DoctorStatus};
use poem_i18n::{t, t_with_params};

/// 版本检查器。
///
/// 检查各种版本兼容性。
pub struct VersionChecker {
    /// 当前 PoemAI 版本。
    pub current_version: String,
    /// 最低要求版本。
    pub minimum_version: String,
    /// 协议版本。
    pub protocol_version: Option<String>,
}

impl VersionChecker {
    /// 创建版本检查器。
    ///
    /// `current_version` 是当前版本；`minimum_version` 是最低要求版本。
    pub fn new(current_version: impl Into<String>, minimum_version: impl Into<String>) -> Self {
        Self {
            current_version: current_version.into(),
            minimum_version: minimum_version.into(),
            protocol_version: None,
        }
    }

    /// 设置协议版本。
    pub fn with_protocol_version(mut self, version: impl Into<String>) -> Self {
        self.protocol_version = Some(version.into());
        self
    }

    /// 检查 PoemAI 版本。
    pub fn check_poem_version(&self) -> DoctorCheck {
        if version_gte(&self.current_version, &self.minimum_version) {
            DoctorCheck::new(
                "version",
                t("doctor.version.poemName"),
                DoctorStatus::Ok,
                format!("{} >= {}", self.current_version, self.minimum_version),
            )
        } else {
            DoctorCheck::new(
                "version",
                t("doctor.version.poemName"),
                DoctorStatus::Error,
                format!("{} < {}", self.current_version, self.minimum_version),
            )
            .with_suggestion(t_with_params(
                "doctor.version.upgradeSuggestion",
                &[("version", &self.minimum_version)],
            ))
        }
    }

    /// 检查 Rust 版本。
    pub fn check_rust_version(&self) -> DoctorCheck {
        let rust_version = rust_version_string();
        if rust_version.is_empty() {
            return DoctorCheck::new(
                "version",
                t("doctor.version.rustName"),
                DoctorStatus::Skipped,
                t("doctor.version.rustUndetected"),
            );
        }
        // Rust 1.75+ 支持 async trait
        if version_gte(&rust_version, "1.75.0") {
            DoctorCheck::new(
                "version",
                t("doctor.version.rustName"),
                DoctorStatus::Ok,
                format!("Rust {}", rust_version),
            )
        } else {
            DoctorCheck::new(
                "version",
                t("doctor.version.rustName"),
                DoctorStatus::Warn,
                t_with_params(
                    "doctor.version.rustBelowRecommended",
                    &[("version", &rust_version)],
                ),
            )
            .with_suggestion(t("doctor.version.rustUpgradeHint"))
        }
    }

    /// 检查协议版本。
    pub fn check_protocol_version(&self) -> DoctorCheck {
        match &self.protocol_version {
            Some(version) => {
                if version.starts_with("1.") {
                    DoctorCheck::new(
                        "version",
                        t("doctor.version.protocolName"),
                        DoctorStatus::Ok,
                        t_with_params("doctor.version.protocolOk", &[("version", version)]),
                    )
                } else {
                    DoctorCheck::new(
                        "version",
                        t("doctor.version.protocolName"),
                        DoctorStatus::Warn,
                        t_with_params("doctor.version.protocolUnknown", &[("version", version)]),
                    )
                }
            }
            None => DoctorCheck::new(
                "version",
                t("doctor.version.protocolName"),
                DoctorStatus::Skipped,
                t("doctor.version.protocolUnspecified"),
            ),
        }
    }

    /// 执行所有版本检查。
    pub fn run_all(&self) -> Vec<DoctorCheck> {
        vec![
            self.check_poem_version(),
            self.check_rust_version(),
            self.check_protocol_version(),
        ]
    }
}

/// 简单版本号比较（major.minor.patch）。
///
/// `a` 和 `b` 是语义化版本字符串；返回 `a >= b`。
pub fn version_gte(a: &str, b: &str) -> bool {
    let parse = |s: &str| -> (u32, u32, u32) {
        let parts: Vec<u32> = s.split('.').filter_map(|p| p.parse().ok()).collect();
        (
            parts.first().copied().unwrap_or(0),
            parts.get(1).copied().unwrap_or(0),
            parts.get(2).copied().unwrap_or(0),
        )
    };
    let (a_major, a_minor, a_patch) = parse(a);
    let (b_major, b_minor, b_patch) = parse(b);
    a_major > b_major
        || (a_major == b_major && a_minor > b_minor)
        || (a_major == b_major && a_minor == b_minor && a_patch >= b_patch)
}

/// 获取 Rust 版本字符串。
fn rust_version_string() -> String {
    // 从环境变量或编译时信息获取
    if let Ok(version) = std::env::var("RUSTC_VERSION") {
        return version;
    }
    // 尝试从 rustc --version 获取
    std::process::Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|s| {
            // 提取版本号: "rustc 1.75.0 (abc123 2024-01-01)" -> "1.75.0"
            s.split_whitespace().nth(1).unwrap_or("").to_string()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验版本比较。
    #[test]
    fn version_comparison() {
        assert!(version_gte("1.0.0", "0.9.0"));
        assert!(version_gte("1.0.1", "1.0.0"));
        assert!(!version_gte("0.9.0", "1.0.0"));
        assert!(version_gte("1.0.0", "1.0.0"));
    }

    /// 校验版本检查器。
    #[test]
    fn version_checker_creation() {
        let checker = VersionChecker::new("1.0.0", "0.9.0");
        assert_eq!(checker.current_version, "1.0.0");
        assert_eq!(checker.minimum_version, "0.9.0");
    }

    /// 校验版本通过检查。
    #[test]
    fn version_check_passes() {
        let checker = VersionChecker::new("1.0.0", "0.9.0");
        let check = checker.check_poem_version();
        assert_eq!(check.status, DoctorStatus::Ok);
    }

    /// 校验版本失败检查。
    #[test]
    fn version_check_fails() {
        let checker = VersionChecker::new("0.8.0", "1.0.0");
        let check = checker.check_poem_version();
        assert_eq!(check.status, DoctorStatus::Error);
    }

    /// 校验协议版本检查。
    #[test]
    fn protocol_version_check() {
        let checker = VersionChecker::new("1.0.0", "0.9.0").with_protocol_version("1.0");
        let check = checker.check_protocol_version();
        assert_eq!(check.status, DoctorStatus::Ok);
    }
}
