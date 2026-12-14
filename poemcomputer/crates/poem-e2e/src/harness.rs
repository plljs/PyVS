//! E2E 测试进程生命周期管理。
//!
//! 本模块提供 `E2EHarness`，用于启动真实 CLI 进程、发送输入、
//! 读取输出、管理超时和终止进程。支持 Windows 和 Unix 平台。

use poem_i18n::{t, t_with_params};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// 进程输出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessOutput {
    /// 标准输出。
    pub stdout: String,
    /// 标准错误。
    pub stderr: String,
    /// 退出码。
    pub exit_code: i32,
}

/// E2E 测试 Harness。
///
/// 管理 CLI 进程的启动、输入、输出、超时和终止。
pub struct E2EHarness {
    /// CLI 可执行文件路径。
    binary: String,
    /// 工作目录。
    working_dir: Option<String>,
    /// 环境变量。
    env_vars: Vec<(String, String)>,
    /// 默认超时。
    default_timeout: Duration,
}

impl E2EHarness {
    /// 创建 E2E Harness。
    ///
    /// `binary` 是 CLI 可执行文件路径。
    pub fn new(binary: impl Into<String>) -> Self {
        Self {
            binary: binary.into(),
            working_dir: None,
            env_vars: Vec::new(),
            default_timeout: Duration::from_secs(30),
        }
    }

    /// 设置工作目录。
    pub fn with_working_dir(mut self, dir: impl Into<String>) -> Self {
        self.working_dir = Some(dir.into());
        self
    }

    /// 添加环境变量。
    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env_vars.push((key.into(), value.into()));
        self
    }

    /// 设置默认超时。
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.default_timeout = timeout;
        self
    }

    /// 执行命令并等待完成。
    ///
    /// `args` 是命令行参数；返回值是进程输出。
    pub fn run(&self, args: &[&str]) -> Result<ProcessOutput, HarnessError> {
        self.run_with_timeout(args, self.default_timeout)
    }

    /// 执行命令并等待完成（自定义超时）。
    pub fn run_with_timeout(
        &self,
        args: &[&str],
        timeout: Duration,
    ) -> Result<ProcessOutput, HarnessError> {
        let mut cmd = Command::new(&self.binary);
        cmd.args(args);
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());

        if let Some(dir) = &self.working_dir {
            cmd.current_dir(dir);
        }

        for (key, value) in &self.env_vars {
            cmd.env(key, value);
        }

        let mut child = cmd.spawn().map_err(|e| HarnessError::SpawnFailed {
            reason: t_with_params("e2e.harness.spawnFailed", &[("e", &e.to_string())]),
        })?;

        let start = Instant::now();

        // 等待进程完成或超时
        loop {
            if start.elapsed() >= timeout {
                // 超时，终止进程
                let _ = child.kill();
                return Err(HarnessError::TimedOut);
            }

            match child.try_wait() {
                Ok(Some(status)) => {
                    return self.collect_output(child, status);
                }
                Ok(None) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => {
                    return Err(HarnessError::WaitFailed {
                        reason: t_with_params("e2e.harness.waitFailed", &[("e", &e.to_string())]),
                    });
                }
            }
        }
    }

    /// 启动交互式进程。
    ///
    /// 返回交互式进程句柄，可用于发送输入和读取输出。
    pub fn spawn_interactive(&self, args: &[&str]) -> Result<InteractiveProcess, HarnessError> {
        let mut cmd = Command::new(&self.binary);
        cmd.args(args);
        cmd.stdin(Stdio::piped());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());

        if let Some(dir) = &self.working_dir {
            cmd.current_dir(dir);
        }

        for (key, value) in &self.env_vars {
            cmd.env(key, value);
        }

        let child = cmd.spawn().map_err(|e| HarnessError::SpawnFailed {
            reason: t_with_params(
                "e2e.harness.spawnInteractiveFailed",
                &[("e", &e.to_string())],
            ),
        })?;

        Ok(InteractiveProcess {
            child,
            stdout_buffer: String::new(),
            stderr_buffer: String::new(),
        })
    }

    /// 收集进程输出。
    fn collect_output(
        &self,
        mut child: Child,
        status: ExitStatus,
    ) -> Result<ProcessOutput, HarnessError> {
        let mut stdout = String::new();
        let mut stderr = String::new();

        if let Some(mut out) = child.stdout.take() {
            let mut reader = BufReader::new(&mut out);
            let mut buf = String::new();
            while let Ok(n) = reader.read_line(&mut buf) {
                if n == 0 {
                    break;
                }
                stdout.push_str(&buf);
                buf.clear();
            }
        }

        if let Some(mut err) = child.stderr.take() {
            let mut reader = BufReader::new(&mut err);
            let mut buf = String::new();
            while let Ok(n) = reader.read_line(&mut buf) {
                if n == 0 {
                    break;
                }
                stderr.push_str(&buf);
                buf.clear();
            }
        }

        let exit_code = status.code().unwrap_or(1);

        Ok(ProcessOutput {
            stdout,
            stderr,
            exit_code,
        })
    }
}

/// 交互式进程。
pub struct InteractiveProcess {
    /// 子进程。
    child: Child,
    /// stdout 缓冲区。
    stdout_buffer: String,
    /// stderr 缓冲区。
    stderr_buffer: String,
}

impl InteractiveProcess {
    /// 发送输入到进程 stdin。
    pub fn send_input(&mut self, input: &str) -> Result<(), HarnessError> {
        let stdin = self
            .child
            .stdin
            .as_mut()
            .ok_or_else(|| HarnessError::IoError {
                reason: t("e2e.harness.stdinUnavailable"),
            })?;
        stdin
            .write_all(input.as_bytes())
            .map_err(|e| HarnessError::IoError {
                reason: t_with_params("e2e.harness.writeStdinFailed", &[("e", &e.to_string())]),
            })?;
        stdin.flush().map_err(|e| HarnessError::IoError {
            reason: t_with_params("e2e.harness.flushStdinFailed", &[("e", &e.to_string())]),
        })?;
        Ok(())
    }

    /// 读取可用的 stdout 输出（非阻塞）。
    pub fn read_stdout(&mut self) -> Result<String, HarnessError> {
        let stdout = self
            .child
            .stdout
            .as_mut()
            .ok_or_else(|| HarnessError::IoError {
                reason: t("e2e.harness.stdoutUnavailable"),
            })?;
        let mut reader = BufReader::new(stdout);
        let mut buf = String::new();
        let mut total = String::new();

        loop {
            match reader.read_line(&mut buf) {
                Ok(0) => break,
                Ok(_) => {
                    total.push_str(&buf);
                    buf.clear();
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    return Err(HarnessError::IoError {
                        reason: t_with_params(
                            "e2e.harness.readStdoutFailed",
                            &[("e", &e.to_string())],
                        ),
                    });
                }
            }
        }

        self.stdout_buffer.push_str(&total);
        Ok(total)
    }

    /// 等待进程完成并收集输出。
    pub fn wait(mut self, timeout: Duration) -> Result<ProcessOutput, HarnessError> {
        let start = Instant::now();

        loop {
            if start.elapsed() >= timeout {
                let _ = self.child.kill();
                return Err(HarnessError::TimedOut);
            }

            match self.child.try_wait() {
                Ok(Some(status)) => {
                    // 读取剩余输出
                    let _ = self.read_stdout();
                    let exit_code = status.code().unwrap_or(1);
                    return Ok(ProcessOutput {
                        stdout: self.stdout_buffer.clone(),
                        stderr: self.stderr_buffer.clone(),
                        exit_code,
                    });
                }
                Ok(None) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => {
                    return Err(HarnessError::WaitFailed {
                        reason: t_with_params(
                            "e2e.harness.waitFailedInteractive",
                            &[("e", &e.to_string())],
                        ),
                    });
                }
            }
        }
    }

    /// 终止进程。
    pub fn kill(&mut self) -> Result<(), HarnessError> {
        self.child.kill().map_err(|e| HarnessError::IoError {
            reason: t_with_params("e2e.harness.killFailed", &[("e", &e.to_string())]),
        })
    }
}

/// Harness 错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HarnessError {
    /// 启动失败。
    SpawnFailed {
        /// 错误原因。
        reason: String,
    },
    /// 超时。
    TimedOut,
    /// 等待失败。
    WaitFailed {
        /// 错误原因。
        reason: String,
    },
    /// IO 错误。
    IoError {
        /// 错误原因。
        reason: String,
    },
}

impl std::fmt::Display for HarnessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            HarnessError::SpawnFailed { reason } => write!(
                f,
                "[{code}] {}",
                t_with_params("e2e.harness.errSpawnFailed", &[("reason", reason.as_str())])
            ),
            HarnessError::TimedOut => write!(f, "[{code}] {}", t("e2e.harness.errTimedOut")),
            HarnessError::WaitFailed { reason } => write!(
                f,
                "[{code}] {}",
                t_with_params("e2e.harness.errWaitFailed", &[("reason", reason.as_str())])
            ),
            HarnessError::IoError { reason } => write!(
                f,
                "[{code}] {}",
                t_with_params("e2e.harness.errIoError", &[("reason", reason.as_str())])
            ),
        }
    }
}

impl HarnessError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-e2e harness 子范围 0xP0016011–0xP0016014。
    pub fn error_code(&self) -> &'static str {
        match self {
            HarnessError::SpawnFailed { .. } => "0xP0016011",
            HarnessError::TimedOut => "0xP0016012",
            HarnessError::WaitFailed { .. } => "0xP0016013",
            HarnessError::IoError { .. } => "0xP0016014",
        }
    }
}

impl std::error::Error for HarnessError {}

/// 断言工具。
pub struct Assert;

impl Assert {
    /// 断言输出包含期望文本。
    pub fn output_contains(output: &ProcessOutput, expected: &str) -> bool {
        output.stdout.contains(expected) || output.stderr.contains(expected)
    }

    /// 断言退出码。
    pub fn exit_code(output: &ProcessOutput, expected: i32) -> bool {
        output.exit_code == expected
    }

    /// 断言 stdout 包含期望文本。
    pub fn stdout_contains(output: &ProcessOutput, expected: &str) -> bool {
        output.stdout.contains(expected)
    }

    /// 断言 stderr 包含期望文本。
    pub fn stderr_contains(output: &ProcessOutput, expected: &str) -> bool {
        output.stderr.contains(expected)
    }

    /// 断言 stdout 为空。
    pub fn stdout_empty(output: &ProcessOutput) -> bool {
        output.stdout.trim().is_empty()
    }

    /// 断言 stderr 为空。
    pub fn stderr_empty(output: &ProcessOutput) -> bool {
        output.stderr.trim().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 ProcessOutput 构造。
    #[test]
    fn process_output_creation() {
        let output = ProcessOutput {
            stdout: "hello".to_string(),
            stderr: String::new(),
            exit_code: 0,
        };
        assert_eq!(output.stdout, "hello");
        assert_eq!(output.exit_code, 0);
    }

    /// 校验 Assert 工具。
    #[test]
    fn assert_helpers() {
        let output = ProcessOutput {
            stdout: "PoemAI v1.0".to_string(),
            stderr: String::new(),
            exit_code: 0,
        };
        assert!(Assert::output_contains(&output, "PoemAI"));
        assert!(Assert::stdout_contains(&output, "v1.0"));
        assert!(Assert::exit_code(&output, 0));
        assert!(Assert::stderr_empty(&output));
        assert!(!Assert::stdout_empty(&output));
    }

    /// 校验 Assert 失败情况。
    #[test]
    fn assert_failures() {
        let output = ProcessOutput {
            stdout: "ok".to_string(),
            stderr: "err".to_string(),
            exit_code: 1,
        };
        assert!(!Assert::exit_code(&output, 0));
        assert!(!Assert::stdout_contains(&output, "missing"));
        assert!(!Assert::stderr_empty(&output));
    }

    /// 校验 HarnessError Display。
    #[test]
    fn harness_error_display() {
        let err = HarnessError::SpawnFailed {
            reason: "not found".to_string(),
        };
        assert_eq!(err.error_code(), "0xP0016011");
        assert!(err.to_string().contains("not found"));

        let err = HarnessError::TimedOut;
        assert_eq!(err.error_code(), "0xP0016012");
    }

    /// 校验 E2EHarness 构建。
    #[test]
    fn harness_builder() {
        let harness = E2EHarness::new("poem")
            .with_working_dir("/tmp")
            .with_env("KEY", "VALUE")
            .with_timeout(Duration::from_secs(60));
        assert_eq!(harness.binary, "poem");
        assert_eq!(harness.working_dir, Some("/tmp".to_string()));
        assert_eq!(
            harness.env_vars,
            vec![("KEY".to_string(), "VALUE".to_string())]
        );
        assert_eq!(harness.default_timeout, Duration::from_secs(60));
    }
}
