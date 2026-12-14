//! PoemAI Shell执行工具模块。
//!
//! 提供Shell命令执行和脚本运行功能。
//!
//! 文件名称：command.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::ShellKind;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

#[derive(Debug, Clone, Default)]
pub struct ShellCancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl ShellCancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

impl PartialEq for ShellCancellationToken {
    fn eq(&self, other: &Self) -> bool {
        self.is_cancelled() == other.is_cancelled()
    }
}

impl Eq for ShellCancellationToken {}

/// Shell 请求。
///
/// 请求包含 shell 类型、命令文本、工作目录、环境变量、超时和取消标记。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellRequest {
    /// Shell 类型。
    pub shell: ShellKind,
    /// 命令文本。
    pub command: String,
    /// 工作目录。
    pub cwd: PathBuf,
    /// 环境变量。
    pub env: Vec<(String, String)>,
    /// 超时时间。
    pub timeout: Duration,
    /// 是否已取消。
    pub cancelled: bool,
    /// 运行中可由其他线程触发的取消令牌。
    pub cancellation_token: Option<ShellCancellationToken>,
    /// 是否捕获输出。
    pub capture_output: bool,
}

impl ShellRequest {
    /// 创建 Shell 请求。
    pub fn new(shell: ShellKind, command: impl Into<String>, cwd: PathBuf) -> Self {
        Self {
            shell,
            command: command.into(),
            cwd,
            env: Vec::new(),
            timeout: Duration::from_secs(30),
            cancelled: false,
            cancellation_token: None,
            capture_output: true,
        }
    }

    /// 设置超时。
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// 添加环境变量。
    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// 设置环境变量列表。
    pub fn with_envs(mut self, env: Vec<(String, String)>) -> Self {
        self.env = env;
        self
    }

    /// 设置取消状态。
    pub fn with_cancelled(mut self, cancelled: bool) -> Self {
        self.cancelled = cancelled;
        self
    }

    pub fn with_cancellation_token(mut self, token: ShellCancellationToken) -> Self {
        self.cancellation_token = Some(token);
        self
    }

    /// 设置是否捕获输出。
    pub fn with_capture(mut self, capture: bool) -> Self {
        self.capture_output = capture;
        self
    }
}

/// Shell 输出。
///
/// 输出包含退出码、标准输出、标准错误和超时标记。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellOutput {
    /// 退出码。
    pub exit_code: Option<i32>,
    /// 标准输出。
    pub stdout: String,
    /// 标准错误。
    pub stderr: String,
    /// 是否超时。
    pub timed_out: bool,
    /// 执行时长（毫秒）。
    pub duration_ms: u64,
}

impl ShellOutput {
    /// 是否成功（退出码为 0）。
    pub fn is_success(&self) -> bool {
        self.exit_code == Some(0)
    }

    /// 合并输出。
    pub fn combined(&self) -> String {
        if self.stderr.is_empty() {
            self.stdout.clone()
        } else if self.stdout.is_empty() {
            self.stderr.clone()
        } else {
            format!("{}\n{}", self.stdout, self.stderr)
        }
    }

    /// 是否有输出。
    pub fn is_empty(&self) -> bool {
        self.stdout.is_empty() && self.stderr.is_empty()
    }

    /// 标准输出行数。
    pub fn stdout_lines(&self) -> usize {
        if self.stdout.is_empty() {
            0
        } else {
            self.stdout.lines().count()
        }
    }

    /// 标准错误行数。
    pub fn stderr_lines(&self) -> usize {
        if self.stderr.is_empty() {
            0
        } else {
            self.stderr.lines().count()
        }
    }

    /// 截断输出到指定字节数。
    pub fn truncated(&self, max_bytes: usize) -> Self {
        Self {
            exit_code: self.exit_code,
            stdout: truncate_str(&self.stdout, max_bytes),
            stderr: truncate_str(&self.stderr, max_bytes),
            timed_out: self.timed_out,
            duration_ms: self.duration_ms,
        }
    }
}

/// 截断字符串到指定字节数。
fn truncate_str(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...[truncated]", &s[..end])
}

/// 命令历史记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandHistoryEntry {
    /// 命令文本。
    pub command: String,
    /// 退出码。
    pub exit_code: Option<i32>,
    /// 执行时长（毫秒）。
    pub duration_ms: u64,
    /// 时间戳（毫秒）。
    pub timestamp_ms: u64,
}

/// 命令历史管理器。
#[derive(Debug, Clone, Default)]
pub struct CommandHistory {
    entries: Vec<CommandHistoryEntry>,
    max_size: usize,
}

impl CommandHistory {
    /// 创建命令历史管理器。
    pub fn new(max_size: usize) -> Self {
        Self {
            entries: Vec::new(),
            max_size,
        }
    }

    /// 记录命令。
    pub fn record(&mut self, entry: CommandHistoryEntry) {
        if self.max_size > 0 && self.entries.len() >= self.max_size {
            self.entries.remove(0);
        }
        self.entries.push(entry);
    }

    /// 获取历史记录。
    pub fn entries(&self) -> &[CommandHistoryEntry] {
        &self.entries
    }

    /// 最近 N 条记录。
    pub fn recent(&self, n: usize) -> &[CommandHistoryEntry] {
        let start = self.entries.len().saturating_sub(n);
        &self.entries[start..]
    }

    /// 清空历史。
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// 历史记录数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 按关键词搜索历史。
    pub fn search(&self, query: &str) -> Vec<&CommandHistoryEntry> {
        self.entries
            .iter()
            .filter(|e| e.command.contains(query))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_request_builder() {
        let req = ShellRequest::new(ShellKind::Bash, "echo hello", PathBuf::from("/tmp"))
            .with_timeout(Duration::from_secs(5))
            .with_env("KEY", "value")
            .with_cancelled(false);
        assert_eq!(req.command, "echo hello");
        assert_eq!(req.env.len(), 1);
        assert_eq!(req.timeout, Duration::from_secs(5));
    }

    #[test]
    fn shell_output_success() {
        let out = ShellOutput {
            exit_code: Some(0),
            stdout: "hello\n".to_string(),
            stderr: String::new(),
            timed_out: false,
            duration_ms: 100,
        };
        assert!(out.is_success());
        assert_eq!(out.stdout_lines(), 1);
        assert!(out.is_empty() || !out.stderr.is_empty() || out.stdout_lines() > 0);
    }

    #[test]
    fn shell_output_failure() {
        let out = ShellOutput {
            exit_code: Some(1),
            stdout: String::new(),
            stderr: "error\n".to_string(),
            timed_out: false,
            duration_ms: 50,
        };
        assert!(!out.is_success());
        assert_eq!(out.combined(), "error\n");
    }

    #[test]
    fn shell_output_truncate() {
        let out = ShellOutput {
            exit_code: Some(0),
            stdout: "a".repeat(1000),
            stderr: String::new(),
            timed_out: false,
            duration_ms: 10,
        };
        let truncated = out.truncated(100);
        assert!(truncated.stdout.len() < 200); // includes "...[truncated]"
    }

    #[test]
    fn command_history() {
        let mut history = CommandHistory::new(10);
        history.record(CommandHistoryEntry {
            command: "echo a".to_string(),
            exit_code: Some(0),
            duration_ms: 10,
            timestamp_ms: 1000,
        });
        history.record(CommandHistoryEntry {
            command: "echo b".to_string(),
            exit_code: Some(0),
            duration_ms: 20,
            timestamp_ms: 2000,
        });
        assert_eq!(history.len(), 2);
        assert_eq!(history.recent(1).len(), 1);
        assert_eq!(history.search("echo").len(), 2);
        assert_eq!(history.search("b").len(), 1);
    }

    #[test]
    fn command_history_max_size() {
        let mut history = CommandHistory::new(2);
        history.record(CommandHistoryEntry {
            command: "a".to_string(),
            exit_code: Some(0),
            duration_ms: 0,
            timestamp_ms: 0,
        });
        history.record(CommandHistoryEntry {
            command: "b".to_string(),
            exit_code: Some(0),
            duration_ms: 0,
            timestamp_ms: 0,
        });
        history.record(CommandHistoryEntry {
            command: "c".to_string(),
            exit_code: Some(0),
            duration_ms: 0,
            timestamp_ms: 0,
        });
        assert_eq!(history.len(), 2);
        assert_eq!(history.entries()[0].command, "b");
    }
}
