//! Small replacements for the host crates the in-tree implementation used (`poem-shell`,
//! `poem-protocol`, `poem-telemetry`, `poem-i18n`), so this plugin builds and ships on its own.
//!
//! Behavioural notes versus the host versions:
//! - process execution uses `std::process` with bounded output, a timeout and a cancel flag; it has
//!   no sandbox (the plugin process itself is what the host sandboxes);
//! - audit events go to `${PLUGIN_DATA}/audit.jsonl` when that variable is set, and are also kept
//!   in memory;
//! - messages are the English strings of the host catalog.

use serde_json::json;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// ---------------------------------------------------------------- cancellation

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

// ---------------------------------------------------------------- process execution

#[derive(Debug, Clone)]
pub struct ControlledProcessRequest {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(OsString, OsString)>,
    pub timeout: Duration,
    pub cancellation_token: Option<ShellCancellationToken>,
    pub stdin: Option<Vec<u8>>,
    pub max_output_bytes: usize,
    pub execution_label: String,
}

impl ControlledProcessRequest {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env: Vec::new(),
            timeout: Duration::from_secs(30),
            cancellation_token: None,
            stdin: None,
            max_output_bytes: 1_048_576,
            execution_label: "controlled_process".to_string(),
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
    pub fn with_execution_label(mut self, label: impl Into<String>) -> Self {
        self.execution_label = label.into();
        self
    }
    pub fn with_cancellation_token(mut self, token: ShellCancellationToken) -> Self {
        self.cancellation_token = Some(token);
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

type Reader = std::thread::JoinHandle<(Vec<u8>, bool)>;

fn spawn_bounded_reader<R: Read + Send + 'static>(mut reader: R, max: usize) -> Reader {
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        let mut truncated = false;
        let mut buffer = [0u8; 8192];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    let room = max.saturating_sub(kept.len());
                    if count > room {
                        truncated = true;
                    }
                    kept.extend_from_slice(&buffer[..count.min(room)]);
                }
            }
        }
        (kept, truncated)
    })
}

impl ControlledProcessExecutor {
    pub fn execute(
        &self,
        request: ControlledProcessRequest,
    ) -> Result<ControlledProcessOutput, String> {
        let started = Instant::now();
        let label = request.execution_label.clone();
        let target = request
            .program
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("<non-utf8-program>")
            .to_string();
        let result = Self::run(request, started);
        let outcome = match &result {
            Ok(output) if output.cancelled => "cancelled",
            Ok(output) if output.timed_out => "timed_out",
            Ok(output) if output.exit_code == Some(0) => "succeeded",
            Ok(_) => "failed",
            Err(_) => "spawn_failed",
        };
        record_outbound_audit(
            OutboundAuditEvent::new(OutboundAuditChannel::Helper, label, target, outcome)
                .with_transport("argv"),
        );
        result
    }

    fn run(
        request: ControlledProcessRequest,
        started: Instant,
    ) -> Result<ControlledProcessOutput, String> {
        let empty = |timed_out: bool, cancelled: bool| ControlledProcessOutput {
            exit_code: None,
            stdout: Vec::new(),
            stderr: Vec::new(),
            timed_out,
            cancelled,
            duration_ms: started.elapsed().as_millis() as u64,
            stdout_truncated: false,
            stderr_truncated: false,
        };
        let is_cancelled = || {
            request
                .cancellation_token
                .as_ref()
                .is_some_and(ShellCancellationToken::is_cancelled)
        };
        if is_cancelled() {
            return Ok(empty(false, true));
        }
        let mut command = Command::new(&request.program);
        command
            .args(&request.args)
            .envs(request.env.iter().cloned())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(if request.stdin.is_some() { Stdio::piped() } else { Stdio::null() });
        if let Some(cwd) = &request.cwd {
            command.current_dir(cwd);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = command.spawn().map_err(|error| error.to_string())?;
        let stdout = spawn_bounded_reader(
            child.stdout.take().ok_or("controlled process stdout pipe unavailable")?,
            request.max_output_bytes,
        );
        let stderr = spawn_bounded_reader(
            child.stderr.take().ok_or("controlled process stderr pipe unavailable")?,
            request.max_output_bytes,
        );
        if let Some(input) = &request.stdin {
            if let Some(mut pipe) = child.stdin.take() {
                let _ = pipe.write_all(input);
            }
        }
        loop {
            if is_cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(empty(false, true));
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    let (stdout, stdout_truncated) = stdout.join().unwrap_or_default();
                    let (stderr, stderr_truncated) = stderr.join().unwrap_or_default();
                    return Ok(ControlledProcessOutput {
                        exit_code: status.code(),
                        stdout,
                        stderr,
                        timed_out: false,
                        cancelled: false,
                        duration_ms: started.elapsed().as_millis() as u64,
                        stdout_truncated,
                        stderr_truncated,
                    });
                }
                Ok(None) if started.elapsed() < request.timeout => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok(empty(true, false));
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error.to_string());
                }
            }
        }
    }
}

// ---------------------------------------------------------------- audit

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboundAuditChannel {
    Helper,
    Computer,
}

impl OutboundAuditChannel {
    fn name(self) -> &'static str {
        match self {
            Self::Helper => "helper",
            Self::Computer => "computer",
        }
    }
}

#[derive(Debug, Clone)]
pub struct OutboundAuditEvent {
    pub timestamp_ms: u128,
    pub channel: OutboundAuditChannel,
    pub operation: String,
    pub target: String,
    pub transport: Option<String>,
    pub outcome: String,
    pub detail: Option<String>,
}

impl OutboundAuditEvent {
    pub fn new(
        channel: OutboundAuditChannel,
        operation: impl Into<String>,
        target: impl Into<String>,
        outcome: impl Into<String>,
    ) -> Self {
        Self {
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
            channel,
            operation: operation.into(),
            target: target.into(),
            transport: None,
            outcome: outcome.into(),
            detail: None,
        }
    }
    pub fn with_transport(mut self, transport: impl Into<String>) -> Self {
        self.transport = Some(transport.into());
        self
    }
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}

const AUDIT_MEMORY_LIMIT: usize = 256;
const AUDIT_FILE_LIMIT_BYTES: u64 = 4 * 1024 * 1024;

fn audit_state() -> &'static Mutex<Vec<OutboundAuditEvent>> {
    static STATE: OnceLock<Mutex<Vec<OutboundAuditEvent>>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(Vec::new()))
}

/// Best effort: auditing never fails a tool call.
pub fn record_outbound_audit(event: OutboundAuditEvent) {
    if let Some(dir) = std::env::var_os("PLUGIN_DATA") {
        let path = PathBuf::from(dir).join("audit.jsonl");
        let too_big = std::fs::metadata(&path).is_ok_and(|m| m.len() > AUDIT_FILE_LIMIT_BYTES);
        if too_big {
            let _ = std::fs::rename(&path, path.with_extension("jsonl.old"));
        }
        let line = json!({
            "ts": event.timestamp_ms.to_string(),
            "channel": event.channel.name(),
            "operation": event.operation,
            "target": event.target,
            "transport": event.transport,
            "outcome": event.outcome,
            "detail": event.detail,
        });
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(file, "{line}");
        }
    }
    let mut events = audit_state().lock().unwrap_or_else(|p| p.into_inner());
    if events.len() >= AUDIT_MEMORY_LIMIT {
        events.remove(0);
    }
    events.push(event);
}

#[cfg(test)]
pub fn clear_outbound_audit() {
    audit_state().lock().unwrap_or_else(|p| p.into_inner()).clear();
}

#[cfg(test)]
pub fn outbound_audit_snapshot() -> Vec<OutboundAuditEvent> {
    audit_state().lock().unwrap_or_else(|p| p.into_inner()).clone()
}

// ---------------------------------------------------------------- messages

/// English catalog entries used by the stdio loop.
fn catalog(key: &str) -> Option<&'static str> {
    Some(match key {
        "mcp.computerUseJsonRpcParseFailed" => "Failed to parse Computer Use MCP JSON-RPC: {error}",
        "mcp.computerUseResponseSerializeFailed" => "Failed to serialize Computer Use MCP response: {error}",
        "mcp.computerUseStdinReadFailed" => "Failed to read Computer Use MCP stdin: {error}",
        "mcp.computerUseStdoutFlushFailed" => "Failed to flush Computer Use MCP stdout: {error}",
        "mcp.computerUseStdoutNewlineFailed" => "Failed to write Computer Use MCP stdout newline: {error}",
        "mcp.computerUseStdoutWriteFailed" => "Failed to write Computer Use MCP stdout: {error}",
        "mcp.computerUseStdoutWriterStopped" => "Computer Use MCP stdout writer has stopped",
        "mcp.computerUseUnsupportedMethod" => "Computer Use MCP unsupported method: {method}",
        _ => return None,
    })
}

pub fn t(key: &str) -> String {
    catalog(key).map_or_else(|| key.to_string(), str::to_string)
}

pub fn t_with_params(key: &str, params: &[(&str, &str)]) -> String {
    let mut text = t(key);
    for (name, value) in params {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_interpolate_and_unknown_keys_fall_back_to_the_key() {
        assert_eq!(
            t_with_params("mcp.computerUseUnsupportedMethod", &[("method", "x/y")]),
            "Computer Use MCP unsupported method: x/y"
        );
        assert_eq!(t("nope"), "nope");
    }

    #[test]
    fn process_runs_and_cancellation_is_honoured() {
        #[cfg(windows)]
        let (program, args): (&str, Vec<&str>) = ("cmd", vec!["/C", "echo hi"]);
        #[cfg(not(windows))]
        let (program, args): (&str, Vec<&str>) = ("sh", vec!["-c", "echo hi"]);
        let output = ControlledProcessExecutor
            .execute(ControlledProcessRequest::new(program).with_args(args))
            .unwrap();
        assert_eq!(output.exit_code, Some(0));
        assert!(String::from_utf8_lossy(&output.stdout).contains("hi"));

        let token = ShellCancellationToken::new();
        token.cancel();
        let cancelled = ControlledProcessExecutor
            .execute(ControlledProcessRequest::new(program).with_cancellation_token(token))
            .unwrap();
        assert!(cancelled.cancelled);
    }
}
