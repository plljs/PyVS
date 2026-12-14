//! 进程 I/O 工具模块。
//!
//! 提供带超时的命令执行输出捕获，供 executor 与各平台 backend 共用。
//! 避免 executor.rs 与 linux_backend/macos_backend 重复实现。

#[cfg(any(unix, test))]
use crate::SandboxError;
use std::io::{self, Read};
#[cfg(any(unix, test))]
use std::process::Command;
#[cfg(any(unix, test))]
use std::process::{Output, Stdio};
#[cfg(any(unix, test))]
use std::time::Duration;
#[cfg(any(unix, test))]
use wait_timeout::ChildExt;

/// Maximum raw bytes retained from each captured command output stream.
/// Excess bytes are drained and discarded; a short notice is appended to the result.
/// Long-lived stdio protocol transports are not captured by this helper.
pub const MAX_CAPTURED_OUTPUT_BYTES: usize = 1_048_576;

pub(crate) struct CapturedOutput {
    pub bytes: Vec<u8>,
    pub truncated: bool,
}

impl CapturedOutput {
    #[cfg(any(unix, test))]
    pub(crate) fn into_bytes(mut self) -> Vec<u8> {
        if self.truncated {
            let notice = output_truncation_notice();
            self.bytes.reserve_exact(notice.len());
            self.bytes.extend_from_slice(notice.as_bytes());
        }
        self.bytes
    }
}

pub(crate) fn output_truncation_notice() -> String {
    format!("\n[poem-sandbox: output truncated after {MAX_CAPTURED_OUTPUT_BYTES} bytes]\n")
}

/// Continue reading after reaching the retention limit so the child cannot
/// block on a full pipe or fail because its output reader closed early.
pub(crate) fn capture_output(mut reader: impl Read) -> io::Result<CapturedOutput> {
    let mut bytes = Vec::with_capacity(8192);
    let mut buffer = [0u8; 8192];
    let mut truncated = false;
    loop {
        let count = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let retained = count.min(MAX_CAPTURED_OUTPUT_BYTES.saturating_sub(bytes.len()));
        bytes.extend_from_slice(&buffer[..retained]);
        truncated |= retained < count;
    }
    Ok(CapturedOutput { bytes, truncated })
}

/// 仅在 fork 后、exec 前的子进程中安装资源限制。
///
/// 在父进程中调用 `setrlimit`（包括从其他线程）会修改整个 CLI 进程。
/// 将其保持在 `pre_exec` 内可防止沙箱配额泄漏到后续工具或前端中。
#[cfg(unix)]
pub(crate) fn configure_unix_resource_limits(command: &mut Command, policy: &crate::SandboxPolicy) {
    use std::os::unix::process::CommandExt;

    let memory_bytes = policy.max_memory_mb.saturating_mul(1024 * 1024);
    let cpu_seconds = policy.timeout_secs;
    let max_processes = u64::from(policy.max_processes.max(1));
    let max_open_files = u64::from(policy.max_open_files.max(1));
    unsafe {
        command.pre_exec(move || {
            let set_limit = |resource, soft: u64, hard: u64| {
                let limit = libc::rlimit {
                    rlim_cur: soft as libc::rlim_t,
                    rlim_max: hard as libc::rlim_t,
                };
                if libc::setrlimit(resource, &limit) != 0 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(())
                }
            };

            if memory_bytes > 0 {
                set_limit(libc::RLIMIT_AS, memory_bytes, memory_bytes)?;
            }
            if cpu_seconds > 0 {
                set_limit(libc::RLIMIT_CPU, cpu_seconds, cpu_seconds.saturating_add(1))?;
            }
            set_limit(libc::RLIMIT_NPROC, max_processes, max_processes)?;
            set_limit(libc::RLIMIT_NOFILE, max_open_files, max_open_files)?;
            Ok(())
        });
    }
}

/// 带超时地执行命令并捕获输出。
///
/// 启动子进程后，用两个独立线程分别读取 stdout/stderr，避免管道缓冲
/// 阻塞子进程；在 `timeout` 内等待子进程退出。超时时 kill 子进程并
/// 返回 `SandboxError::TimeoutWithOutput`（携带已捕获的部分输出）。
/// 每个流最多保留 MAX_CAPTURED_OUTPUT_BYTES 字节，超限后继续排空并附截断提示。
#[cfg(any(unix, test))]
pub(crate) fn output_with_timeout(
    command: &mut Command,
    timeout: Option<Duration>,
) -> Result<Output, SandboxError> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| SandboxError::PermissionDenied(error.to_string()))?;

    let stdout = child.stdout.take().ok_or_else(|| {
        SandboxError::PermissionDenied("failed to capture child stdout".to_string())
    })?;
    let stderr = child.stderr.take().ok_or_else(|| {
        SandboxError::PermissionDenied("failed to capture child stderr".to_string())
    })?;
    let stdout_reader =
        std::thread::spawn(move || capture_output(stdout).map(CapturedOutput::into_bytes));
    let stderr_reader =
        std::thread::spawn(move || capture_output(stderr).map(CapturedOutput::into_bytes));

    let status = match timeout {
        Some(timeout) => match child
            .wait_timeout(timeout)
            .map_err(|error| SandboxError::PermissionDenied(error.to_string()))?
        {
            Some(status) => status,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                let stdout = stdout_reader
                    .join()
                    .map_err(|_| {
                        SandboxError::PermissionDenied("stdout reader panicked".to_string())
                    })?
                    .map_err(|error| SandboxError::PermissionDenied(error.to_string()))?;
                let stderr = stderr_reader
                    .join()
                    .map_err(|_| {
                        SandboxError::PermissionDenied("stderr reader panicked".to_string())
                    })?
                    .map_err(|error| SandboxError::PermissionDenied(error.to_string()))?;
                return Err(SandboxError::TimeoutWithOutput {
                    stdout: String::from_utf8_lossy(&stdout).into_owned(),
                    stderr: String::from_utf8_lossy(&stderr).into_owned(),
                });
            }
        },
        None => child
            .wait()
            .map_err(|error| SandboxError::PermissionDenied(error.to_string()))?,
    };

    let stdout = stdout_reader
        .join()
        .map_err(|_| SandboxError::PermissionDenied("stdout reader panicked".to_string()))?
        .map_err(|error| SandboxError::PermissionDenied(error.to_string()))?;
    let stderr = stderr_reader
        .join()
        .map_err(|_| SandboxError::PermissionDenied("stderr reader panicked".to_string()))?
        .map_err(|error| SandboxError::PermissionDenied(error.to_string()))?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_capture_bounds_retention_and_drains_past_the_limit() {
        for size in [
            0,
            MAX_CAPTURED_OUTPUT_BYTES - 1,
            MAX_CAPTURED_OUTPUT_BYTES,
            MAX_CAPTURED_OUTPUT_BYTES + 1,
            MAX_CAPTURED_OUTPUT_BYTES * 3,
        ] {
            let input = vec![b'X'; size];
            let mut reader = io::Cursor::new(input.as_slice());
            let captured = capture_output(&mut reader).unwrap();
            assert_eq!(reader.position(), size as u64, "must drain all input");
            assert!(
                captured.bytes == input[..size.min(MAX_CAPTURED_OUTPUT_BYTES)],
                "must retain the input prefix for size {size}"
            );
            assert_eq!(captured.truncated, size > MAX_CAPTURED_OUTPUT_BYTES);
            let output = captured.into_bytes();
            let notice = output_truncation_notice();
            if size > MAX_CAPTURED_OUTPUT_BYTES {
                assert_eq!(output.len(), MAX_CAPTURED_OUTPUT_BYTES + notice.len());
                assert!(output.ends_with(notice.as_bytes()));
            } else {
                assert!(
                    output == input,
                    "output below the limit must remain unchanged"
                );
            }
        }
    }

    #[test]
    fn output_capture_retries_interruptions_and_reports_read_failures() {
        struct InterruptedOnce(bool);
        impl Read for InterruptedOnce {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                if std::mem::replace(&mut self.0, false) {
                    Err(io::ErrorKind::Interrupted.into())
                } else {
                    Ok(0)
                }
            }
        }
        assert!(
            capture_output(InterruptedOnce(true))
                .unwrap()
                .bytes
                .is_empty()
        );
        struct BrokenReader;
        impl Read for BrokenReader {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        assert_eq!(
            capture_output(BrokenReader).err().unwrap().kind(),
            io::ErrorKind::BrokenPipe
        );
    }

    #[test]
    fn shared_process_runner_bounds_both_streams_and_keeps_completion() {
        let root = tempfile::tempdir().unwrap();
        let mut command = output_probe_command(root.path(), "finite");
        let output = output_with_timeout(&mut command, Some(Duration::from_secs(8))).unwrap();
        assert!(output.status.success());
        assert_eq!(
            std::fs::read(root.path().join("completed")).unwrap(),
            b"done"
        );
        for bytes in [&output.stdout, &output.stderr] {
            assert_eq!(
                bytes.len(),
                MAX_CAPTURED_OUTPUT_BYTES + output_truncation_notice().len()
            );
            assert!(bytes.ends_with(output_truncation_notice().as_bytes()));
        }
    }

    #[test]
    fn shared_process_runner_preserves_bounded_output_on_timeout() {
        let root = tempfile::tempdir().unwrap();
        let mut command = output_probe_command(root.path(), "wait");
        let error = output_with_timeout(&mut command, Some(Duration::from_secs(2))).unwrap_err();
        let SandboxError::TimeoutWithOutput { stdout, stderr } = error else {
            panic!("expected a timeout after draining oversized output");
        };
        assert_eq!(
            std::fs::read(root.path().join("completed")).unwrap(),
            b"done"
        );
        for text in [stdout, stderr] {
            assert_eq!(
                text.len(),
                MAX_CAPTURED_OUTPUT_BYTES + output_truncation_notice().len()
            );
            assert!(text.ends_with(&output_truncation_notice()));
        }
    }

    fn output_probe_command(root: &std::path::Path, mode: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "io_util::tests::bounded_output_child_probe",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("POEM_BOUNDED_OUTPUT_PROBE", mode)
            .current_dir(root);
        command
    }

    #[test]
    fn bounded_output_child_probe() {
        let Ok(mode) = std::env::var("POEM_BOUNDED_OUTPUT_PROBE") else {
            return;
        };
        use std::io::Write;
        let mut stdout = io::stdout().lock();
        let mut stderr = io::stderr().lock();
        for _ in 0..384 {
            stdout.write_all(&[b'X'; 8192]).unwrap();
            stderr.write_all(&[b'Y'; 8192]).unwrap();
        }
        stdout.flush().unwrap();
        stderr.flush().unwrap();
        std::fs::write("completed", "done").unwrap();
        if mode != "finite" {
            std::thread::sleep(Duration::from_secs(30));
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn shared_process_runner_enforces_timeout() {
        let mut command = Command::new("powershell.exe");
        command.args(["-NoProfile", "-Command", "Start-Sleep -Seconds 2"]);
        let started_at = std::time::Instant::now();

        let error = output_with_timeout(&mut command, Some(Duration::from_millis(50))).unwrap_err();

        assert!(matches!(error, SandboxError::TimeoutWithOutput { .. }));
        assert!(started_at.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn unix_resource_limits_apply_only_to_child_process() {
        use std::mem::MaybeUninit;

        let mut parent_before = MaybeUninit::<libc::rlimit>::uninit();
        assert_eq!(
            unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, parent_before.as_mut_ptr()) },
            0
        );
        let parent_before = unsafe { parent_before.assume_init() };

        let mut policy = crate::SandboxPolicy::strict();
        policy.max_open_files = 64;
        policy.max_memory_mb = 512;
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "ulimit -n"]);
        configure_unix_resource_limits(&mut command, &policy);
        let output = output_with_timeout(&mut command, Some(Duration::from_secs(5))).unwrap();
        assert!(output.status.success(), "{:?}", output);
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "64");

        let mut parent_after = MaybeUninit::<libc::rlimit>::uninit();
        assert_eq!(
            unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, parent_after.as_mut_ptr()) },
            0
        );
        let parent_after = unsafe { parent_after.assume_init() };
        assert_eq!(parent_after.rlim_cur, parent_before.rlim_cur);
        assert_eq!(parent_after.rlim_max, parent_before.rlim_max);
    }
}
