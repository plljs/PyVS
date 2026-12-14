//! 平台默认 shell 检测模块。
//!
//! Windows: PowerShell/pwsh/CMD/Git Bash, Unix: bash/zsh。

use crate::PlatformKind;

/// 检测到的 shell 信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedShell {
    /// shell 程序路径。
    pub program: String,
    /// shell 类型。
    pub shell_type: ShellType,
    /// 版本字符串（如果可检测）。
    pub version: Option<String>,
}

/// Shell 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellType {
    /// PowerShell。
    PowerShell,
    /// cmd.exe。
    Cmd,
    /// Bash。
    Bash,
    /// Zsh。
    Zsh,
    /// Sh。
    Sh,
    /// Fish。
    Fish,
    /// 未知。
    Unknown,
}

impl ShellType {
    /// 返回 shell 类型名称。
    pub fn name(&self) -> &'static str {
        match self {
            ShellType::PowerShell => "powershell",
            ShellType::Cmd => "cmd",
            ShellType::Bash => "bash",
            ShellType::Zsh => "zsh",
            ShellType::Sh => "sh",
            ShellType::Fish => "fish",
            ShellType::Unknown => "unknown",
        }
    }
}

/// 检测当前平台的默认 shell。
pub fn detect_shell() -> DetectedShell {
    let kind = PlatformKind::detect();
    match kind {
        PlatformKind::Windows => detect_windows_shell(),
        _ => detect_unix_shell(),
    }
}

/// 检测 Windows shell。
pub fn detect_windows_shell() -> DetectedShell {
    // 保持与 poem-shell 内核相同的顺序：PowerShell → pwsh → CMD → Git Bash。
    for (program, shell_type, args) in windows_shell_candidates() {
        let mut command = std::process::Command::new(&program);
        command.args(args);
        if let Ok(output) = command.output()
            && output.status.success()
        {
            let version = if shell_type == ShellType::PowerShell {
                let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
                (!value.is_empty()).then_some(value)
            } else {
                None
            };
            return DetectedShell {
                program,
                shell_type,
                version,
            };
        }
    }

    DetectedShell {
        program: String::new(),
        shell_type: ShellType::Unknown,
        version: None,
    }
}

fn windows_shell_candidates() -> Vec<(String, ShellType, Vec<&'static str>)> {
    let mut candidates = vec![
        (
            "powershell.exe".to_string(),
            ShellType::PowerShell,
            vec![
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$PSVersionTable.PSVersion.ToString()",
            ],
        ),
        (
            "pwsh.exe".to_string(),
            ShellType::PowerShell,
            vec![
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$PSVersionTable.PSVersion.ToString()",
            ],
        ),
        (
            "pwsh".to_string(),
            ShellType::PowerShell,
            vec![
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$PSVersionTable.PSVersion.ToString()",
            ],
        ),
        (
            "cmd.exe".to_string(),
            ShellType::Cmd,
            vec!["/D", "/Q", "/C", "exit 0"],
        ),
    ];
    for path in git_bash_candidates() {
        candidates.push((path, ShellType::Bash, vec!["-lc", "exit 0"]));
    }
    candidates
}

fn git_bash_candidates() -> Vec<String> {
    let mut candidates = Vec::new();
    let mut add = |path: std::path::PathBuf| {
        if path.is_file()
            && !is_windows_bash_alias(&path)
            && !candidates.contains(&path.to_string_lossy().to_string())
        {
            candidates.push(path.to_string_lossy().to_string());
        }
    };
    for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(variable).map(std::path::PathBuf::from) {
            add(root.join("Git\\bin\\bash.exe"));
            add(root.join("Git\\usr\\bin\\bash.exe"));
        }
    }
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from) {
        add(local_app_data.join("Programs\\Git\\bin\\bash.exe"));
        add(local_app_data.join("Programs\\Git\\usr\\bin\\bash.exe"));
    }
    if let Some(user_profile) = std::env::var_os("USERPROFILE").map(std::path::PathBuf::from) {
        add(user_profile.join("scoop\\apps\\git\\current\\bin\\bash.exe"));
        add(user_profile.join("scoop\\apps\\git\\current\\usr\\bin\\bash.exe"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            add(directory.join("bash.exe"));
        }
    }
    candidates
}

fn is_windows_bash_alias(path: &std::path::Path) -> bool {
    let normalized = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    normalized.contains("\\windows\\system32\\")
        || normalized.contains("\\windowsapps\\")
        || normalized.contains("\\microsoft\\windowsapps\\")
}

/// 检测 Unix shell。
fn detect_unix_shell() -> DetectedShell {
    // 从 SHELL 环境变量获取
    if let Ok(shell) = std::env::var("SHELL") {
        let shell_type = if shell.contains("bash") {
            ShellType::Bash
        } else if shell.contains("zsh") {
            ShellType::Zsh
        } else if shell.contains("fish") {
            ShellType::Fish
        } else if shell.contains("sh") {
            ShellType::Sh
        } else {
            ShellType::Unknown
        };

        return DetectedShell {
            program: shell,
            shell_type,
            version: None,
        };
    }

    // 回退到 /bin/sh
    DetectedShell {
        program: "/bin/sh".to_string(),
        shell_type: ShellType::Sh,
        version: None,
    }
}

/// 获取 shell 启动参数。
///
/// `shell_type` 是 shell 类型；`command` 是要执行的命令。
pub fn shell_args(shell_type: ShellType, command: &str) -> Vec<String> {
    match shell_type {
        ShellType::PowerShell => vec![
            "-NoProfile".to_string(),
            "-NonInteractive".to_string(),
            "-Command".to_string(),
            command.to_string(),
        ],
        ShellType::Cmd => vec!["/C".to_string(), command.to_string()],
        ShellType::Bash | ShellType::Zsh | ShellType::Sh | ShellType::Fish => {
            vec!["-c".to_string(), command.to_string()]
        }
        ShellType::Unknown => vec!["-c".to_string(), command.to_string()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 shell 类型名称。
    #[test]
    fn shell_type_names() {
        assert_eq!(ShellType::PowerShell.name(), "powershell");
        assert_eq!(ShellType::Bash.name(), "bash");
        assert_eq!(ShellType::Cmd.name(), "cmd");
    }

    /// 校验 shell 启动参数。
    #[test]
    fn shell_args_generation() {
        let args = shell_args(ShellType::PowerShell, "echo hello");
        assert!(args.contains(&"-Command".to_string()));
        assert!(args.contains(&"echo hello".to_string()));

        let args = shell_args(ShellType::Bash, "echo hello");
        assert!(args.contains(&"-c".to_string()));
    }

    /// 校验 shell 检测。
    #[test]
    fn shell_detection() {
        let shell = detect_shell();
        assert!(!shell.program.is_empty());
    }
}
