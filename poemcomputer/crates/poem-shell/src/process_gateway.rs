use crate::ShellCancellationToken;
use poem_protocol::{OutboundAuditChannel, OutboundAuditEvent, record_outbound_audit};
use poem_telemetry::trace_context::TraceContext;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::PathBuf;
#[cfg(not(windows))]
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct ControlledProcessRequest {
    pub sandbox_options: Option<crate::SandboxExecutionOptions>,
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(OsString, OsString)>,
    pub timeout: Duration,
    pub cancellation_token: Option<ShellCancellationToken>,
    pub stdin: Option<Vec<u8>>,
    pub max_output_bytes: usize,
    pub execution_label: String,
    pub trace_context: Option<TraceContext>,
}

impl ControlledProcessRequest {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            sandbox_options: None,
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env: Vec::new(),
            timeout: Duration::from_secs(30),
            cancellation_token: None,
            stdin: None,
            max_output_bytes: 1_048_576,
            execution_label: "controlled_process".to_string(),
            trace_context: None,
        }
    }

    pub fn with_args(mut self, args: impl IntoIterator<Item = impl Into<OsString>>) -> Self {
        self.args = args.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_stdin(mut self, stdin: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(stdin.into());
        self
    }

    pub fn with_max_output_bytes(mut self, max_output_bytes: usize) -> Self {
        self.max_output_bytes = max_output_bytes;
        self
    }

    pub fn with_execution_label(mut self, execution_label: impl Into<String>) -> Self {
        self.execution_label = execution_label.into();
        self
    }

    pub fn with_trace_context(mut self, trace_context: TraceContext) -> Self {
        self.trace_context = Some(trace_context);
        self
    }

    pub fn with_cancellation_token(mut self, cancellation_token: ShellCancellationToken) -> Self {
        self.cancellation_token = Some(cancellation_token);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlledProcessOutput {
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub timed_out: bool,
    pub cancelled: bool,
    pub duration_ms: u64,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ControlledProcessExecutor;

impl ControlledProcessExecutor {
    /// Helpers use host execution (with process-tree containment), so an OS
    /// sandbox requirement cannot be satisfied by this gateway. Callers that
    /// resolve interpreters first must also check before any startup probes.
    pub fn check_sandbox_options(
        options: Option<&crate::SandboxExecutionOptions>,
    ) -> Result<(), String> {
        if let Some(options) = options {
            if !options.denied_read_roots.is_empty() || !options.denied_write_roots.is_empty() {
                return Err(
                    "Controlled processes cannot enforce filesystem deny roots; execution denied"
                        .into(),
                );
            }
            if options.enabled && !options.allow_unsandboxed_commands {
                return Err("Controlled processes have no OS sandbox; explicit host execution permission is required".into());
            }
        }
        Ok(())
    }

    pub fn execute(
        &self,
        request: ControlledProcessRequest,
    ) -> Result<ControlledProcessOutput, String> {
        Self::check_sandbox_options(request.sandbox_options.as_ref())?;
        let audit_label = request.execution_label.clone();
        let audit_target = request
            .program
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("<non-utf8-program>")
            .to_string();
        let arg_count = request.args.len();
        let trace_id = request
            .trace_context
            .as_ref()
            .map(|trace| trace.trace_id.clone());
        let result = self.execute_inner(request);
        let (outcome, detail) = match &result {
            Ok(output) if output.cancelled => (
                "cancelled",
                format_audit_detail(output, arg_count, trace_id.as_deref()),
            ),
            Ok(output) if output.timed_out => (
                "timed_out",
                format_audit_detail(output, arg_count, trace_id.as_deref()),
            ),
            Ok(output) if output.exit_code == Some(0) => (
                "succeeded",
                format_audit_detail(output, arg_count, trace_id.as_deref()),
            ),
            Ok(output) => (
                "failed",
                format_audit_detail(output, arg_count, trace_id.as_deref()),
            ),
            Err(_) => (
                "spawn_failed",
                format!(
                    "arg_count={arg_count};trace_id={}",
                    trace_id.as_deref().unwrap_or("<none>")
                ),
            ),
        };
        record_outbound_audit(
            OutboundAuditEvent::new(
                OutboundAuditChannel::Helper,
                audit_label,
                audit_target,
                outcome,
            )
            .with_transport("argv")
            .with_detail(detail),
        );
        result
    }

    fn execute_inner(
        &self,
        request: ControlledProcessRequest,
    ) -> Result<ControlledProcessOutput, String> {
        let started_at = Instant::now();
        if request
            .cancellation_token
            .as_ref()
            .is_some_and(ShellCancellationToken::is_cancelled)
        {
            return Ok(ControlledProcessOutput {
                exit_code: None,
                stdout: Vec::new(),
                stderr: Vec::new(),
                timed_out: false,
                cancelled: true,
                duration_ms: started_at.elapsed().as_millis() as u64,
                stdout_truncated: false,
                stderr_truncated: false,
            });
        }
        #[cfg(windows)]
        {
            return self.execute_inner_windows(request, started_at);
        }
        #[cfg(not(windows))]
        {
            let mut command = Command::new(&request.program);
            command
                .args(&request.args)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            if request.stdin.is_some() {
                command.stdin(Stdio::piped());
            } else {
                command.stdin(Stdio::null());
            }
            if let Some(cwd) = &request.cwd {
                command.current_dir(cwd);
            }
            command.envs(request.env.iter().cloned());
            if let Some(trace_context) = &request.trace_context {
                command.env("TRACEPARENT", trace_context.to_traceparent());
                let trace_state = trace_context.to_tracestate();
                if !trace_state.is_empty() {
                    command.env("TRACESTATE", trace_state);
                }
            }
            let process_tree = OwnedProcessTree::prepare(&mut command)?;
            let mut child = command.spawn().map_err(|error| error.to_string())?;
            if let Err(error) = process_tree.attach(&child) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
            let stdout_reader = spawn_bounded_reader(
                child
                    .stdout
                    .take()
                    .ok_or_else(|| "controlled process stdout pipe unavailable".to_string())?,
                request.max_output_bytes,
            );
            let stderr_reader = spawn_bounded_reader(
                child
                    .stderr
                    .take()
                    .ok_or_else(|| "controlled process stderr pipe unavailable".to_string())?,
                request.max_output_bytes,
            );
            if let Some(stdin) = request.stdin {
                child
                    .stdin
                    .take()
                    .ok_or_else(|| "controlled process stdin pipe unavailable".to_string())?
                    .write_all(&stdin)
                    .map_err(|error| error.to_string())?;
            }
            loop {
                if request
                    .cancellation_token
                    .as_ref()
                    .is_some_and(ShellCancellationToken::is_cancelled)
                {
                    process_tree.terminate();
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok(ControlledProcessOutput {
                        exit_code: None,
                        stdout: Vec::new(),
                        stderr: Vec::new(),
                        timed_out: false,
                        cancelled: true,
                        duration_ms: started_at.elapsed().as_millis() as u64,
                        stdout_truncated: false,
                        stderr_truncated: false,
                    });
                }
                match child.try_wait() {
                    Ok(Some(status)) => {
                        process_tree.terminate_descendants();
                        let (stdout, stdout_truncated) = join_bounded_reader(stdout_reader)?;
                        let (stderr, stderr_truncated) = join_bounded_reader(stderr_reader)?;
                        return Ok(ControlledProcessOutput {
                            exit_code: status.code(),
                            stdout,
                            stderr,
                            timed_out: false,
                            cancelled: false,
                            duration_ms: started_at.elapsed().as_millis() as u64,
                            stdout_truncated,
                            stderr_truncated,
                        });
                    }
                    Ok(None) if started_at.elapsed() < request.timeout => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Ok(None) => {
                        process_tree.terminate();
                        let _ = child.kill();
                        let _ = child.wait();
                        return Ok(ControlledProcessOutput {
                            exit_code: None,
                            stdout: Vec::new(),
                            stderr: Vec::new(),
                            timed_out: true,
                            cancelled: false,
                            duration_ms: started_at.elapsed().as_millis() as u64,
                            stdout_truncated: false,
                            stderr_truncated: false,
                        });
                    }
                    Err(error) => {
                        process_tree.terminate();
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(error.to_string());
                    }
                }
            }
        }
    }

    #[cfg(windows)]
    fn execute_inner_windows(
        &self,
        request: ControlledProcessRequest,
        started_at: Instant,
    ) -> Result<ControlledProcessOutput, String> {
        let mut environment = request.env;
        if let Some(trace_context) = &request.trace_context {
            environment.push(("TRACEPARENT".into(), trace_context.to_traceparent().into()));
            let trace_state = trace_context.to_tracestate();
            if !trace_state.is_empty() {
                environment.push(("TRACESTATE".into(), trace_state.into()));
            }
        }
        let mut launch_request = poem_sandbox::WindowsLaunchRequest::new(&request.program)
            .with_args(request.args)
            .with_env(environment)
            .with_inherit_environment(true)
            .with_stdin_pipe(request.stdin.is_some());
        if let Some(cwd) = request.cwd {
            launch_request = launch_request.with_cwd(cwd);
        }
        let mut child = poem_sandbox::launch_windows_process(launch_request)?;
        let stdout_reader = spawn_bounded_reader(
            child
                .take_stdout()
                .ok_or_else(|| "controlled process stdout pipe unavailable".to_string())?,
            request.max_output_bytes,
        );
        let stderr_reader = spawn_bounded_reader(
            child
                .take_stderr()
                .ok_or_else(|| "controlled process stderr pipe unavailable".to_string())?,
            request.max_output_bytes,
        );
        if let Some(stdin) = request.stdin {
            child
                .take_stdin()
                .ok_or_else(|| "controlled process stdin pipe unavailable".to_string())?
                .write_all(&stdin)
                .map_err(|error| error.to_string())?;
        }
        loop {
            if request
                .cancellation_token
                .as_ref()
                .is_some_and(ShellCancellationToken::is_cancelled)
            {
                child.terminate(1);
                let _ = child.wait(5_000);
                let _ = join_bounded_reader(stdout_reader)?;
                let _ = join_bounded_reader(stderr_reader)?;
                return Ok(ControlledProcessOutput {
                    exit_code: None,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                    timed_out: false,
                    cancelled: true,
                    duration_ms: started_at.elapsed().as_millis() as u64,
                    stdout_truncated: false,
                    stderr_truncated: false,
                });
            }
            if child.wait(0)? {
                let exit_code = child.exit_code()? as i32;
                child.terminate(0);
                let (stdout, stdout_truncated) = join_bounded_reader(stdout_reader)?;
                let (stderr, stderr_truncated) = join_bounded_reader(stderr_reader)?;
                return Ok(ControlledProcessOutput {
                    exit_code: Some(exit_code),
                    stdout,
                    stderr,
                    timed_out: false,
                    cancelled: false,
                    duration_ms: started_at.elapsed().as_millis() as u64,
                    stdout_truncated,
                    stderr_truncated,
                });
            }
            if started_at.elapsed() >= request.timeout {
                child.terminate(1);
                let _ = child.wait(5_000);
                let _ = join_bounded_reader(stdout_reader)?;
                let _ = join_bounded_reader(stderr_reader)?;
                return Ok(ControlledProcessOutput {
                    exit_code: None,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                    timed_out: true,
                    cancelled: false,
                    duration_ms: started_at.elapsed().as_millis() as u64,
                    stdout_truncated: false,
                    stderr_truncated: false,
                });
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn format_audit_detail(
    output: &ControlledProcessOutput,
    arg_count: usize,
    trace_id: Option<&str>,
) -> String {
    format!(
        "arg_count={arg_count};exit_code={:?};duration_ms={};stdout_bytes={};stderr_bytes={};stdout_truncated={};stderr_truncated={};trace_id={}",
        output.exit_code,
        output.duration_ms,
        output.stdout.len(),
        output.stderr.len(),
        output.stdout_truncated,
        output.stderr_truncated,
        trace_id.unwrap_or("<none>")
    )
}

fn spawn_bounded_reader<R>(
    mut reader: R,
    max_output_bytes: usize,
) -> std::thread::JoinHandle<Result<(Vec<u8>, bool), String>>
where
    R: Read + Send + 'static,
{
    std::thread::spawn(move || {
        let mut retained = Vec::with_capacity(max_output_bytes.min(8192));
        let mut buffer = [0_u8; 8192];
        let mut truncated = false;
        loop {
            let read = reader
                .read(&mut buffer)
                .map_err(|error| error.to_string())?;
            if read == 0 {
                return Ok((retained, truncated));
            }
            let remaining = max_output_bytes.saturating_sub(retained.len());
            let retained_len = remaining.min(read);
            retained.extend_from_slice(&buffer[..retained_len]);
            truncated |= retained_len < read;
        }
    })
}

fn join_bounded_reader(
    reader: std::thread::JoinHandle<Result<(Vec<u8>, bool), String>>,
) -> Result<(Vec<u8>, bool), String> {
    reader
        .join()
        .map_err(|_| "controlled process output reader panicked".to_string())?
}

#[cfg(unix)]
struct OwnedProcessTree {
    process_group_id: std::sync::atomic::AtomicI32,
}

#[cfg(unix)]
impl OwnedProcessTree {
    fn prepare(command: &mut Command) -> Result<Self, String> {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        Ok(Self {
            process_group_id: std::sync::atomic::AtomicI32::new(0),
        })
    }

    fn attach(&self, child: &std::process::Child) -> Result<(), String> {
        self.process_group_id
            .store(child.id() as i32, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    fn terminate(&self) {
        self.terminate_group();
    }

    fn terminate_descendants(&self) {
        self.terminate_group();
    }

    fn terminate_group(&self) {
        let process_group_id = self
            .process_group_id
            .load(std::sync::atomic::Ordering::Acquire);
        if process_group_id <= 0 {
            return;
        }
        unsafe {
            let target = -process_group_id;
            if libc::kill(target, 0) != 0 {
                return;
            }
            let _ = libc::kill(target, libc::SIGTERM);
            std::thread::sleep(Duration::from_millis(200));
            if libc::kill(target, 0) == 0 {
                let _ = libc::kill(target, libc::SIGKILL);
            }
        }
    }
}

#[cfg(not(any(unix, windows)))]
struct OwnedProcessTree;

#[cfg(not(any(unix, windows)))]
impl OwnedProcessTree {
    fn prepare(_command: &mut Command) -> Result<Self, String> {
        Ok(Self)
    }
    fn attach(&self, _child: &std::process::Child) -> Result<(), String> {
        Ok(())
    }
    fn terminate(&self) {}
    fn terminate_descendants(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::{clear_outbound_audit, outbound_audit_snapshot};

    #[test]
    fn required_sandbox_blocks_helpers_before_process_creation() {
        let root = tempfile::tempdir().unwrap();
        for fail_if_unavailable in [false, true] {
            #[cfg(windows)]
            let mut request = ControlledProcessRequest::new("cmd.exe").with_args([
                "/D",
                "/C",
                "echo escaped>must-not-run.txt",
            ]);
            #[cfg(not(windows))]
            let mut request = ControlledProcessRequest::new("sh")
                .with_args(["-c", "echo escaped > must-not-run.txt"]);
            request.cwd = Some(root.path().into());
            let mut options =
                crate::SandboxExecutionOptions::from_resolved_settings(None, root.path()).unwrap();
            options.fail_if_unavailable = fail_if_unavailable;
            request.sandbox_options = Some(options);
            let error = ControlledProcessExecutor.execute(request).unwrap_err();
            assert!(error.contains("host execution permission"), "{error}");
            assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn explicit_host_permission_allows_controlled_helpers() {
        let root = tempfile::tempdir().unwrap();
        for enabled in [false, true] {
            #[cfg(windows)]
            let mut request = ControlledProcessRequest::new("cmd.exe").with_args([
                "/D",
                "/C",
                "echo helper-allowed",
            ]);
            #[cfg(not(windows))]
            let mut request =
                ControlledProcessRequest::new("sh").with_args(["-c", "echo helper-allowed"]);
            let mut options = crate::SandboxExecutionOptions::disabled(root.path());
            options.enabled = enabled;
            request.sandbox_options = Some(options);
            let output = ControlledProcessExecutor.execute(request).unwrap();
            assert_eq!(output.exit_code, Some(0));
            assert!(String::from_utf8_lossy(&output.stdout).contains("helper-allowed"));
        }
    }

    #[test]
    fn filesystem_denies_block_before_process_creation() {
        for read in [true, false] {
            let mut options = crate::SandboxExecutionOptions::disabled(std::path::Path::new("."));
            if read {
                options.denied_read_roots.push("secrets".into());
            } else {
                options.denied_write_roots.push("secrets".into());
            }
            let mut request =
                ControlledProcessRequest::new("poem-definitely-missing-controlled-process");
            request.sandbox_options = Some(options);
            let error = ControlledProcessExecutor.execute(request).unwrap_err();
            assert!(error.contains("deny roots"), "{error}");
        }
    }

    #[test]
    fn controlled_process_reports_missing_program() {
        let result = ControlledProcessExecutor.execute(ControlledProcessRequest::new(
            "poem-definitely-missing-controlled-process",
        ));
        assert!(result.is_err());
    }

    #[test]
    fn controlled_process_times_out_and_reaps_process_tree() {
        #[cfg(windows)]
        let request = ControlledProcessRequest::new("cmd")
            .with_args(["/C", "ping -n 6 127.0.0.1 >NUL"])
            .with_timeout(Duration::from_millis(50));
        #[cfg(not(windows))]
        let request = ControlledProcessRequest::new("sh")
            .with_args(["-c", "sleep 5"])
            .with_timeout(Duration::from_millis(50));

        let output = ControlledProcessExecutor.execute(request).unwrap();
        assert!(output.timed_out);
        assert!(!output.cancelled);
        assert!(output.duration_ms < 5_000);
    }

    #[cfg(windows)]
    #[test]
    fn controlled_process_timeout_prevents_descendant_side_effect() {
        let root = std::env::temp_dir().join(format!(
            "poem_gateway_descendant_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let marker = root.join("descendant-marker.txt");
        let marker_literal = marker.display().to_string().replace('\'', "''");
        let child_script = format!(
            "Start-Sleep -Milliseconds 700; Set-Content -LiteralPath '{marker_literal}' -Value orphan"
        );
        let parent_script = format!(
            "$child = @('-NoProfile','-NonInteractive','-Command',\"{}\"); Start-Process powershell.exe -ArgumentList $child; Start-Sleep -Seconds 5",
            child_script.replace('"', "`\"")
        );
        let output = ControlledProcessExecutor
            .execute(
                ControlledProcessRequest::new("powershell.exe")
                    .with_args(["-NoProfile", "-NonInteractive", "-Command", &parent_script])
                    .with_timeout(Duration::from_millis(200)),
            )
            .unwrap();
        assert!(output.timed_out);
        std::thread::sleep(Duration::from_millis(1_000));
        assert!(
            !marker.exists(),
            "timed out Gateway process left a running descendant"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn controlled_process_cancellation_returns_before_deadline() {
        let token = ShellCancellationToken::new();
        token.cancel();
        #[cfg(windows)]
        let mut request = ControlledProcessRequest::new("cmd")
            .with_args(["/C", "ping -n 6 127.0.0.1 >NUL"])
            .with_timeout(Duration::from_secs(5));
        #[cfg(not(windows))]
        let mut request = ControlledProcessRequest::new("sh")
            .with_args(["-c", "sleep 5"])
            .with_timeout(Duration::from_secs(5));
        request.cancellation_token = Some(token);
        let output = ControlledProcessExecutor.execute(request).unwrap();
        assert!(output.cancelled);
        assert!(!output.timed_out);
        assert!(output.duration_ms < 1_000);
    }

    #[test]
    fn controlled_process_drains_but_bounds_retained_output() {
        #[cfg(windows)]
        let request = ControlledProcessRequest::new("cmd")
            .with_args(["/C", "for /L %i in (1,1,200) do @echo 1234567890"])
            .with_max_output_bytes(32);
        #[cfg(not(windows))]
        let request = ControlledProcessRequest::new("sh")
            .with_args(["-c", "yes 1234567890 | head -n 200"])
            .with_max_output_bytes(32);
        let output = ControlledProcessExecutor.execute(request).unwrap();
        assert_eq!(output.exit_code, Some(0));
        assert_eq!(output.stdout.len(), 32);
        assert!(output.stdout_truncated);
    }

    #[test]
    fn controlled_process_records_redacted_audit_and_trace() {
        clear_outbound_audit();
        #[cfg(windows)]
        let request = ControlledProcessRequest::new("cmd").with_args(["/C", "echo secret-value"]);
        #[cfg(not(windows))]
        let request = ControlledProcessRequest::new("sh").with_args(["-c", "echo secret-value"]);
        let trace = TraceContext::new();
        ControlledProcessExecutor
            .execute(
                request
                    .with_execution_label("computer_use_helper")
                    .with_trace_context(trace.clone()),
            )
            .unwrap();
        let events = outbound_audit_snapshot();
        let event = events
            .iter()
            .find(|event| {
                event.operation == "computer_use_helper"
                    && event
                        .detail
                        .as_deref()
                        .is_some_and(|detail| detail.contains(&trace.trace_id))
            })
            .expect("audit event for this request");
        assert_eq!(event.operation, "computer_use_helper");
        assert_eq!(event.transport.as_deref(), Some("argv"));
        assert!(event.detail.as_deref().unwrap().contains(&trace.trace_id));
        assert!(!event.detail.as_deref().unwrap().contains("secret-value"));
    }
}
