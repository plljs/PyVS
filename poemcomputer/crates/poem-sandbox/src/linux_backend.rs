//! Linux Landlock 沙箱后端。
//!
//! 受 Codex `landlock.rs` 启发，为 PoemAI 统一接口重新设计。
//! 还包含 bwrap（bubblewrap）后端以提供更强隔离。

use crate::bwrap_profile::BwrapProfileBuilder;
use crate::common::*;
use crate::error::SandboxOpResult;
use async_trait::async_trait;
use std::collections::HashMap;

/// Linux bubblewrap (bwrap) 沙箱后端。
///
/// 在可用时使用 bwrap 提供更强的隔离。后端选择
/// 镜像 Codex `linux-sandbox/src/launcher.rs` 的三态模式：system → bundled →
/// unavailable，保证在无系统 bwrap 的最小化容器/镜像中仍可用。
pub struct LinuxBubblewrapBackend {
    /// 已解析的 bwrap 可执行文件路径；None 表示 bwrap 不可用。
    bwrap_path: Option<String>,
    /// 当前生效的 launcher 来源，用于诊断。
    launcher_source: BwrapLauncherSource,
}

/// bwrap 启动器来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BwrapLauncherSource {
    /// 系统 PATH 中找到的 bwrap（/usr/bin/bwrap 等）。
    System,
    /// 可执行文件旁打包的 bwrap 二进制资源。
    Bundled,
    /// 不可用。
    Unavailable,
}

impl std::fmt::Display for BwrapLauncherSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::System => write!(f, "system"),
            Self::Bundled => write!(f, "bundled"),
            Self::Unavailable => write!(f, "unavailable"),
        }
    }
}

impl LinuxBubblewrapBackend {
    pub fn new() -> Self {
        let (bwrap_path, launcher_source) = Self::resolve_launcher();
        Self {
            bwrap_path,
            launcher_source,
        }
    }

    /// 解析 bwrap 启动器：系统 PATH → 打包二进制 → 不可用。
    ///
    /// 对齐 Codex `launcher.rs:36-49` 的 `BubblewrapLauncher` 三态回退。
    fn resolve_launcher() -> (Option<String>, BwrapLauncherSource) {
        if let Some(path) = Self::find_system_bwrap() {
            return (Some(path), BwrapLauncherSource::System);
        }
        if let Some(path) = Self::find_bundled_bwrap() {
            return (Some(path), BwrapLauncherSource::Bundled);
        }
        (None, BwrapLauncherSource::Unavailable)
    }

    /// 在系统固定路径与 PATH 中查找 bwrap。
    fn find_system_bwrap() -> Option<String> {
        // 固定常见路径（与 Codex `find_system_bwrap_in_path` 思路一致）
        for path in &["/usr/bin/bwrap", "/usr/local/bin/bwrap", "/opt/bin/bwrap"] {
            if is_executable_file(std::path::Path::new(path)) {
                return Some(path.to_string());
            }
        }
        // 退回 PATH 查找
        if let Some(path) = which_bwrap() {
            return Some(path);
        }
        None
    }

    /// 查找可执行文件旁打包的 bwrap 二进制资源。
    ///
    /// 候选位置（与 PoemAI 安装布局对齐）：
    /// - `<exe_dir>/bwrap`
    /// - `<exe_dir>/../share/poem/bwrap`
    /// - `<exe_dir>/../lib/poem/bwrap`
    ///
    /// 找到后校验可执行权限，但不做 SHA256 摘要（PoemAI 暂未嵌入二进制指纹；
    /// 若未来打包 bwrap，可在此处接入摘要校验）。
    fn find_bundled_bwrap() -> Option<String> {
        let exe = std::env::current_exe().ok()?;
        let exe_dir = exe.parent()?;
        let candidates = [
            exe_dir.join("bwrap"),
            exe_dir.join("..").join("share").join("poem").join("bwrap"),
            exe_dir.join("..").join("lib").join("poem").join("bwrap"),
        ];
        for candidate in candidates {
            let canonical = candidate.canonicalize().ok()?;
            if is_executable_file(&canonical) {
                return Some(canonical.to_string_lossy().into_owned());
            }
        }
        None
    }

    pub fn is_bwrap_available(&self) -> bool {
        self.bwrap_path.is_some()
    }

    /// 当前 launcher 来源（诊断用）。
    pub fn launcher_source(&self) -> BwrapLauncherSource {
        self.launcher_source
    }
}

impl Default for LinuxBubblewrapBackend {
    fn default() -> Self {
        Self::new()
    }
}

/// 判断路径是否为可执行文件。
fn is_executable_file(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let metadata = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(_) => return false,
    };
    if !metadata.is_file() {
        return false;
    }
    metadata.permissions().mode() & 0o111 != 0
}

/// 在 PATH 环境变量中查找 bwrap（不依赖外部 which 命令）。
fn which_bwrap() -> Option<String> {
    let path_env = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_env) {
        let candidate = dir.join("bwrap");
        if is_executable_file(&candidate) {
            return Some(candidate.to_string_lossy().into_owned());
        }
    }
    None
}

#[async_trait]
impl SandboxBackendImpl for LinuxBubblewrapBackend {
    fn is_available(&self) -> bool {
        self.bwrap_path.is_some()
    }

    fn supports_policy(&self, policy: &SandboxPolicy) -> bool {
        self.is_available()
            && policy.network.level != NetworkAccessLevel::Restricted
            && policy.filesystem.level != FsAccessLevel::Full
    }

    async fn execute(
        &self,
        program: &str,
        args: &[String],
        env: HashMap<String, String>,
        cwd: Option<std::path::PathBuf>,
        policy: &SandboxPolicy,
    ) -> SandboxOpResult<SandboxResult> {
        let bwrap = match &self.bwrap_path {
            Some(p) => p,
            None => {
                return Ok(SandboxResult::denied());
            }
        };

        let start = std::time::Instant::now();

        // 使用 BwrapProfileBuilder 进行更清晰的参数构造
        let mut builder = BwrapProfileBuilder::new()
            .with_unshare_all(true)
            .with_die_with_parent(true);

        // 添加只读绑定
        for root in &policy.filesystem.readable_roots {
            builder = builder.bind_ro(root, root);
        }

        // 添加读写绑定
        for root in &policy.filesystem.writable_roots {
            builder = builder.bind_rw(root, root);
        }

        // 读写绑定之上的只读保护（.git/hooks、.poem 等）
        for path in policy.protected_write_paths() {
            builder = builder.protect_ro(path);
        }

        // 网络访问
        if policy.network.level == NetworkAccessLevel::Full {
            builder = builder.with_share_net(true);
        }
        if let Some(cwd) = cwd {
            builder = builder.custom_arg("--chdir").custom_arg(
                cwd.to_str()
                    .ok_or_else(|| {
                        crate::error::SandboxError::InvalidConfig(
                            "sandbox cwd is not valid UTF-8".to_string(),
                        )
                    })?
                    .to_string(),
            );
        }

        // 使用可执行文件构建命令
        let bwrap_args = builder.build_command(
            program,
            &args.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
        );

        let mut command = std::process::Command::new(bwrap);
        command.args(&bwrap_args).env_clear();
        for (name, value) in env {
            command.env(name, value);
        }
        crate::io_util::configure_unix_resource_limits(&mut command, policy);
        let output = crate::io_util::output_with_timeout(
            &mut command,
            Some(std::time::Duration::from_secs(policy.timeout_secs.max(1))),
        )?;

        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();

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

    fn transform_command(
        &self,
        program: &str,
        args: &[String],
        policy: &SandboxPolicy,
    ) -> SandboxOpResult<(String, Vec<String>)> {
        let bwrap = self
            .bwrap_path
            .clone()
            .unwrap_or_else(|| "bwrap".to_string());

        // 使用 BwrapProfileBuilder 进行一致的参数构造
        let mut builder = BwrapProfileBuilder::new()
            .with_unshare_all(true)
            .with_die_with_parent(true);

        for root in &policy.filesystem.readable_roots {
            builder = builder.bind_ro(root, root);
        }
        for root in &policy.filesystem.writable_roots {
            builder = builder.bind_rw(root, root);
        }
        for path in policy.protected_write_paths() {
            builder = builder.protect_ro(path);
        }

        let full_args = builder.build_command(
            program,
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
        );

        Ok((bwrap, full_args))
    }

    fn backend_type(&self) -> SandboxBackend {
        SandboxBackend::LinuxBubblewrap
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_landlock_available() {
        let sb = crate::landlock_backend::LinuxLandlockBackend::new();
        let _ = sb.is_available();
    }
}
