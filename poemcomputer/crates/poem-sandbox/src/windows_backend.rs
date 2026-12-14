//! 带完整安全特性的 Windows JOB 对象沙箱后端。
//!
//! 使用 Windows Job Objects 实现进程隔离。
//! 提供内存限制、进程数量限制和超时执行。
//!
//! ## 特性
//!
//! - 扩展限制的 Job Object 创建
//! - 进程挂起与恢复，避免竞态条件下的分配
//! - 内存限制
//! - CPU 时间限制
//! - UI 限制（剪贴板、显示设置、系统参数）
//! - 进程数量限制
//! - AppContainer 网络/文件系统隔离（支持受限策略对）
//! - 超时执行
//! - OOM 检测

use crate::common::*;
use crate::error::{SandboxError, SandboxOpResult};
use async_trait::async_trait;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

#[cfg(target_os = "windows")]
use crate::windows_app_container::AppContainerProfile;
#[cfg(target_os = "windows")]
use crate::windows_restricted_token::RestrictedToken;

#[cfg(target_os = "windows")]
pub fn restricted_token_available() -> bool {
    RestrictedToken::create().is_ok()
}

/// 检测当前进程是否以提升权限运行（Windows 专用）。
///
/// 使用 `OpenProcessToken` + `GetTokenInformation(TokenElevation)` 查询
/// 当前进程令牌的提权状态，而非仅仅检查用户是否属于 Administrators 组。
/// 后者（`IsUserAnAdmin`）在 UAC 非提权运行时也返回 true，导致误判。
///
/// 非 Windows 平台直接返回 false（各平台后端自行处理权限）。
#[cfg(target_os = "windows")]
fn detect_elevated_privileges() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = HANDLE::default();
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut return_length = 0u32;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut return_length,
        )
        .is_ok()
    };
    // 关闭令牌句柄
    unsafe {
        let _ = CloseHandle(token);
    }
    ok && elevation.TokenIsElevated != 0
}

#[cfg(not(target_os = "windows"))]
fn detect_elevated_privileges() -> bool {
    // 非 Windows 平台：各平台后端（landlock/bwrap/seatbelt）自行处理权限检测，
    // 不需要进程级提权。
    false
}

/// 带增强安全特性的 Windows JOB 对象沙箱后端。
pub struct WindowsJobObjectBackend {
    /// 是否具有提升的权限。
    has_elevated_privileges: bool,
}

impl WindowsJobObjectBackend {
    pub fn new() -> Self {
        Self {
            has_elevated_privileges: detect_elevated_privileges(),
        }
    }

    /// 是否具有提升的权限。
    pub fn is_elevated(&self) -> bool {
        self.has_elevated_privileges
    }

    /// 在执行前强制执行网络策略。
    ///
    /// Windows 网络策略分层：
    /// - `Disabled`：由零网络能力的 AppContainer 令牌执行真实进程隔离。
    /// - `Restricted`：在可信出站代理能够约束原始套接字之前严格拒绝执行；仅设置代理
    ///   环境变量不能形成安全边界。
    /// - `Full`：不限制网络。
    fn enforce_network_policy(&self, policy: &NetworkPolicy) -> Result<(), SandboxError> {
        match policy.level {
            NetworkAccessLevel::Disabled => Ok(()),
            NetworkAccessLevel::Restricted => {
                Err(SandboxError::NetworkDenied(
                    "Windows Restricted network policy requires a trusted egress broker; proxy environment variables can be bypassed by raw sockets".to_string(),
                ))
            }
            NetworkAccessLevel::Full => Ok(()),
        }
    }

    /// 在执行前强制执行文件系统策略。
    fn enforce_fs_policy(
        &self,
        policy: &FsPolicy,
        cwd: &Option<PathBuf>,
    ) -> Result<(), SandboxError> {
        match policy.level {
            FsAccessLevel::None => Err(SandboxError::FsDenied(
                "Filesystem access disabled by sandbox policy".to_string(),
            )),
            FsAccessLevel::ReadOnly | FsAccessLevel::ReadWrite => {
                let cwd = cwd.as_ref().ok_or_else(|| {
                    SandboxError::FsDenied(
                        "Restricted Windows filesystem policy requires an explicit workspace cwd"
                            .to_string(),
                    )
                })?;
                validate_workspace_cwd(cwd, policy)
            }
            FsAccessLevel::Full => Ok(()),
        }
    }

    fn enforce_policy(
        &self,
        policy: &SandboxPolicy,
        cwd: &Option<PathBuf>,
    ) -> Result<(), SandboxError> {
        self.enforce_network_policy(&policy.network)?;
        self.enforce_fs_policy(&policy.filesystem, cwd)?;
        // This backend is public: callers need not go through SandboxManager's
        // selection preflight. Reject shapes that would otherwise launch with
        // only a Job Object while claiming filesystem/network isolation.
        if !self.supports_policy(policy) {
            return Err(SandboxError::BackendNotAvailable(format!(
                "Windows backend cannot enforce {:?} network with {:?} filesystem access",
                policy.network.level, policy.filesystem.level,
            )));
        }
        Ok(())
    }
}

fn validate_workspace_cwd(cwd: &std::path::Path, policy: &FsPolicy) -> Result<(), SandboxError> {
    workspace_access_level(cwd, policy).map(|_| ())
}

pub(crate) fn workspace_access_level(
    cwd: &std::path::Path,
    policy: &FsPolicy,
) -> Result<FsAccessLevel, SandboxError> {
    let canonical_cwd = std::fs::canonicalize(cwd).map_err(|error| {
        SandboxError::FsDenied(format!(
            "Sandbox cwd cannot be canonicalized for workspace policy: {error}"
        ))
    })?;
    let cwd_text = canonical_cwd.to_string_lossy();
    let under_root = |roots: &[String]| {
        roots
            .iter()
            .filter_map(|root| {
                std::fs::canonicalize(root)
                    .ok()
                    .map(|canonical_root| canonical_root.to_string_lossy().to_string())
            })
            .any(|root| path_is_under(&cwd_text, &root))
    };
    if policy.level == FsAccessLevel::ReadWrite && under_root(&policy.writable_roots) {
        Ok(FsAccessLevel::ReadWrite)
    } else if matches!(
        policy.level,
        FsAccessLevel::ReadOnly | FsAccessLevel::ReadWrite
    ) && under_root(&policy.readable_roots)
    {
        Ok(FsAccessLevel::ReadOnly)
    } else {
        Err(SandboxError::FsDenied(format!(
            "Sandbox cwd '{}' is outside configured workspace roots",
            canonical_cwd.display()
        )))
    }
}

impl Default for WindowsJobObjectBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl SandboxBackendImpl for WindowsJobObjectBackend {
    fn is_available(&self) -> bool {
        cfg!(target_os = "windows")
    }

    fn supports_policy(&self, policy: &SandboxPolicy) -> bool {
        if !self.is_available() {
            return false;
        }
        // Metadata denies are installed for this launch's unique restricting
        // SID and pinned before any child is started. Setup errors fail closed.
        let policy_shape_supported = match (policy.network.level, policy.filesystem.level) {
            // Full + Full：无限制，不创建 AppContainer
            (NetworkAccessLevel::Full, FsAccessLevel::Full) => true,
            // Disabled + ReadOnly/ReadWrite：AppContainer 零能力令牌阻断网络 + 工作区 DACL
            (NetworkAccessLevel::Disabled, FsAccessLevel::ReadOnly | FsAccessLevel::ReadWrite) => {
                true
            }
            // Restricted 不能仅通过 AppContainer 能力安全表示。
            // 代理环境变量是建议性的，原始套接字可以绕过它们。
            // 未来的受信任出口代理可能使此策略形状可执行。
            (
                NetworkAccessLevel::Restricted,
                FsAccessLevel::ReadOnly | FsAccessLevel::ReadWrite,
            ) => false,
            // Full + restricted 文件系统不能仅由 Job Object 强制执行：
            // cwd 验证不是 OS 文件系统边界，无法提供只读语义。
            // 拒绝此形状，直到接入真正的 Windows 文件系统沙箱。
            (NetworkAccessLevel::Full, FsAccessLevel::ReadOnly | FsAccessLevel::ReadWrite) => false,
            _ => false,
        };
        policy_shape_supported
    }

    async fn execute(
        &self,
        program: &str,
        args: &[String],
        env: HashMap<String, String>,
        cwd: Option<PathBuf>,
        policy: &SandboxPolicy,
    ) -> SandboxOpResult<SandboxResult> {
        let start = Instant::now();

        // 强制执行策略
        self.enforce_policy(policy, &cwd)?;

        // 在 Windows 上使用 Job Object 执行
        #[cfg(target_os = "windows")]
        {
            return self.execute_with_job_object(program, args, env, cwd, policy, start, None);
        }

        // 非 Windows 平台的回退执行
        #[cfg(not(target_os = "windows"))]
        {
            self.execute_fallback(program, args, env, cwd, start)
        }
    }

    async fn execute_controlled(
        &self,
        program: &str,
        args: &[String],
        env: HashMap<String, String>,
        cwd: Option<PathBuf>,
        policy: &SandboxPolicy,
        cancellation_token: SandboxCancellationToken,
    ) -> SandboxOpResult<SandboxResult> {
        let start = Instant::now();
        if cancellation_token.is_cancelled() {
            return Err(SandboxError::Cancelled);
        }
        self.enforce_policy(policy, &cwd)?;

        #[cfg(target_os = "windows")]
        {
            return self.execute_with_job_object(
                program,
                args,
                env,
                cwd,
                policy,
                start,
                Some(cancellation_token),
            );
        }

        #[cfg(not(target_os = "windows"))]
        {
            if cancellation_token.is_cancelled() {
                return Err(SandboxError::Cancelled);
            }
            self.execute_fallback(program, args, env, cwd, start)
        }
    }

    fn transform_command(
        &self,
        program: &str,
        args: &[String],
        _policy: &SandboxPolicy,
    ) -> SandboxOpResult<(String, Vec<String>)> {
        Ok((program.to_string(), args.to_vec()))
    }

    fn backend_type(&self) -> SandboxBackend {
        SandboxBackend::WindowsJobObject
    }
}

impl WindowsJobObjectBackend {
    /// Check interpreter startup inside a disposable, fully isolated workspace.
    /// This is a readiness check only; the actual workspace policy must still
    /// pass preflight and be enforced again for every user command.
    #[cfg(target_os = "windows")]
    pub fn probe_command_runtime(&self, program: &str, args: &[String]) -> SandboxOpResult<()> {
        let workspace = tempfile::Builder::new()
            .prefix("poem-sandbox-runtime-")
            .tempdir()
            .map_err(|error| {
                SandboxError::BackendNotAvailable(format!(
                    "cannot create sandbox runtime probe workspace: {error}"
                ))
            })?;
        let root = workspace.path().display().to_string();
        let mut policy = SandboxPolicy::moderate();
        policy.filesystem.level = FsAccessLevel::ReadWrite;
        policy.filesystem.readable_roots = vec![root.clone()];
        policy.filesystem.writable_roots = vec![root];
        policy.network.level = NetworkAccessLevel::Disabled;
        policy.timeout_secs = 5;
        let result = self.execute_with_job_object(
            program,
            args,
            HashMap::new(),
            Some(workspace.path().into()),
            &policy,
            Instant::now(),
            None,
        )?;
        if !result.success || result.timed_out {
            return Err(SandboxError::BackendNotAvailable(format!(
                "sandbox interpreter startup probe failed (exit {}, timeout={}): {}",
                result.exit_code,
                result.timed_out,
                result.stderr.trim()
            )));
        }
        Ok(())
    }

    /// 使用完整 Job Object 隔离执行。
    #[cfg(target_os = "windows")]
    fn execute_with_job_object(
        &self,
        program: &str,
        args: &[String],
        env: HashMap<String, String>,
        cwd: Option<PathBuf>,
        policy: &SandboxPolicy,
        start: Instant,
        cancellation_token: Option<SandboxCancellationToken>,
    ) -> SandboxOpResult<SandboxResult> {
        if cancellation_token
            .as_ref()
            .is_some_and(SandboxCancellationToken::is_cancelled)
        {
            return Err(SandboxError::Cancelled);
        }
        if policy.network.level == NetworkAccessLevel::Restricted {
            return Err(SandboxError::NetworkDenied(
                "Windows Restricted network policy requires a trusted egress broker; proxy environment variables are not process isolation".to_string(),
            ));
        }

        // 决定是否创建 AppContainer：
        // - network=Disabled：AppContainer 零能力令牌阻断网络（最严格）
        // - network=Restricted：在 capability preflight 中拒绝，直到有可信 egress broker
        // - filesystem=ReadOnly/ReadWrite：AppContainer DACL 工作区隔离（需要 network=Disabled）
        // - network=Full + filesystem=Full：不创建 AppContainer，仅 Job Object
        let app_container = if matches!(
            policy.network.level,
            NetworkAccessLevel::Disabled | NetworkAccessLevel::Restricted
        ) && matches!(
            policy.filesystem.level,
            FsAccessLevel::ReadOnly | FsAccessLevel::ReadWrite
        ) {
            let workspace = cwd.as_ref().ok_or_else(|| {
                SandboxError::FsDenied(
                    "Windows AppContainer sandbox requires an explicit workspace cwd".to_string(),
                )
            })?;
            // cwd may be in a read-only root even when a different root is
            // writable. Its ACL must reflect that path's effective access.
            let workspace_access = workspace_access_level(workspace, &policy.filesystem)?;
            let profile = AppContainerProfile::for_workspace(workspace)?;
            profile.grant_workspace_access(workspace, workspace_access)?;
            for root in &policy.filesystem.readable_roots {
                let path = PathBuf::from(root);
                if path != *workspace && path.exists() {
                    // Extra roots are best-effort: system directories such as
                    // C:\Windows cannot be re-ACLed by a normal user and are
                    // already readable by AppContainers, so a failure here must
                    // not block the whole command.
                    if let Err(error) =
                        profile.grant_workspace_access(&path, FsAccessLevel::ReadOnly)
                    {
                        tracing::warn!(path = %path.display(), %error, "skipping read root ACL grant");
                    }
                }
            }
            if policy.filesystem.level == FsAccessLevel::ReadWrite {
                for root in &policy.filesystem.writable_roots {
                    let path = PathBuf::from(root);
                    if path != *workspace {
                        profile.grant_workspace_access(&path, FsAccessLevel::ReadWrite)?;
                    }
                }
            }
            profile.protect_runtime_configuration(workspace)?;
            profile.protect_metadata(policy)?;
            tracing::debug!(
                app_container = ?profile.name(),
                network = ?policy.network.level,
                "launching Windows AppContainer sandbox"
            );
            Some(profile)
        } else {
            tracing::debug!(
                network = ?policy.network.level,
                filesystem = ?policy.filesystem.level,
                "Skipping AppContainer, using Job Object only"
            );
            None
        };
        let mut explicit_env = env
            .into_iter()
            .map(|(key, value)| (key.into(), value.into()))
            .collect::<Vec<(std::ffi::OsString, std::ffi::OsString)>>();
        let has_explicit_environment = !explicit_env.is_empty();
        if has_explicit_environment {
            explicit_env.push(("POEM_SANDBOX_ENFORCED".into(), "1".into()));
            if policy.network.level != NetworkAccessLevel::Full {
                explicit_env.push((
                    "POEM_SANDBOX_NETWORK".into(),
                    match policy.network.level {
                        NetworkAccessLevel::Disabled => "disabled".into(),
                        NetworkAccessLevel::Restricted => "restricted".into(),
                        _ => "full".into(),
                    },
                ));
            }
        }
        // 子进程环境只包含白名单内的父进程变量（SystemRoot/ComSpec/PATH/TEMP 等）
        // 加上显式请求/配置的变量；其余父进程变量（尤其是令牌、密钥）一律不继承。
        let child_env = crate::windows_environment::filter_sandbox_environment(
            std::env::vars_os(),
            &explicit_env,
        );
        let mut launch_request = crate::windows_launcher::WindowsLaunchRequest::new(program)
            .with_args(args.iter().map(std::ffi::OsString::from))
            .with_env(child_env)
            .with_inherit_environment(false)
            .with_active_process_limit(policy.max_processes)
            .with_max_job_memory_bytes(policy.max_memory_mb.saturating_mul(1024 * 1024))
            .with_cpu_time_limit_ms(policy.timeout_secs.saturating_mul(1_000))
            .with_security_capabilities(
                app_container
                    .as_ref()
                    .map(AppContainerProfile::security_capabilities),
            );
        if let Some(profile) = &app_container {
            launch_request = launch_request
                .with_primary_token(profile.restricted_token())
                .with_desktop(profile.desktop_name());
        }
        if let Some(cwd) = cwd {
            launch_request = launch_request.with_cwd(cwd);
        }
        // Authorize the exact image selected by the child's PATH/cwd, keeping
        // its original location for adjacent DLLs and resources.
        launch_request.program =
            crate::windows_launcher::resolve_launch_executable(&launch_request)
                .map_err(SandboxError::ExecutionFailed)?;
        if let Some(profile) = &app_container {
            profile.authorize_executable(&launch_request.program)?;
        }
        if cancellation_token
            .as_ref()
            .is_some_and(SandboxCancellationToken::is_cancelled)
        {
            return Err(SandboxError::Cancelled);
        }
        let mut process = crate::windows_launcher::launch_windows_process(launch_request)
            .map_err(SandboxError::ExecutionFailed)?;
        let stdout_reader_handle = process.take_stdout().ok_or_else(|| {
            SandboxError::ExecutionFailed("Windows launcher stdout pipe unavailable".to_string())
        })?;
        let stderr_reader_handle = process.take_stderr().ok_or_else(|| {
            SandboxError::ExecutionFailed("Windows launcher stderr pipe unavailable".to_string())
        })?;
        let stdout_reader = spawn_windows_pipe_reader("stdout", stdout_reader_handle)?;
        let stderr_reader = spawn_windows_pipe_reader("stderr", stderr_reader_handle)?;

        {
            // 等待完成或超时。
            let wait_started = Instant::now();
            let timeout = (policy.timeout_secs > 0)
                .then(|| std::time::Duration::from_secs(policy.timeout_secs));
            let mut timed_out = false;
            let mut cancelled = false;
            loop {
                if process.wait(10).map_err(SandboxError::ExecutionFailed)? {
                    break;
                }
                if cancellation_token
                    .as_ref()
                    .is_some_and(SandboxCancellationToken::is_cancelled)
                {
                    cancelled = true;
                    process.terminate(1);
                    let _ = process.wait(5_000);
                    break;
                }
                if timeout.is_some_and(|timeout| wait_started.elapsed() >= timeout) {
                    timed_out = true;
                    process.terminate(1);
                    let _ = process.wait(5_000);
                    break;
                }
            }

            // 步骤 11：获取退出码
            let exit_code = process.exit_code().map_err(SandboxError::ExecutionFailed)?;

            // 步骤 12：检查 OOM（Windows OOM 退出码：0xC0000017）
            let oom_killed = exit_code == 0xC0000017;

            // 步骤 13：释放进程所有权并收集输出。
            drop(process);
            let stdout = collect_windows_pipe_reader("stdout", stdout_reader)?;
            let stderr = collect_windows_pipe_reader("stderr", stderr_reader)?;

            if cancelled {
                return Err(SandboxError::Cancelled);
            }

            let mut stderr = decode_captured_windows_output(stderr);
            if app_container.is_some()
                && exit_code == 0xFFFF0000
                && stderr.contains("CLR")
                && stderr.contains("80070005")
            {
                stderr.push_str("\nThe CLR runtime could not initialize under the AppContainer/restricted token (HRESULT 0x80070005). The sandbox remains enforced; the command was not retried with host permissions.\n");
            }
            if app_container.is_some() && stderr.is_empty() {
                match exit_code {
                    0xC0000135 => stderr = "Windows could not load this executable's DLL dependencies inside the AppContainer. The interpreter installation and its dependencies must permit package read/execute access; the sandbox has not retried with host permissions.".into(),
                    0xC0000142 => stderr = "Windows could not initialize this executable inside the AppContainer. Check interpreter compatibility and package read/execute permissions; the sandbox has not retried with host permissions.".into(),
                    _ => (),
                }
            }
            Ok(SandboxResult {
                success: exit_code == 0,
                exit_code: exit_code as i32,
                stdout: decode_captured_windows_output(stdout),
                stderr,
                duration_ms: start.elapsed().as_millis() as u64,
                timed_out,
                oom_killed,
                resource_usage: crate::ResourceUsage::default(),
            })
        }
    }

    /// 无 Job Object 的回退执行。
    #[allow(dead_code)]
    fn execute_fallback(
        &self,
        program: &str,
        args: &[String],
        env: HashMap<String, String>,
        cwd: Option<PathBuf>,
        start: Instant,
    ) -> SandboxOpResult<SandboxResult> {
        let mut cmd = Command::new(program);
        cmd.args(args);

        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }

        for (key, value) in env {
            cmd.env(key, value);
        }

        let output = cmd
            .output()
            .map_err(|e| SandboxError::ExecutionFailed(format!("Execution failed: {}", e)))?;

        let stdout = decode_windows_process_output(&output.stdout);
        let stderr = decode_windows_process_output(&output.stderr);

        Ok(SandboxResult {
            success: output.status.success(),
            exit_code: output.status.code().unwrap_or(-1),
            stdout,
            stderr,
            duration_ms: start.elapsed().as_millis() as u64,
            timed_out: false,
            oom_killed: false,
            resource_usage: crate::ResourceUsage::default(),
        })
    }
}

#[cfg(target_os = "windows")]
type WindowsPipeReader = std::sync::mpsc::Receiver<std::io::Result<crate::io_util::CapturedOutput>>;

#[cfg(target_os = "windows")]
fn spawn_windows_pipe_reader(
    name: &'static str,
    file: std::fs::File,
) -> Result<WindowsPipeReader, SandboxError> {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name(format!("poem-sandbox-{name}-reader"))
        .spawn(move || {
            let _ = sender.send(crate::io_util::capture_output(file));
        })
        .map_err(|error| {
            SandboxError::ExecutionFailed(format!("cannot spawn {name} reader: {error}"))
        })?;
    Ok(receiver)
}

#[cfg(target_os = "windows")]
fn collect_windows_pipe_reader(
    name: &str,
    receiver: WindowsPipeReader,
) -> Result<crate::io_util::CapturedOutput, SandboxError> {
    // 进程树在此等待之前已被终止。保持排空有界，但为高并行负载下的读取器线程
    // 允许足够的调度器松弛。
    const PIPE_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
    receiver
        .recv_timeout(PIPE_DRAIN_TIMEOUT)
        .map_err(|error| {
            SandboxError::ExecutionFailed(format!(
                "Windows sandbox {name} pipe did not close after process-tree termination: {error}"
            ))
        })?
        .map_err(|error| SandboxError::ExecutionFailed(format!("Read {name} failed: {error}")))
}

#[cfg(target_os = "windows")]
fn decode_captured_windows_output(output: crate::io_util::CapturedOutput) -> String {
    let mut bytes = output.bytes.as_slice();
    if output.truncated {
        if bytes.starts_with(&[0xFF, 0xFE]) || looks_like_utf16le(bytes) {
            bytes = &bytes[..bytes.len() / 2 * 2];
            if let Some(last) = bytes.last_chunk::<2>() {
                if (0xD800..=0xDBFF).contains(&u16::from_le_bytes(*last)) {
                    bytes = &bytes[..bytes.len() - 2];
                }
            }
        } else {
            // A cut through a final UTF-8 code point must not make the entire
            // otherwise valid prefix look like legacy Windows code-page text.
            if let Err(error) = std::str::from_utf8(bytes) {
                if error.error_len().is_none() {
                    bytes = &bytes[..error.valid_up_to()];
                } else if bytes
                    .last()
                    .is_some_and(|last| (0x81..=0xFE).contains(last))
                    && encoding_rs::GBK
                        .decode_without_bom_handling_and_without_replacement(bytes)
                        .is_none()
                    && encoding_rs::GBK
                        .decode_without_bom_handling_and_without_replacement(
                            &bytes[..bytes.len() - 1],
                        )
                        .is_some()
                {
                    // GBK also has two-byte characters. Discard only a final
                    // incomplete lead byte, keeping the valid legacy prefix.
                    bytes = &bytes[..bytes.len() - 1];
                }
            }
        }
    }
    let mut text = decode_windows_process_output(bytes);
    if output.truncated {
        text.push_str(&crate::io_util::output_truncation_notice());
    }
    text
}

fn decode_windows_process_output(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if looks_like_utf16le(bytes) {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        if let Ok(text) = String::from_utf16(&units) {
            return text;
        }
    }
    // 合法 UTF-8 优先；否则按中文 Windows 默认代码页 GBK 解码。
    // 直接 from_utf8_lossy 会把 GBK 字节变成 U+FFFD，错误信息永久丢失。
    match std::str::from_utf8(bytes) {
        // Valid UTF-8 can contain CJK code points whose two UTF-16 bytes also
        // spell ASCII. That coincidence is not evidence of an encoding error.
        Ok(text) => text.to_owned(),
        Err(_) => {
            let (decoded, _, had_errors) = encoding_rs::GBK.decode(bytes);
            if had_errors {
                repair_utf8_bytes_read_as_utf16le(&String::from_utf8_lossy(bytes))
            } else {
                decoded.into_owned()
            }
        }
    }
}

fn looks_like_utf16le(bytes: &[u8]) -> bool {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(2) {
        return false;
    }
    let odd_nuls = bytes
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|byte| **byte == 0)
        .count();
    odd_nuls * 3 >= bytes.len() / 2
}

fn repair_utf8_bytes_read_as_utf16le(text: &str) -> String {
    let mut total = 0usize;
    let mut suspicious = 0usize;
    for ch in text.chars() {
        total += 1;
        let value = ch as u32;
        if (0x2500..=0x9FFF).contains(&value) || (0xE000..=0xF8FF).contains(&value) {
            suspicious += 1;
        }
    }
    if total < 4 || suspicious * 100 < total * 35 {
        return text.to_string();
    }

    let mut bytes = Vec::with_capacity(text.len());
    for ch in text.chars() {
        let value = ch as u32;
        if value > u16::MAX as u32 {
            return text.to_string();
        }
        bytes.extend_from_slice(&(value as u16).to_le_bytes());
    }
    String::from_utf8(bytes).unwrap_or_else(|_| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn disabled_network_with_full_filesystem_is_not_supported_without_isolation() {
        // Disabled network is only enforced by the zero-capability AppContainer,
        // which is created only for ReadOnly/ReadWrite filesystems. Full filesystem
        // must therefore be rejected by the policy shape check (fail closed).
        let backend = WindowsJobObjectBackend::new();
        let mut policy = SandboxPolicy::relaxed();
        policy.network.level = NetworkAccessLevel::Disabled;
        policy.filesystem.level = FsAccessLevel::Full;
        assert!(!backend.supports_policy(&policy));
    }

    #[test]
    fn windows_appcontainer_supports_protected_workspace_paths() {
        let mut policy = SandboxPolicy::strict().with_writable_root("C:\\workspace");
        assert!(!policy.protected_write_paths().is_empty());
        #[cfg(target_os = "windows")]
        assert!(WindowsJobObjectBackend::new().supports_policy(&policy));

        // Stale writable roots do not grant writes for a ReadOnly policy.
        policy.filesystem.level = FsAccessLevel::ReadOnly;
        #[cfg(target_os = "windows")]
        assert!(WindowsJobObjectBackend::new().supports_policy(&policy));
        policy.filesystem.level = FsAccessLevel::ReadWrite;

        // An explicitly disabled carve-out does not claim protection and can
        // continue through the existing AppContainer workspace ACL path.
        policy.protect_workspace_metadata = false;
        assert!(policy.protected_write_paths().is_empty());
        #[cfg(target_os = "windows")]
        assert!(WindowsJobObjectBackend::new().supports_policy(&policy));
    }

    #[tokio::test]
    async fn windows_appcontainer_direct_execution_requires_an_explicit_workspace() {
        let policy = SandboxPolicy::strict().with_writable_root("C:\\workspace");
        let backend = WindowsJobObjectBackend::new();
        let direct = backend
            .execute("must-not-start.exe", &[], HashMap::new(), None, &policy)
            .await;
        assert!(matches!(direct, Err(SandboxError::FsDenied(_))));

        let controlled = backend
            .execute_controlled(
                "must-not-start.exe",
                &[],
                HashMap::new(),
                None,
                &policy,
                SandboxCancellationToken::new(),
            )
            .await;
        assert!(matches!(controlled, Err(SandboxError::FsDenied(_))));
    }

    #[test]
    fn test_windows_backend_creation() {
        let backend = WindowsJobObjectBackend::new();
        #[cfg(target_os = "windows")]
        assert!(backend.is_available());
        #[cfg(not(target_os = "windows"))]
        assert!(!backend.is_available());
    }

    #[test]
    fn decodes_gbk_error_output_instead_of_replacing_with_u_fffd() {
        // 中文 Windows 的 "拒绝访问。"（GBK 字节）不能被 from_utf8_lossy 毁掉。
        let (gbk, _, had_errors) = encoding_rs::GBK.encode("拒绝访问。");
        assert!(!had_errors);
        assert_eq!(decode_windows_process_output(&gbk), "拒绝访问。");
        // 合法 UTF-8 保持原样。
        assert_eq!(
            decode_windows_process_output("拒绝访问。".as_bytes()),
            "拒绝访问。"
        );
        assert_eq!(
            decode_windows_process_output(b"Mode Length Name"),
            "Mode Length Name"
        );
    }

    #[cfg(windows)]
    #[test]
    fn truncated_utf8_does_not_make_the_retained_prefix_decode_as_gbk() {
        use crate::io_util::{MAX_CAPTURED_OUTPUT_BYTES, capture_output, output_truncation_notice};
        for (prefix, character) in [("", "界"), ("A", "🦀")] {
            let text = format!(
                "{prefix}{}",
                character.repeat(MAX_CAPTURED_OUTPUT_BYTES / character.len() + 2)
            );
            let captured = capture_output(text.as_bytes()).unwrap();
            assert!(captured.truncated);
            let expected = format!(
                "{prefix}{}{}",
                character.repeat((MAX_CAPTURED_OUTPUT_BYTES - prefix.len()) / character.len()),
                output_truncation_notice()
            );
            assert!(
                decode_captured_windows_output(captured) == expected,
                "truncated UTF-8 must retain complete characters for {character:?}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn truncated_utf16_does_not_leave_half_a_surrogate_pair() {
        use crate::io_util::{MAX_CAPTURED_OUTPUT_BYTES, capture_output, output_truncation_notice};
        let prefix = "界".repeat(MAX_CAPTURED_OUTPUT_BYTES / 2 - 2);
        let text = format!("{prefix}🦀");
        let bytes = [0xFF, 0xFE]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect::<Vec<_>>();
        let captured = capture_output(bytes.as_slice()).unwrap();
        assert!(captured.truncated);
        assert!(
            decode_captured_windows_output(captured)
                == format!("{prefix}{}", output_truncation_notice()),
            "must retain only complete UTF-16 characters"
        );
    }

    #[cfg(windows)]
    #[test]
    fn truncated_gbk_keeps_the_valid_prefix_when_cut_through_a_character() {
        use crate::io_util::{MAX_CAPTURED_OUTPUT_BYTES, capture_output, output_truncation_notice};
        let text = format!("A{}", "界".repeat(MAX_CAPTURED_OUTPUT_BYTES / 2 + 1));
        let (bytes, _, had_errors) = encoding_rs::GBK.encode(&text);
        assert!(!had_errors);
        let captured = capture_output(bytes.as_ref()).unwrap();
        assert!(captured.truncated);
        let expected = format!(
            "A{}{}",
            "界".repeat((MAX_CAPTURED_OUTPUT_BYTES - 1) / 2),
            output_truncation_notice()
        );
        assert!(
            decode_captured_windows_output(captured) == expected,
            "must keep complete GBK characters"
        );
    }

    #[test]
    fn decodes_utf8_output_that_was_interpreted_as_utf16le() {
        let mojibake = utf8_bytes_read_as_utf16le_for_test("Mode Length Name");
        let repaired = repair_utf8_bytes_read_as_utf16le(&mojibake);
        assert!(repaired.contains("Mode"));
        assert!(repaired.contains("Length"));
        assert!(repaired.contains("Name"));
    }

    #[test]
    fn valid_utf8_cjk_is_not_reinterpreted_as_packed_ascii() {
        for text in ["界界界界", "界界界界\n", "世界🌏"] {
            assert_eq!(decode_windows_process_output(text.as_bytes()), text);
        }
    }

    fn utf8_bytes_read_as_utf16le_for_test(text: &str) -> String {
        text.as_bytes()
            .chunks(2)
            .map(|chunk| {
                let lo = chunk[0];
                let hi = chunk.get(1).copied().unwrap_or(0);
                char::from_u32(u16::from_le_bytes([lo, hi]) as u32).unwrap()
            })
            .collect()
    }

    #[test]
    fn test_network_policy_enforcement() {
        let backend = WindowsJobObjectBackend::new();

        let disabled_policy = NetworkPolicy {
            level: NetworkAccessLevel::Disabled,
            allowed_hosts: vec![],
            denied_hosts: vec![],
            proxy: None,
        };
        assert!(backend.enforce_network_policy(&disabled_policy).is_ok());

        let restricted_policy = NetworkPolicy {
            level: NetworkAccessLevel::Restricted,
            allowed_hosts: vec!["api.example.com".to_string()],
            denied_hosts: vec!["*".to_string()],
            proxy: None,
        };
        assert!(backend.enforce_network_policy(&restricted_policy).is_err());
        let restricted_with_proxy = NetworkPolicy {
            proxy: Some(
                ProxyConfig::new()
                    .with_http("http://127.0.0.1:8080")
                    .with_https("http://127.0.0.1:8080"),
            ),
            ..restricted_policy
        };
        assert!(
            backend
                .enforce_network_policy(&restricted_with_proxy)
                .is_err()
        );

        let full_policy = NetworkPolicy {
            level: NetworkAccessLevel::Full,
            allowed_hosts: vec![],
            denied_hosts: vec![],
            proxy: None,
        };
        assert!(backend.enforce_network_policy(&full_policy).is_ok());
    }

    #[test]
    fn workspace_preflight_rejects_sibling_prefix_and_outside_root() {
        let base = std::env::temp_dir().join(format!(
            "poem-sandbox-workspace-boundary-{}",
            std::process::id()
        ));
        let workspace = base.join("workspace");
        let sibling = base.join("workspace-evil");
        let outside = base.join("outside");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let policy = FsPolicy {
            level: FsAccessLevel::ReadWrite,
            readable_roots: vec![workspace.display().to_string()],
            writable_roots: vec![workspace.display().to_string()],
        };

        assert!(validate_workspace_cwd(&workspace, &policy).is_ok());
        assert!(validate_workspace_cwd(&sibling, &policy).is_err());
        assert!(validate_workspace_cwd(&outside, &policy).is_err());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn restricted_policy_fails_closed_while_disabled_uses_appcontainer() {
        let backend = WindowsJobObjectBackend::new();
        let mut policy = SandboxPolicy::relaxed();
        policy.network.level = NetworkAccessLevel::Restricted;
        policy.filesystem.level = FsAccessLevel::ReadWrite;
        assert!(!backend.supports_policy(&policy));

        // 但 Restricted + Full 文件系统仍不支持（Full fs 无需 AppContainer 工作区隔离）
        policy.network.level = NetworkAccessLevel::Restricted;
        policy.filesystem.level = FsAccessLevel::Full;
        assert!(!backend.supports_policy(&policy));

        policy.network.level = NetworkAccessLevel::Disabled;
        policy.filesystem.level = FsAccessLevel::ReadWrite;
        #[cfg(target_os = "windows")]
        assert!(backend.supports_policy(&policy));

        policy.filesystem.level = FsAccessLevel::Full;
        policy.network.level = NetworkAccessLevel::Full;
        #[cfg(target_os = "windows")]
        assert!(backend.supports_policy(&policy));

        policy.filesystem.level = FsAccessLevel::ReadOnly;
        assert!(!backend.supports_policy(&policy));
        policy.filesystem.level = FsAccessLevel::ReadWrite;
        assert!(!backend.supports_policy(&policy));
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn controlled_job_object_cancellation_terminates_process_before_side_effect() {
        let root = std::env::temp_dir().join(format!(
            "poem_sandbox_cancel_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let marker = root.join("orphan-marker.txt");
        let command = format!(
            "Start-Sleep -Seconds 2; Set-Content -LiteralPath '{}' -Value orphan",
            marker.display()
        );
        let args = vec![
            "-NoProfile".to_string(),
            "-NonInteractive".to_string(),
            "-Command".to_string(),
            command,
        ];
        let mut policy = SandboxPolicy::relaxed();
        policy.network.level = NetworkAccessLevel::Full;
        let token = SandboxCancellationToken::new();
        let cancel_token = token.clone();
        let cancellation_thread = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            cancel_token.cancel();
        });
        let started = Instant::now();

        let result = WindowsJobObjectBackend::new()
            .execute_controlled(
                "powershell.exe",
                &args,
                HashMap::new(),
                Some(root.clone()),
                &policy,
                token,
            )
            .await;
        cancellation_thread.join().unwrap();

        assert!(
            matches!(result, Err(SandboxError::Cancelled)),
            "unexpected controlled execution result: {result:?}"
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        std::thread::sleep(std::time::Duration::from_millis(2_300));
        assert!(!marker.exists(), "cancelled sandbox left a running process");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn app_container_enforces_network_disabled_and_workspace_dacl_execution() {
        let root = std::env::temp_dir().join(format!(
            "poem_app_container_execution_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let broker = root.join("poem-sandbox-broker.exe");
        std::fs::copy(
            PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join("System32")
                .join("cmd.exe"),
            &broker,
        )
        .unwrap();
        let marker = root.join("contained-marker.txt");
        let marker_path = marker.display().to_string();
        assert!(!marker_path.chars().any(char::is_whitespace));
        let args = vec![
            "/D".to_string(),
            "/C".to_string(),
            format!("echo contained>{marker_path}"),
        ];
        let mut policy = SandboxPolicy::relaxed();
        policy.filesystem.level = FsAccessLevel::ReadWrite;
        policy.filesystem.readable_roots = vec![root.display().to_string()];
        policy.filesystem.writable_roots = vec![root.display().to_string()];
        policy.protect_workspace_metadata = false;
        policy.network.level = NetworkAccessLevel::Disabled;
        policy.timeout_secs = 5;

        let result = WindowsJobObjectBackend::new()
            .execute(
                broker.to_str().unwrap(),
                &args,
                HashMap::new(),
                Some(root.clone()),
                &policy,
            )
            .await;

        let result = result.expect("AppContainer workspace launch");

        assert_eq!(result.exit_code, 0, "sandbox stderr: {}", result.stderr);
        assert_eq!(
            std::fs::read_to_string(&marker).unwrap().trim(),
            "contained"
        );
        let config_marker = root.join(".poem/settings.local.json");
        let config_args = vec![
            "/D".into(),
            "/C".into(),
            format!("echo escaped>{}", config_marker.display()),
        ];
        let config_result = WindowsJobObjectBackend::new()
            .execute(
                broker.to_str().unwrap(),
                &config_args,
                HashMap::new(),
                Some(root.clone()),
                &policy,
            )
            .await
            .expect("protected configuration launch");
        assert_ne!(
            config_result.exit_code, 0,
            "sandbox command mutated its own policy"
        );
        assert_eq!(std::fs::read_to_string(&config_marker).unwrap(), "{}");
        // A stricter execution in the same workspace must not inherit prior grants.
        std::fs::remove_file(&marker).unwrap();
        policy.filesystem.level = FsAccessLevel::ReadOnly;
        policy.filesystem.writable_roots.clear();
        let readonly = WindowsJobObjectBackend::new()
            .execute(
                broker.to_str().unwrap(),
                &args,
                HashMap::new(),
                Some(root.clone()),
                &policy,
            )
            .await
            .expect("read-only launch after read-write launch");
        assert_ne!(
            readonly.exit_code, 0,
            "prior write grant leaked into read-only execution"
        );
        assert!(
            !marker.exists(),
            "read-only execution escaped through a reused AppContainer SID"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn app_container_reads_additional_root_without_write_access() {
        let base = std::env::temp_dir().join(format!(
            "poem_read_root_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let workspace = base.join("workspace");
        let assets = base.join("assets");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&assets).unwrap();
        let input = assets.join("library.txt");
        let forbidden = assets.join("forbidden.txt");
        std::fs::write(&input, "portable-library").unwrap();
        let broker = workspace.join("poem-sandbox-broker.exe");
        std::fs::copy(
            PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/cmd.exe"),
            &broker,
        )
        .unwrap();
        let mut policy = SandboxPolicy::relaxed();
        policy.filesystem.level = FsAccessLevel::ReadWrite;
        policy.filesystem.readable_roots = vec![
            workspace.display().to_string(),
            assets.display().to_string(),
        ];
        policy.filesystem.writable_roots = vec![workspace.display().to_string()];
        policy.protect_workspace_metadata = false;
        policy.network.level = NetworkAccessLevel::Disabled;
        policy.timeout_secs = 5;
        let backend = WindowsJobObjectBackend::new();
        let read = backend
            .execute(
                broker.to_str().unwrap(),
                &[
                    "/D".into(),
                    "/C".into(),
                    format!("type {}", input.display()),
                ],
                HashMap::new(),
                Some(workspace.clone()),
                &policy,
            )
            .await
            .unwrap();
        assert_eq!(read.exit_code, 0, "{read:?}");
        assert!(read.stdout.contains("portable-library"), "{read:?}");
        let write = backend
            .execute(
                broker.to_str().unwrap(),
                &[
                    "/D".into(),
                    "/C".into(),
                    format!("echo denied>{}", forbidden.display()),
                ],
                HashMap::new(),
                Some(workspace),
                &policy,
            )
            .await
            .unwrap();
        assert_ne!(write.exit_code, 0, "{write:?}");
        assert!(!forbidden.exists());
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn app_container_cannot_write_workspace_sibling() {
        let base = std::env::temp_dir().join(format!(
            "poem_app_container_escape_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let workspace = base.join("workspace");
        let sibling = base.join("workspace-sibling");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        let target = sibling.join("escape-marker.txt");
        let broker = workspace.join("poem-sandbox-broker.exe");
        std::fs::copy(
            PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join("System32")
                .join("cmd.exe"),
            &broker,
        )
        .unwrap();
        let target_path = target.display().to_string();
        assert!(!target_path.chars().any(char::is_whitespace));
        let args = vec![
            "/D".to_string(),
            "/C".to_string(),
            format!("echo escaped>{target_path}"),
        ];
        let mut policy = SandboxPolicy::relaxed();
        policy.filesystem.level = FsAccessLevel::ReadWrite;
        policy.filesystem.readable_roots = vec![workspace.display().to_string()];
        policy.filesystem.writable_roots = vec![workspace.display().to_string()];
        policy.protect_workspace_metadata = false;
        policy.network.level = NetworkAccessLevel::Disabled;
        policy.timeout_secs = 5;

        let result = WindowsJobObjectBackend::new()
            .execute(
                broker.to_str().unwrap(),
                &args,
                HashMap::new(),
                Some(workspace.clone()),
                &policy,
            )
            .await;

        let result = result.expect("AppContainer sibling escape attempt must run to a denied exit");

        assert_ne!(
            result.exit_code, 0,
            "AppContainer escaped workspace: {result:?}"
        );
        assert!(
            !target.exists(),
            "AppContainer created a sibling workspace file"
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn app_container_cannot_reach_host_loopback_listener() {
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let accepted = Arc::new(AtomicBool::new(false));
        let accepted_by_listener = accepted.clone();
        let listener_thread = std::thread::spawn(move || {
            let deadline = Instant::now() + std::time::Duration::from_secs(4);
            while Instant::now() < deadline {
                match listener.accept() {
                    Ok(_) => {
                        accepted_by_listener.store(true, Ordering::SeqCst);
                        return;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => return,
                }
            }
        });

        let root = std::env::temp_dir().join(format!(
            "poem_app_container_network_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let curl = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32")
            .join("curl.exe");
        assert!(
            curl.is_file(),
            "Windows curl.exe is required for network isolation E2E"
        );
        let mut policy = SandboxPolicy::relaxed();
        policy.filesystem.level = FsAccessLevel::ReadWrite;
        policy.filesystem.readable_roots = vec![root.display().to_string()];
        policy.filesystem.writable_roots = vec![root.display().to_string()];
        policy.protect_workspace_metadata = false;
        policy.network.level = NetworkAccessLevel::Disabled;
        policy.timeout_secs = 5;
        let args = vec![
            "--noproxy".to_string(),
            "*".to_string(),
            "--connect-timeout".to_string(),
            "2".to_string(),
            format!("http://{address}/"),
        ];

        let result = WindowsJobObjectBackend::new()
            .execute(
                curl.to_str().unwrap(),
                &args,
                HashMap::new(),
                Some(root.clone()),
                &policy,
            )
            .await;

        let result = result.expect("AppContainer loopback attempt must run to a denied exit");
        listener_thread.join().unwrap();

        assert_ne!(
            result.exit_code, 0,
            "AppContainer reached host loopback: {result:?}"
        );
        assert!(
            !accepted.load(Ordering::SeqCst),
            "zero-capability AppContainer connected to host loopback listener"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn test_fs_policy_enforcement() {
        let backend = WindowsJobObjectBackend::new();

        let none_policy = FsPolicy {
            level: FsAccessLevel::None,
            readable_roots: vec![],
            writable_roots: vec![],
        };
        assert!(backend.enforce_fs_policy(&none_policy, &None).is_err());

        let full_policy = FsPolicy {
            level: FsAccessLevel::Full,
            readable_roots: vec![],
            writable_roots: vec![],
        };
        assert!(backend.enforce_fs_policy(&full_policy, &None).is_ok());
    }
}
