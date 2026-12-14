//! 基于 Linux Landlock 的沙箱后端，提供完整的 LSM 集成。
//!
//! 本模块使用 Linux Landlock LSM 提供全面沙箱，包括文件系统访问控制、网络限制和资源限制。
//!
//! ## 功能特性
//!
//! - 文件系统访问控制（读/写/执行）
//! - 网络套接字限制（ABI 4+）
//! - 进程执行控制
//! - 通过 setrlimit 设置资源限制
//! - Seccomp-bpf 集成（可选）
//! - 命名空间隔离
//!
//! ## 系统要求
//!
//! - Linux 内核 5.13+ 支持基本 Landlock
//! - Linux 内核 5.19+ 支持网络限制（ABI 2）
//! - Linux 内核 6.6+ 支持完整功能（ABI 4）

use crate::common::*;
use crate::error::{SandboxError, SandboxOpResult};
use async_trait::async_trait;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
#[cfg(all(feature = "landlock", target_os = "linux"))]
use std::process::Command;
use std::time::{Duration, Instant};
use tracing::debug;

/// 基于 Linux Landlock 的沙箱后端，提供完整的 LSM 支持。
#[allow(dead_code)]
pub struct LinuxLandlockBackend {
    /// 当前系统是否支持 Landlock
    supported: bool,
    /// 检测到的 ABI 版本
    abi_version: u32,
    /// seccomp 是否可用
    seccomp_available: bool,
    /// 用户命名空间是否可用
    user_ns_available: bool,
}

impl LinuxLandlockBackend {
    pub fn new() -> Self {
        let user_ns_available = Self::check_user_namespace();
        let (supported, abi_version) = Self::detect_landlock_capabilities();
        let seccomp_available = Self::check_seccomp_support();

        debug!(
            "Landlock backend initialized: supported={}, abi={}, seccomp={}, user_ns={}",
            supported, abi_version, seccomp_available, user_ns_available
        );

        Self {
            supported,
            abi_version,
            seccomp_available,
            user_ns_available,
        }
    }

    /// 检查用户命名空间是否可用。
    fn check_user_namespace() -> bool {
        Path::new("/proc/self/ns/user").exists()
    }

    /// 检查 seccomp-bpf 是否可用。
    fn check_seccomp_support() -> bool {
        // 通过 /proc 检查 seccomp 支持
        Path::new("/proc/self/status").exists()
    }

    /// 检测 Landlock 功能和 ABI 版本。
    fn detect_landlock_capabilities() -> (bool, u32) {
        // 尝试读取内核版本
        if let Ok(version) = std::fs::read_to_string("/proc/version") {
            let parts: Vec<&str> = version.split_whitespace().collect();
            if parts.len() >= 3 {
                let version_str = parts[2];
                let version_parts: Vec<&str> = version_str.split('.').collect();
                if version_parts.len() >= 2 {
                    if let (Ok(major), Ok(minor)) = (
                        version_parts[0].parse::<u32>(),
                        version_parts[1].parse::<u32>(),
                    ) {
                        let abi = Self::kernel_to_abi_version(major, minor);
                        return (abi > 0, abi);
                    }
                }
            }
        }
        (false, 0)
    }

    /// 将内核版本转换为 Landlock ABI 版本。
    fn kernel_to_abi_version(major: u32, minor: u32) -> u32 {
        match (major, minor) {
            // ABI 1：Linux 5.13-5.18
            (5, 13..=18) => 1,
            // ABI 2：Linux 5.19、6.0-6.1
            (5, 19..=99) => 2,
            (6, 0..=1) => 2,
            // ABI 3：Linux 6.2-6.5
            (6, 2..=5) => 3,
            // ABI 4+：Linux 6.6+
            (6, 6..=99) => 4,
            (7.., _) => 4,
            _ => 0,
        }
    }

    /// 检查是否支持 Landlock。
    pub fn is_landlock_supported(&self) -> bool {
        self.supported
    }

    /// 获取检测到的 ABI 版本。
    pub fn abi_version(&self) -> u32 {
        self.abi_version
    }

    /// 检查是否支持网络限制（ABI 2+）。
    pub fn supports_network_restrictions(&self) -> bool {
        self.abi_version >= 2
    }

    /// 检查 seccomp 是否可用。
    pub fn supports_seccomp(&self) -> bool {
        self.seccomp_available
    }

    /// 获取功能特性摘要。
    pub fn features(&self) -> LandlockFeatures {
        // 在非 Linux 系统上，文件系统特性应为 false
        #[cfg(target_os = "linux")]
        {
            LandlockFeatures {
                abi_version: self.abi_version,
                filesystem: self.abi_version > 0,
                network: self.supports_network_restrictions(),
                seccomp: self.seccomp_available,
                user_namespace: self.user_ns_available,
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            LandlockFeatures {
                abi_version: 0,
                filesystem: false,
                network: false,
                seccomp: false,
                user_namespace: false,
            }
        }
    }

    /// 根据策略构建完整的 Landlock 规则集。
    #[cfg(all(feature = "landlock", target_os = "linux"))]
    fn build_ruleset(
        &self,
        policy: &SandboxPolicy,
    ) -> Result<landlock::RulesetCreated, SandboxError> {
        use landlock::{ABI, Access, AccessFs, CompatLevel, Compatible, Ruleset, RulesetAttr};

        // 使用最佳可用 ABI
        let abi = match self.abi_version {
            4.. => ABI::V4,
            3 => ABI::V3,
            2 => ABI::V2,
            1 => ABI::V1,
            _ => ABI::V1,
        };

        let ruleset = Ruleset::default()
            .set_compatibility(CompatLevel::HardRequirement)
            .handle_access(AccessFs::from_all(abi))
            .map_err(|error| {
                SandboxError::InvalidConfig(format!(
                    "Failed to configure Landlock handled access: {error:?}"
                ))
            })?
            .create()
            .map_err(|error| {
                SandboxError::InvalidConfig(format!("Failed to create Landlock ruleset: {error:?}"))
            })?;
        self.add_fs_rules(ruleset, policy, abi)
    }

    /// 添加文件系统访问规则。
    #[cfg(all(feature = "landlock", target_os = "linux"))]
    fn add_fs_rules(
        &self,
        mut ruleset: landlock::RulesetCreated,
        policy: &SandboxPolicy,
        abi: landlock::ABI,
    ) -> Result<landlock::RulesetCreated, SandboxError> {
        use landlock::{Access, AccessFs, PathBeneath, PathFd, RulesetCreatedAttr};

        let fs_policy = &policy.filesystem;

        match fs_policy.level {
            FsAccessLevel::Full => {
                return Err(SandboxError::InvalidConfig(
                    "Landlock backend cannot represent full filesystem access safely".to_string(),
                ));
            }
            FsAccessLevel::None => {
                // 拒绝所有文件系统访问 - 由空规则集处理
                return Ok(ruleset);
            }
            _ => {}
        }

        // 添加只读路径
        for root in &fs_policy.readable_roots {
            let path = PathBuf::from(root);
            if !path.exists() {
                return Err(SandboxError::InvalidConfig(format!(
                    "Landlock readable root does not exist: {root}"
                )));
            }
            let fd = PathFd::new(&path).map_err(|error| {
                SandboxError::InvalidConfig(format!(
                    "Failed to open Landlock readable root {root}: {error:?}"
                ))
            })?;
            ruleset = ruleset
                .add_rule(PathBeneath::new(fd, AccessFs::from_read(abi)))
                .map_err(|error| {
                    SandboxError::InvalidConfig(format!(
                        "Failed to add Landlock read rule for {root}: {error:?}"
                    ))
                })?;
        }

        // 添加读写路径
        for root in &fs_policy.writable_roots {
            let path = PathBuf::from(root);
            if !path.exists() {
                return Err(SandboxError::InvalidConfig(format!(
                    "Landlock writable root does not exist: {root}"
                )));
            }
            let fd = PathFd::new(&path).map_err(|error| {
                SandboxError::InvalidConfig(format!(
                    "Failed to open Landlock writable root {root}: {error:?}"
                ))
            })?;
            ruleset = ruleset
                .add_rule(PathBeneath::new(fd, AccessFs::from_all(abi)))
                .map_err(|error| {
                    SandboxError::InvalidConfig(format!(
                        "Failed to add Landlock write rule for {root}: {error:?}"
                    ))
                })?;
        }

        // 添加系统功能的特殊路径
        let system_paths = [
            "/usr",   // 系统二进制文件和库
            "/lib",   // 系统库
            "/lib64", // 64位库
            "/bin",   // 系统二进制文件
            "/etc",   // 配置文件（只读）
        ];

        for sys_path in system_paths {
            let path = PathBuf::from(sys_path);
            if path.exists() {
                let fd = PathFd::new(&path).map_err(|error| {
                    SandboxError::InvalidConfig(format!(
                        "Failed to open Landlock system root {sys_path}: {error:?}"
                    ))
                })?;
                ruleset = ruleset
                    .add_rule(PathBeneath::new(fd, AccessFs::from_read(abi)))
                    .map_err(|error| {
                        SandboxError::InvalidConfig(format!(
                            "Failed to add Landlock system rule for {sys_path}: {error:?}"
                        ))
                    })?;
            }
        }

        // Tools require a writable temporary directory and basic device I/O.
        // Limit device access to the individual devices rather than all /dev.
        for runtime_path in [
            "/tmp",
            "/dev/null",
            "/dev/zero",
            "/dev/random",
            "/dev/urandom",
        ] {
            let path = PathBuf::from(runtime_path);
            if !path.exists() {
                continue;
            }
            let access = if path.is_dir() {
                AccessFs::from_all(abi)
            } else {
                AccessFs::ReadFile | AccessFs::WriteFile
            };
            let fd = PathFd::new(&path).map_err(|error| {
                SandboxError::InvalidConfig(format!(
                    "Failed to open Landlock runtime path {runtime_path}: {error:?}"
                ))
            })?;
            ruleset = ruleset
                .add_rule(PathBeneath::new(fd, access))
                .map_err(|error| {
                    SandboxError::InvalidConfig(format!(
                        "Failed to add Landlock runtime rule for {runtime_path}: {error:?}"
                    ))
                })?;
        }

        // 以最小访问权限添加 /proc 和 /sys
        for proc_path in ["/proc/self", "/proc/self/fd"] {
            let path = PathBuf::from(proc_path);
            if path.exists() {
                let fd = PathFd::new(&path).map_err(|error| {
                    SandboxError::InvalidConfig(format!(
                        "Failed to open Landlock proc root {proc_path}: {error:?}"
                    ))
                })?;
                ruleset = ruleset
                    .add_rule(PathBeneath::new(fd, AccessFs::from_read(abi)))
                    .map_err(|error| {
                        SandboxError::InvalidConfig(format!(
                            "Failed to add Landlock proc rule for {proc_path}: {error:?}"
                        ))
                    })?;
            }
        }

        Ok(ruleset)
    }

    /// 执行带资源限制的操作（setrlimit）。
    ///
    /// 每次 setrlimit 调用的返回值都会被检查；非零返回值会产生错误，
    /// 以便调用方能够发现失败，而不是在没有预期限制的情况下静默运行。
    #[allow(dead_code)]
    fn apply_resource_limits(&self, policy: &SandboxPolicy) -> Result<(), SandboxError> {
        #[cfg(not(target_os = "linux"))]
        {
            let _ = policy;
        }
        #[cfg(target_os = "linux")]
        {
            use libc::{RLIMIT_AS, RLIMIT_CPU, RLIMIT_NOFILE, RLIMIT_NPROC, rlimit, setrlimit};

            // 设置限制并报告失败的辅助函数。
            let set_limit = |name: &str, resource: libc::c_int, limit: rlimit| {
                if unsafe { setrlimit(resource, &limit) } != 0 {
                    Err(SandboxError::ExecutionFailed(format!(
                        "Failed to set rlimit {}: {}",
                        name,
                        std::io::Error::last_os_error()
                    )))
                } else {
                    Ok(())
                }
            };

            // 内存限制（RLIMIT_AS = 最大总内存）
            if policy.max_memory_mb > 0 {
                let bytes = policy.max_memory_mb * 1024 * 1024;
                set_limit(
                    "RLIMIT_AS",
                    RLIMIT_AS,
                    rlimit {
                        rlim_cur: bytes,
                        rlim_max: bytes,
                    },
                )?;
            }

            // CPU 时间限制（RLIMIT_CPU = 最大 CPU 秒数）
            if policy.timeout_secs > 0 {
                set_limit(
                    "RLIMIT_CPU",
                    RLIMIT_CPU,
                    rlimit {
                        rlim_cur: policy.timeout_secs,
                        rlim_max: policy.timeout_secs + 1,
                    },
                )?;
            }

            // 最大打开文件数
            set_limit(
                "RLIMIT_NOFILE",
                RLIMIT_NOFILE,
                rlimit {
                    rlim_cur: 1024,
                    rlim_max: 4096,
                },
            )?;

            // 最大进程数
            set_limit(
                "RLIMIT_NPROC",
                RLIMIT_NPROC,
                rlimit {
                    rlim_cur: 256,
                    rlim_max: 512,
                },
            )?;
        }
        Ok(())
    }

    /// 检查执行是否超时。
    #[allow(dead_code)]
    fn check_timeout(start: Instant, timeout_secs: u64) -> bool {
        if timeout_secs == 0 {
            return false;
        }
        start.elapsed() > Duration::from_secs(timeout_secs)
    }
}

/// Landlock 功能特性标志。
#[derive(Debug, Clone)]
pub struct LandlockFeatures {
    pub abi_version: u32,
    pub filesystem: bool,
    pub network: bool,
    pub seccomp: bool,
    pub user_namespace: bool,
}

#[async_trait]
impl SandboxBackendImpl for LinuxLandlockBackend {
    fn is_available(&self) -> bool {
        cfg!(all(feature = "landlock", target_os = "linux")) && self.supported
    }

    fn supports_policy(&self, policy: &SandboxPolicy) -> bool {
        self.is_available()
            && policy.network.level != NetworkAccessLevel::Restricted
            && policy.filesystem.level != FsAccessLevel::Full
            // Landlock rules grant access; a narrower nested rule cannot revoke
            // write rights already granted by a writable workspace root.
            && !has_unenforceable_protected_writes(policy)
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
        if !self.supports_policy(policy) {
            return Err(SandboxError::InvalidConfig(
                "Landlock cannot enforce this policy (restricted network, full filesystem, unavailable backend, or protected subpaths beneath writable roots); refusing execution".to_string(),
            ));
        }
        #[cfg(all(feature = "landlock", target_os = "linux"))]
        {
            if self.supported {
                return self.execute_with_landlock(program, args, env, cwd, policy, start);
            }
        }
        let _ = (program, args, env, cwd, policy, start);
        Err(SandboxError::BackendNotAvailable(
            "Landlock support is unavailable; refusing unsandboxed fallback".to_string(),
        ))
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
        SandboxBackend::LinuxLandlock
    }
}

fn has_unenforceable_protected_writes(policy: &SandboxPolicy) -> bool {
    !policy.protected_write_paths().is_empty()
}

#[cfg(test)]
mod protected_write_policy_tests {
    use super::has_unenforceable_protected_writes;
    use crate::SandboxPolicy;

    #[test]
    fn landlock_rejects_workspace_write_carveouts_it_cannot_enforce() {
        let policy = SandboxPolicy::strict().with_writable_root("/workspace");
        assert!(has_unenforceable_protected_writes(&policy));

        let mut disabled = policy.clone();
        disabled.protect_workspace_metadata = false;
        assert!(!has_unenforceable_protected_writes(&disabled));

        let mut no_writable_root = policy;
        no_writable_root.filesystem.writable_roots.clear();
        assert!(!has_unenforceable_protected_writes(&no_writable_root));
    }
}

impl LinuxLandlockBackend {
    /// 执行应用 Landlock 限制的操作。
    #[cfg(all(feature = "landlock", target_os = "linux"))]
    fn execute_with_landlock(
        &self,
        program: &str,
        args: &[String],
        env: HashMap<String, String>,
        cwd: Option<PathBuf>,
        policy: &SandboxPolicy,
        start: Instant,
    ) -> SandboxOpResult<SandboxResult> {
        use landlock::RulesetStatus;
        use std::process::Stdio;

        // 构建并应用规则集
        let ruleset = self.build_ruleset(policy)?;

        // 为线程克隆数据
        let program = program.to_string();
        let args = args.to_vec();
        let cwd = cwd.clone();
        let timeout_secs = policy.timeout_secs;
        let resource_policy = policy.clone();
        let no_network = policy.network.level == NetworkAccessLevel::Disabled;
        let null_stdin = std::fs::File::open("/dev/null").map_err(|error| {
            SandboxError::ExecutionFailed(format!("Failed to open /dev/null: {error}"))
        })?;

        // 在单独的线程中执行以应用 Landlock
        let handle = std::thread::spawn(move || {
            // 应用 Landlock 规则集
            match ruleset.restrict_self() {
                Ok(status) => {
                    debug!("Landlock restriction applied: {:?}", status);
                    if status.ruleset != RulesetStatus::FullyEnforced || !status.no_new_privs {
                        return Err(SandboxError::BackendNotAvailable(format!(
                            "Landlock restrictions were not fully enforced: {status:?}"
                        )));
                    }

                    // 执行命令
                    let mut cmd = Command::new(&program);
                    cmd.args(&args)
                        .env_clear()
                        .stdin(Stdio::from(null_stdin))
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped());

                    if let Some(ref cwd) = cwd {
                        cmd.current_dir(cwd);
                    }

                    for (key, value) in &env {
                        cmd.env(key, value);
                    }

                    crate::io_util::configure_unix_resource_limits(&mut cmd, &resource_policy);

                    if no_network {
                        use std::os::unix::process::CommandExt;
                        unsafe {
                            cmd.pre_exec(|| {
                                crate::linux_seccomp::install_no_network_filter()
                                    .map_err(std::io::Error::other)
                            });
                        }
                    }

                    // 启动并等待超时
                    match cmd.spawn() {
                        Ok(mut child) => {
                            let stdout = child.stdout.take();
                            let stderr = child.stderr.take();
                            let stdout_reader = std::thread::spawn(move || {
                                stdout.map_or_else(
                                    || Ok(Vec::new()),
                                    |reader| {
                                        crate::io_util::capture_output(reader)
                                            .map(crate::io_util::CapturedOutput::into_bytes)
                                    },
                                )
                            });
                            let stderr_reader = std::thread::spawn(move || {
                                stderr.map_or_else(
                                    || Ok(Vec::new()),
                                    |reader| {
                                        crate::io_util::capture_output(reader)
                                            .map(crate::io_util::CapturedOutput::into_bytes)
                                    },
                                )
                            });

                            // 等待可选超时
                            let result = if timeout_secs > 0 {
                                let timeout = Duration::from_secs(timeout_secs);
                                let start = Instant::now();

                                loop {
                                    match child.try_wait() {
                                        Ok(Some(status)) => {
                                            break Ok(status);
                                        }
                                        Ok(None) => {
                                            if start.elapsed() > timeout {
                                                let _ = child.kill();
                                                let _ = child.wait();
                                                break Err(std::io::Error::new(
                                                    std::io::ErrorKind::TimedOut,
                                                    "Process timed out",
                                                ));
                                            }
                                            std::thread::sleep(Duration::from_millis(100));
                                        }
                                        Err(e) => break Err(e),
                                    }
                                }
                            } else {
                                child.wait()
                            };

                            match result {
                                Ok(status) => {
                                    let stdout_content = join_output_reader(stdout_reader)?;
                                    let stderr_content = join_output_reader(stderr_reader)?;

                                    Ok(SandboxResult {
                                        success: status.success(),
                                        exit_code: status.code().unwrap_or(-1),
                                        stdout: stdout_content,
                                        stderr: stderr_content,
                                        duration_ms: start.elapsed().as_millis() as u64,
                                        timed_out: false,
                                        oom_killed: false,
                                        resource_usage: crate::ResourceUsage::default(),
                                    })
                                }
                                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                                    let stdout_content = join_output_reader(stdout_reader)?;
                                    let stderr_content = join_output_reader(stderr_reader)?;
                                    Ok(SandboxResult {
                                        success: false,
                                        exit_code: -1,
                                        stdout: stdout_content,
                                        stderr: if stderr_content.is_empty() {
                                            "Process timed out".to_string()
                                        } else {
                                            stderr_content
                                        },
                                        duration_ms: start.elapsed().as_millis() as u64,
                                        timed_out: true,
                                        oom_killed: false,
                                        resource_usage: crate::ResourceUsage::default(),
                                    })
                                }
                                Err(e) => Err(SandboxError::ExecutionFailed(format!(
                                    "Failed to wait for process: {}",
                                    e
                                ))),
                            }
                        }
                        Err(e) => Err(SandboxError::ExecutionFailed(format!(
                            "Failed to spawn process: {}",
                            e
                        ))),
                    }
                }
                Err(e) => Err(SandboxError::ExecutionFailed(format!(
                    "Landlock restrict_self failed: {:?}",
                    e
                ))),
            }
        });

        // 等待线程完成
        handle
            .join()
            .map_err(|_| SandboxError::ExecutionFailed("Thread panicked".to_string()))?
    }
}

#[cfg(all(feature = "landlock", target_os = "linux"))]
fn join_output_reader(
    reader: std::thread::JoinHandle<Result<Vec<u8>, std::io::Error>>,
) -> Result<String, SandboxError> {
    let bytes = reader
        .join()
        .map_err(|_| SandboxError::ExecutionFailed("output reader panicked".to_string()))?
        .map_err(|error| {
            SandboxError::ExecutionFailed(format!("failed to read sandbox output: {error}"))
        })?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

impl Default for LinuxLandlockBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_landlock_backend_creation() {
        let backend = LinuxLandlockBackend::new();
        let features = backend.features();
        println!("Landlock features: {:?}", features);
    }

    #[test]
    fn test_kernel_to_abi_version() {
        assert_eq!(LinuxLandlockBackend::kernel_to_abi_version(5, 13), 1);
        assert_eq!(LinuxLandlockBackend::kernel_to_abi_version(5, 19), 2);
        assert_eq!(LinuxLandlockBackend::kernel_to_abi_version(6, 2), 3);
        assert_eq!(LinuxLandlockBackend::kernel_to_abi_version(6, 6), 4);
        assert_eq!(LinuxLandlockBackend::kernel_to_abi_version(6, 10), 4);
        assert_eq!(LinuxLandlockBackend::kernel_to_abi_version(5, 10), 0);
    }

    #[test]
    fn test_feature_detection() {
        let backend = LinuxLandlockBackend::new();
        let features = backend.features();

        // 在非 Linux 系统上，这些值都应为 false/0
        #[cfg(not(target_os = "linux"))]
        {
            assert!(!features.filesystem);
            assert_eq!(features.abi_version, 0);
        }
    }
}
