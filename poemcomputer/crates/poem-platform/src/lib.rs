//! PoemAI 平台适配层。
//!
//! 本 crate 覆盖 Windows、macOS、Linux/SSH、WSL 的 shell、路径、编码、终端能力和进程管理差异。
//! 所有平台相关决策必须通过此 crate，禁止在业务代码中直接使用 `cfg` 判断平台。
//!
//! 借鉴 PoemAI TypeScript 项目的平台检测模式：
//! - WSL 版本检测
//! - Linux 发行版检测
//! - VCS（版本控制系统）检测
//!
//! ## 模块概述
//!
//! - [`shell_detect`] - Shell 检测
//! - [`path_utils`] - 路径工具

pub mod distro_detect;
pub mod path_utils;
pub mod shell_detect;
pub mod vcs_detect;
pub mod wsl_detect;

use std::path::{Path, PathBuf};

/// 平台种类。
///
/// 用于在运行时区分操作系统，避免散落的 `cfg` 判断。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformKind {
    /// Windows 系统。
    Windows,
    /// macOS 系统。
    Macos,
    /// Linux 系统。
    Linux,
    /// WSL（Windows Subsystem for Linux）。
    Wsl,
    /// SSH 远程会话。
    Ssh,
}

impl PlatformKind {
    /// 检测当前运行平台。
    ///
    /// 返回值根据编译目标和环境变量自动判断。
    /// 该函数不访问网络、不读取配置文件。
    pub fn detect() -> Self {
        // 首先检测 SSH
        if std::env::var("SSH_CONNECTION").is_ok() || std::env::var("SSH_CLIENT").is_ok() {
            return PlatformKind::Ssh;
        }

        // 检测 WSL（在 Linux 目标上）
        if cfg!(target_os = "linux") && wsl_detect::is_wsl() {
            return PlatformKind::Wsl;
        }

        // 标准平台检测
        if cfg!(target_os = "windows") {
            PlatformKind::Windows
        } else if cfg!(target_os = "macos") {
            PlatformKind::Macos
        } else {
            PlatformKind::Linux
        }
    }

    /// 判断是否为 Windows 平台。
    pub fn is_windows(self) -> bool {
        matches!(self, PlatformKind::Windows)
    }

    /// 判断是否为 Unix 类平台（macOS/Linux/WSL）。
    pub fn is_unix(self) -> bool {
        matches!(
            self,
            PlatformKind::Macos | PlatformKind::Linux | PlatformKind::Wsl | PlatformKind::Ssh
        )
    }

    /// 判断是否为 WSL。
    pub fn is_wsl(self) -> bool {
        matches!(self, PlatformKind::Wsl)
    }

    /// 判断是否支持原生 bubblewrap 沙箱。
    ///
    /// 仅 Linux（非 WSL）支持 bubblewrap。
    pub fn supports_bubblewrap(self) -> bool {
        matches!(self, PlatformKind::Linux)
    }

    /// 获取平台名称。
    pub fn name(self) -> &'static str {
        match self {
            PlatformKind::Windows => "windows",
            PlatformKind::Macos => "macos",
            PlatformKind::Linux => "linux",
            PlatformKind::Wsl => "wsl",
            PlatformKind::Ssh => "ssh",
        }
    }
}

/// 支持的平台列表。
pub const SUPPORTED_PLATFORMS: &[PlatformKind] = &[PlatformKind::Macos, PlatformKind::Wsl];

/// 平台 shell 配置。
///
/// 描述默认 shell 程序和启动参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformShell {
    /// shell 程序路径。
    pub program: String,
    /// 启动参数。
    pub args: Vec<String>,
}

/// 终端能力检测结果。
///
/// 用于决定 TUI 渲染策略和交互模式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalCapabilities {
    /// 终端宽度（列数）。
    pub width: u16,
    /// 终端高度（行数）。
    pub height: u16,
    /// 是否支持真彩色。
    pub true_color: bool,
    /// 是否支持超链接。
    pub hyperlinks: bool,
    /// 是否支持鼠标事件。
    pub mouse: bool,
    /// 是否支持 Unicode 宽字符。
    pub unicode_width: bool,
    /// 是否在 SSH 会话中。
    pub is_ssh: bool,
}

impl Default for TerminalCapabilities {
    /// 创建默认终端能力。
    ///
    /// 默认值假设现代终端，宽度 80 列、高度 24 行。
    fn default() -> Self {
        Self {
            width: 80,
            height: 24,
            true_color: true,
            hyperlinks: true,
            mouse: false,
            unicode_width: true,
            is_ssh: false,
        }
    }
}

impl TerminalCapabilities {
    /// 从环境变量和平台检测终端能力。
    ///
    /// 返回值尝试从 `COLUMNS`、`LINES`、`TERM` 等环境变量推断。
    /// 该函数不执行外部命令、不访问网络。
    pub fn detect() -> Self {
        let mut caps = Self::default();
        if let Ok(cols) = std::env::var("COLUMNS")
            && let Ok(width) = cols.parse::<u16>()
        {
            caps.width = width;
        }
        if let Ok(lines) = std::env::var("LINES")
            && let Ok(height) = lines.parse::<u16>()
        {
            caps.height = height;
        }
        if let Ok(term) = std::env::var("TERM")
            && (term.contains("256color") || term.contains("truecolor"))
        {
            caps.true_color = true;
        }
        if std::env::var("SSH_CONNECTION").is_ok() {
            caps.is_ssh = true;
        }
        caps
    }

    /// 判断终端是否足够宽（>= 80 列）。
    pub fn is_wide_enough(&self) -> bool {
        self.width >= 80
    }

    /// 判断终端是否足够高（>= 24 行）。
    pub fn is_tall_enough(&self) -> bool {
        self.height >= 24
    }
}

/// 平台适配器。
///
/// 汇总平台种类、shell 配置、路径分隔符和编码信息。
/// 该结构用于在工具执行和路径处理时提供统一的平台视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformAdapter {
    /// 平台种类。
    pub kind: PlatformKind,
    /// 默认 shell 配置。
    pub shell: PlatformShell,
    /// 路径分隔符。
    pub separator: char,
    /// 默认编码。
    pub encoding: String,
    /// 可执行文件后缀。
    pub exe_suffix: String,
    /// 配置目录前缀。
    pub config_dir_prefix: String,
}

impl PlatformAdapter {
    /// 创建平台适配器。
    ///
    /// `kind` 是平台种类；返回值根据平台选择默认 shell 和路径规则。
    /// Windows 分支会启动候选 shell 做零副作用的 `exit 0` 探测，以拒绝
    /// WindowsApps/WSL 别名等失效入口。
    pub fn new(kind: PlatformKind) -> Self {
        match kind {
            PlatformKind::Windows => Self {
                kind,
                shell: {
                    let detected = shell_detect::detect_windows_shell();
                    let args = match detected.shell_type {
                        shell_detect::ShellType::PowerShell => vec![
                            "-NoProfile".to_string(),
                            "-NonInteractive".to_string(),
                            "-Command".to_string(),
                        ],
                        shell_detect::ShellType::Cmd => vec!["/C".to_string()],
                        shell_detect::ShellType::Bash => vec!["-lc".to_string()],
                        _ => vec!["/C".to_string()],
                    };
                    PlatformShell {
                        program: if detected.program.is_empty() {
                            "cmd.exe".to_string()
                        } else {
                            detected.program
                        },
                        args,
                    }
                },
                separator: '\\',
                encoding: "utf-8".to_string(),
                exe_suffix: ".exe".to_string(),
                config_dir_prefix: "AppData".to_string(),
            },
            PlatformKind::Macos => Self {
                kind,
                shell: PlatformShell {
                    program: "/bin/zsh".to_string(),
                    args: vec!["-lc".to_string()],
                },
                separator: '/',
                encoding: "utf-8".to_string(),
                exe_suffix: String::new(),
                config_dir_prefix: ".config".to_string(),
            },
            PlatformKind::Linux | PlatformKind::Ssh => Self {
                kind,
                shell: PlatformShell {
                    program: "/bin/sh".to_string(),
                    args: vec!["-lc".to_string()],
                },
                separator: '/',
                encoding: "utf-8".to_string(),
                exe_suffix: String::new(),
                config_dir_prefix: ".config".to_string(),
            },
            PlatformKind::Wsl => Self {
                kind,
                shell: PlatformShell {
                    program: "/bin/sh".to_string(),
                    args: vec!["-lc".to_string()],
                },
                separator: '/',
                encoding: "utf-8".to_string(),
                exe_suffix: String::new(),
                config_dir_prefix: ".config".to_string(),
            },
        }
    }

    /// 从当前环境自动检测平台并创建适配器。
    pub fn detect() -> Self {
        Self::new(PlatformKind::detect())
    }

    /// 归一化路径分隔符。
    ///
    /// `path` 是输入路径；返回值将所有分隔符统一为平台默认分隔符。
    pub fn normalize_path(&self, path: &str) -> String {
        path.replace(['\\', '/'], &self.separator.to_string())
    }

    /// 将路径转换为跨平台标准形式（使用 `/`）。
    ///
    /// `path` 是输入路径；返回值统一使用 `/`。
    pub fn normalize_to_forward_slash(path: &str) -> String {
        path.replace('\\', "/")
    }

    /// 获取可执行文件名。
    ///
    /// `name` 是程序名；返回值添加平台后缀。
    pub fn exe_name(&self, name: &str) -> String {
        format!("{name}{}", self.exe_suffix)
    }

    /// 构建 shell 命令行。
    ///
    /// `command` 是要执行的命令文本；返回值是完整的 shell 调用参数。
    pub fn build_shell_command(&self, command: &str) -> Vec<String> {
        let mut args = self.shell.args.clone();
        args.push(command.to_string());
        args
    }

    /// 获取默认配置目录路径。
    ///
    /// 返回值是平台特定的用户配置目录。
    pub fn config_dir(&self) -> Option<PathBuf> {
        match self.kind {
            PlatformKind::Windows => std::env::var("APPDATA").ok().map(PathBuf::from),
            PlatformKind::Macos | PlatformKind::Linux | PlatformKind::Ssh | PlatformKind::Wsl => {
                std::env::var("HOME")
                    .ok()
                    .map(|home| PathBuf::from(home).join(".config"))
            }
        }
    }

    /// 获取临时目录路径。
    pub fn temp_dir(&self) -> PathBuf {
        std::env::temp_dir()
    }

    /// 判断路径是否为绝对路径。
    pub fn is_absolute_path(&self, path: &str) -> bool {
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
}

/// 进程树终止方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillStrategy {
    /// 终止指定进程。
    Single,
    /// 终止整个进程树。
    Tree,
}

/// 获取进程树终止策略。
///
/// 返回值根据平台选择默认策略：Windows 使用 `/T` 参数终止进程树，
/// Unix 使用进程组信号。
pub fn default_kill_strategy() -> KillStrategy {
    KillStrategy::Tree
}

/// 获取平台默认行尾符。
pub fn line_ending(kind: PlatformKind) -> &'static str {
    match kind {
        PlatformKind::Windows => "\r\n",
        _ => "\n",
    }
}

/// 获取平台默认路径分隔符。
pub fn path_separator(kind: PlatformKind) -> char {
    match kind {
        PlatformKind::Windows => '\\',
        _ => '/',
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验平台适配器路径归一化。
    #[test]
    fn platform_adapter_normalizes_paths() {
        let win = PlatformAdapter::new(PlatformKind::Windows);
        assert_eq!(win.normalize_path("a/b"), "a\\b");
        assert_eq!(win.normalize_path("a\\b"), "a\\b");
        let ssh = PlatformAdapter::new(PlatformKind::Ssh);
        assert_eq!(ssh.normalize_path("a\\b"), "a/b");
    }

    /// 校验 Windows 平台可执行文件后缀。
    #[test]
    fn windows_platform_has_exe_suffix() {
        let win = PlatformAdapter::new(PlatformKind::Windows);
        assert_eq!(win.exe_name("poem"), "poem.exe");
        let linux = PlatformAdapter::new(PlatformKind::Linux);
        assert_eq!(linux.exe_name("poem"), "poem");
    }

    /// 校验 shell 命令构建。
    #[test]
    fn platform_builds_shell_command() {
        let win = PlatformAdapter::new(PlatformKind::Windows);
        let cmd = win.build_shell_command("echo hello");
        assert!(cmd.contains(&"-NoProfile".to_string()));
        assert!(cmd.contains(&"echo hello".to_string()));
    }

    /// 校验终端能力默认值。
    #[test]
    fn terminal_capabilities_default() {
        let caps = TerminalCapabilities::default();
        assert_eq!(caps.width, 80);
        assert_eq!(caps.height, 24);
        assert!(caps.true_color);
        assert!(caps.is_wide_enough());
        assert!(caps.is_tall_enough());
    }

    /// 校验绝对路径判断。
    #[test]
    fn absolute_path_detection() {
        let win = PlatformAdapter::new(PlatformKind::Windows);
        assert!(win.is_absolute_path("C:\\Users"));
        // Unix 绝对路径在 Windows 上通过 Path::is_absolute 判断
        assert!(!win.is_absolute_path("relative/path"));
    }

    /// 校验跨平台路径标准化。
    #[test]
    fn forward_slash_normalization() {
        assert_eq!(
            PlatformAdapter::normalize_to_forward_slash("a\\b\\c"),
            "a/b/c"
        );
    }

    /// 校验行尾符。
    #[test]
    fn line_endings() {
        assert_eq!(line_ending(PlatformKind::Windows), "\r\n");
        assert_eq!(line_ending(PlatformKind::Linux), "\n");
    }
}
