//! PoemAI Shell执行工具模块。
//!
//! 提供Shell命令执行和脚本运行功能。
//!
//! 文件名称：lib.rs
//! 作者：JensenLi
//! 时间：2026/6

//! PoemAI Shell 工具库。
//!
//! 本 crate 重建 BashTool、PowerShellTool、进程执行、编码、权限和超时边界，
//! 包括平台检测、命令历史和环境变量管理。
//!
//! ## 沙箱支持
//!
//! 提供与 poem-sandbox 的集成，支持在隔离环境中执行命令：
//! - `with_sandbox()`: 启用默认中等安全策略的沙箱
//! - `with_sandbox_config()`: 使用自定义配置
//! - `set_sandbox_enabled()`: 控制沙箱开关

pub mod command;
pub mod error;
pub mod executor;
pub mod parser;
pub mod process_gateway;
pub mod quoting;
mod sandbox_options;
pub mod shell;
#[cfg(windows)]
mod windows_runtime_probe;

/// Shell 输出结果。
pub use command::{
    CommandHistory, CommandHistoryEntry, ShellCancellationToken, ShellOutput, ShellRequest,
};
/// Shell 错误。
pub use error::ShellError;
/// Shell 执行器（含沙箱支持）。
pub use executor::{
    ShellExecutor, blocking_kill_process_tree, decode_process_output, kill_process_tree,
};
/// 解析后的 Shell 命令。
pub use parser::{ParsedCommand, ShellParser};
pub use process_gateway::{
    ControlledProcessExecutor, ControlledProcessOutput, ControlledProcessRequest,
};
/// Shell 引号处理。
pub use quoting::{QuoteStyle, ShellQuoter};
pub use sandbox_options::SandboxExecutionOptions;
/// Shell 类型信息。
pub use shell::{PlatformInfo, PlatformProbe, ShellKind};

/// 沙箱配置的 SandboxPolicy。
///
/// 控制沙箱执行期间的文件系统和网络访问。
pub use poem_sandbox::SandboxPolicy;

/// SandboxManager 提供多后端沙箱能力。
///
/// 支持 Seatbelt（macOS）、Landlock/bwrap（Linux）和 JOB Object（Windows）。
pub use poem_sandbox::SandboxManager;

pub mod wsl;
