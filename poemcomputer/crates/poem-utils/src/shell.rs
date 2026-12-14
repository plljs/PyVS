//! Shell 工具函数。
//!
//! 本模块对齐 TS `utils/shell.ts`，提供 shell 操作工具。

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Shell 类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShellType {
    /// Bash。
    Bash,
    /// Zsh。
    Zsh,
    /// PowerShell。
    PowerShell,
    /// CMD。
    Cmd,
    /// Fish。
    Fish,
    /// 未知。
    Unknown(String),
}

/// Shell 配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellConfig {
    /// Shell 类型。
    pub shell_type: ShellType,
    /// Shell 路径。
    pub shell_path: PathBuf,
    /// 工作目录。
    pub working_dir: PathBuf,
}

/// 检测当前 shell。
pub fn detect_shell() -> ShellType {
    if cfg!(target_os = "windows") {
        for (shell, program, args) in windows_shell_candidates() {
            if command_works(&program, &args) {
                return shell;
            }
        }
        ShellType::Unknown("no usable Windows shell".to_string())
    } else {
        let shell = std::env::var("SHELL").unwrap_or_default();
        if shell.contains("zsh") {
            ShellType::Zsh
        } else if shell.contains("fish") {
            ShellType::Fish
        } else {
            ShellType::Bash
        }
    }
}

/// 获取 shell 可执行文件路径。
pub fn get_shell_path(shell_type: &ShellType) -> PathBuf {
    if cfg!(target_os = "windows") {
        return windows_shell_path(shell_type);
    }
    match shell_type {
        ShellType::Bash => PathBuf::from("/bin/bash"),
        ShellType::Zsh => PathBuf::from("/bin/zsh"),
        ShellType::PowerShell => PathBuf::from("powershell.exe"),
        ShellType::Cmd => PathBuf::from("cmd.exe"),
        ShellType::Fish => PathBuf::from("/usr/bin/fish"),
        ShellType::Unknown(path) => PathBuf::from(path),
    }
}

fn windows_shell_path(shell_type: &ShellType) -> PathBuf {
    let candidates = windows_shell_candidates();
    let requested = match shell_type {
        ShellType::Cmd => Some(ShellType::Cmd),
        ShellType::PowerShell | ShellType::Bash | ShellType::Zsh | ShellType::Fish => None,
        ShellType::Unknown(_) => None,
    };
    candidates
        .into_iter()
        .filter(|(shell, _, _)| {
            requested
                .as_ref()
                .is_none_or(|requested| shell == requested)
        })
        .find(|(_, program, args)| command_works(program, args))
        .map(|(_, program, _)| program)
        .unwrap_or_else(|| match requested {
            Some(ShellType::Cmd) => PathBuf::from("cmd.exe"),
            _ => PathBuf::from("powershell.exe"),
        })
}

fn windows_shell_candidates() -> Vec<(ShellType, PathBuf, Vec<&'static str>)> {
    let mut candidates = vec![
        (
            ShellType::PowerShell,
            PathBuf::from("powershell.exe"),
            vec!["-NoProfile", "-NonInteractive", "-Command", "exit 0"],
        ),
        (
            ShellType::PowerShell,
            PathBuf::from("pwsh.exe"),
            vec!["-NoProfile", "-NonInteractive", "-Command", "exit 0"],
        ),
        (
            ShellType::PowerShell,
            PathBuf::from("pwsh"),
            vec!["-NoProfile", "-NonInteractive", "-Command", "exit 0"],
        ),
        (
            ShellType::Cmd,
            PathBuf::from("cmd.exe"),
            vec!["/D", "/Q", "/C", "exit 0"],
        ),
    ];
    for path in git_bash_candidates() {
        candidates.push((ShellType::Bash, path, vec!["-lc", "exit 0"]));
    }
    candidates
}

fn git_bash_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut add = |path: PathBuf| {
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    };
    for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(variable).map(PathBuf::from) {
            add(root.join("Git\\bin\\bash.exe"));
            add(root.join("Git\\usr\\bin\\bash.exe"));
        }
    }
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        add(local_app_data.join("Programs\\Git\\bin\\bash.exe"));
        add(local_app_data.join("Programs\\Git\\usr\\bin\\bash.exe"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            add(directory.join("bash.exe"));
        }
    }
    candidates
        .into_iter()
        .filter(|path| {
            path.is_file()
                && !is_windows_bash_alias(path)
                && command_works(path, &["-lc", "exit 0"])
        })
        .collect()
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

fn command_works(program: &std::path::Path, args: &[&str]) -> bool {
    std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// 获取 shell 执行参数。
pub fn get_shell_args(shell_type: &ShellType, command: &str) -> Vec<String> {
    if cfg!(target_os = "windows") {
        let effective = windows_effective_shell_type(shell_type);
        return match effective {
            ShellType::PowerShell => vec![
                "-NoProfile".to_string(),
                "-NonInteractive".to_string(),
                "-Command".to_string(),
                command.to_string(),
            ],
            ShellType::Cmd => vec!["/C".to_string(), command.to_string()],
            ShellType::Bash => vec!["-lc".to_string(), command.to_string()],
            _ => vec!["/C".to_string(), command.to_string()],
        };
    }
    match shell_type {
        ShellType::Bash | ShellType::Zsh | ShellType::Fish => {
            vec!["-c".to_string(), command.to_string()]
        }
        ShellType::PowerShell => {
            vec!["-Command".to_string(), command.to_string()]
        }
        ShellType::Cmd => {
            vec!["/C".to_string(), command.to_string()]
        }
        ShellType::Unknown(_) => {
            vec!["-c".to_string(), command.to_string()]
        }
    }
}

fn windows_effective_shell_type(requested: &ShellType) -> ShellType {
    let candidates = windows_shell_candidates();
    let requested_cmd = matches!(requested, ShellType::Cmd);
    candidates
        .into_iter()
        .filter(|(shell, _, _)| !requested_cmd || *shell == ShellType::Cmd)
        .find(|(_, program, args)| command_works(program, args))
        .map(|(shell, _, _)| shell)
        .unwrap_or_else(|| {
            if requested_cmd {
                ShellType::Cmd
            } else {
                ShellType::PowerShell
            }
        })
}

/// 判断是否为 Windows shell。
pub fn is_windows_shell(shell_type: &ShellType) -> bool {
    matches!(shell_type, ShellType::PowerShell | ShellType::Cmd)
}

/// 获取 shell 名称。
pub fn shell_name(shell_type: &ShellType) -> &str {
    match shell_type {
        ShellType::Bash => "bash",
        ShellType::Zsh => "zsh",
        ShellType::PowerShell => "powershell",
        ShellType::Cmd => "cmd",
        ShellType::Fish => "fish",
        ShellType::Unknown(_) => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_shell() {
        let shell = detect_shell();
        // 在 Windows 上应该是 PowerShell 或 Cmd
        if cfg!(target_os = "windows") {
            assert!(matches!(shell, ShellType::PowerShell | ShellType::Cmd));
        }
    }

    #[test]
    fn test_get_shell_args() {
        let args = get_shell_args(&ShellType::Bash, "echo hello");
        if cfg!(target_os = "windows") {
            assert!(args.contains(&"-Command".to_string()));
            assert!(args.contains(&"echo hello".to_string()));
        } else {
            assert_eq!(args, vec!["-c", "echo hello"]);
        }
    }

    #[test]
    fn test_shell_name() {
        assert_eq!(shell_name(&ShellType::Bash), "bash");
        assert_eq!(shell_name(&ShellType::PowerShell), "powershell");
    }
}
