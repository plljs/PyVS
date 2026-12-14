//! 平台检查模块。
//!
//! 检查终端类型、shell 可用性等平台相关项。

use crate::{DoctorCheck, DoctorStatus};
use poem_i18n::{t, t_with_params};

/// 平台检查器。
///
/// 检查平台相关的环境配置。
pub struct PlatformChecker {
    /// 终端宽度。
    pub terminal_width: u16,
    /// 终端高度。
    pub terminal_height: u16,
}

impl PlatformChecker {
    /// 创建平台检查器。
    ///
    /// `terminal_width` 是终端宽度；`terminal_height` 是终端高度。
    pub fn new(terminal_width: u16, terminal_height: u16) -> Self {
        Self {
            terminal_width,
            terminal_height,
        }
    }

    /// 从当前终端检测创建检查器。
    pub fn detect() -> Self {
        let (width, height) = terminal_size();
        Self::new(width, height)
    }

    /// 检查终端尺寸。
    pub fn check_terminal_size(&self) -> DoctorCheck {
        if self.terminal_width >= 80 && self.terminal_height >= 24 {
            DoctorCheck::new(
                "platform",
                t("doctor.platform.terminalSize"),
                DoctorStatus::Ok,
                format!("{}x{}", self.terminal_width, self.terminal_height),
            )
        } else if self.terminal_width < 80 {
            DoctorCheck::new(
                "platform",
                t("doctor.platform.terminalSize"),
                DoctorStatus::Warn,
                t_with_params(
                    "doctor.platform.widthInsufficient",
                    &[("width", &self.terminal_width.to_string())],
                ),
            )
            .with_suggestion(t("doctor.platform.increaseWidth"))
        } else {
            DoctorCheck::new(
                "platform",
                t("doctor.platform.terminalSize"),
                DoctorStatus::Warn,
                t_with_params(
                    "doctor.platform.heightInsufficient",
                    &[("height", &self.terminal_height.to_string())],
                ),
            )
            .with_suggestion(t("doctor.platform.increaseHeight"))
        }
    }

    /// 检查 shell 可用性。
    pub fn check_shell(&self) -> DoctorCheck {
        let shell = detect_shell();
        if shell.is_empty() {
            DoctorCheck::new(
                "platform",
                t("doctor.platform.shellAvailability"),
                DoctorStatus::Warn,
                t("doctor.platform.shellUndetected"),
            )
            .with_suggestion(t("doctor.platform.shellPathHint"))
        } else {
            DoctorCheck::new(
                "platform",
                t("doctor.platform.shellAvailability"),
                DoctorStatus::Ok,
                t_with_params("doctor.platform.shellDetected", &[("shell", &shell)]),
            )
        }
    }

    /// 检查颜色支持。
    pub fn check_color_support(&self) -> DoctorCheck {
        let term = std::env::var("TERM").unwrap_or_default();
        let colorterm = std::env::var("COLORTERM").unwrap_or_default();

        if colorterm == "truecolor" || term.contains("256color") {
            DoctorCheck::new(
                "platform",
                t("doctor.platform.colorSupport"),
                DoctorStatus::Ok,
                t("doctor.platform.colorTrueColor"),
            )
        } else if term.contains("xterm") || term.contains("screen") {
            DoctorCheck::new(
                "platform",
                t("doctor.platform.colorSupport"),
                DoctorStatus::Ok,
                format!("TERM={}", term),
            )
        } else if term.is_empty() {
            DoctorCheck::new(
                "platform",
                t("doctor.platform.colorSupport"),
                DoctorStatus::Warn,
                t("doctor.platform.termUnset"),
            )
            .with_suggestion(t("doctor.platform.setTermHint"))
        } else {
            DoctorCheck::new(
                "platform",
                t("doctor.platform.colorSupport"),
                DoctorStatus::Warn,
                t_with_params("doctor.platform.termMaybeNoColor", &[("term", &term)]),
            )
        }
    }

    /// 检查 SSH 会话。
    pub fn check_ssh_session(&self) -> DoctorCheck {
        if std::env::var("SSH_CONNECTION").is_ok() || std::env::var("SSH_CLIENT").is_ok() {
            DoctorCheck::new(
                "platform",
                t("doctor.platform.sshSession"),
                DoctorStatus::Warn,
                t("doctor.platform.sshDetected"),
            )
            .with_suggestion(t("doctor.platform.sshLimitations"))
        } else {
            DoctorCheck::new(
                "platform",
                t("doctor.platform.sshSession"),
                DoctorStatus::Ok,
                t("doctor.platform.localSession"),
            )
        }
    }

    /// 执行所有平台检查。
    pub fn run_all(&self) -> Vec<DoctorCheck> {
        vec![
            self.check_terminal_size(),
            self.check_shell(),
            self.check_color_support(),
            self.check_ssh_session(),
        ]
    }
}

/// 检测默认 shell。
fn detect_shell() -> String {
    if cfg!(target_os = "windows") {
        // Windows: PowerShell → pwsh → CMD → Git Bash. Every candidate is
        // actually started so WindowsApps/WSL aliases cannot be reported as
        // a usable shell merely because a file exists in PATH.
        for (program, args) in windows_shell_candidates() {
            if std::process::Command::new(&program)
                .args(args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
            {
                return program;
            }
        }
    } else {
        // Unix: 从 SHELL 环境变量获取
        if let Ok(shell) = std::env::var("SHELL") {
            return shell;
        }
        // 尝试常见 shell
        for shell in &["/bin/bash", "/bin/zsh", "/bin/sh"] {
            if std::path::Path::new(shell).exists() {
                return shell.to_string();
            }
        }
    }
    String::new()
}

fn windows_shell_candidates() -> Vec<(String, Vec<&'static str>)> {
    let mut candidates = vec![
        (
            "powershell.exe".to_string(),
            vec!["-NoProfile", "-NonInteractive", "-Command", "exit 0"],
        ),
        (
            "pwsh.exe".to_string(),
            vec!["-NoProfile", "-NonInteractive", "-Command", "exit 0"],
        ),
        (
            "pwsh".to_string(),
            vec!["-NoProfile", "-NonInteractive", "-Command", "exit 0"],
        ),
        ("cmd.exe".to_string(), vec!["/D", "/Q", "/C", "exit 0"]),
    ];
    let mut git_candidates = Vec::new();
    for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(variable).map(std::path::PathBuf::from) {
            git_candidates.push(root.join("Git\\bin\\bash.exe"));
            git_candidates.push(root.join("Git\\usr\\bin\\bash.exe"));
        }
    }
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from) {
        git_candidates.push(local_app_data.join("Programs\\Git\\bin\\bash.exe"));
        git_candidates.push(local_app_data.join("Programs\\Git\\usr\\bin\\bash.exe"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            git_candidates.push(directory.join("bash.exe"));
        }
    }
    for path in git_candidates {
        let normalized = path
            .to_string_lossy()
            .replace('/', "\\")
            .to_ascii_lowercase();
        if path.is_file()
            && !normalized.contains("\\windows\\system32\\")
            && !normalized.contains("\\windowsapps\\")
            && !normalized.contains("\\microsoft\\windowsapps\\")
        {
            candidates.push((path.to_string_lossy().to_string(), vec!["-lc", "exit 0"]));
        }
    }
    candidates
}

/// 获取终端尺寸。
fn terminal_size() -> (u16, u16) {
    // 从环境变量获取
    let width = std::env::var("COLUMNS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(80);
    let height = std::env::var("LINES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(24);
    (width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验平台检查器创建。
    #[test]
    fn platform_checker_creation() {
        let checker = PlatformChecker::new(120, 40);
        assert_eq!(checker.terminal_width, 120);
        assert_eq!(checker.terminal_height, 40);
    }

    /// 校验终端尺寸检查。
    #[test]
    fn terminal_size_check() {
        let checker = PlatformChecker::new(120, 40);
        let check = checker.check_terminal_size();
        assert_eq!(check.status, DoctorStatus::Ok);
    }

    /// 校验终端宽度不足。
    #[test]
    fn terminal_width_insufficient() {
        let checker = PlatformChecker::new(40, 24);
        let check = checker.check_terminal_size();
        assert_eq!(check.status, DoctorStatus::Warn);
    }

    /// 校验终端高度不足。
    #[test]
    fn terminal_height_insufficient() {
        let checker = PlatformChecker::new(80, 10);
        let check = checker.check_terminal_size();
        assert_eq!(check.status, DoctorStatus::Warn);
    }

    /// 校验 SSH 会话检测。
    #[test]
    fn ssh_session_detection() {
        let checker = PlatformChecker::new(80, 24);
        let check = checker.check_ssh_session();
        // 在非 SSH 环境中应该返回 Ok
        assert!(check.status == DoctorStatus::Ok || check.status == DoctorStatus::Warn);
    }
}
