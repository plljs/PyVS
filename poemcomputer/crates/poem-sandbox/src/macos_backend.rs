//! macOS Seatbelt sandbox backend.
//!
//! 受 Codex `seatbelt.rs` 启发，为 PoemAI 统一接口重新设计。
//! 使用 SeatbeltProfileBuilder 生成清晰的配置文件。

use crate::common::*;
use crate::error::SandboxOpResult;
use crate::seatbelt_profile::SeatbeltProfileBuilder;
use async_trait::async_trait;
use std::collections::HashMap;
use std::path::PathBuf;

/// macOS Seatbelt 沙箱后端。
///
/// 使用 macOS `sandbox-exec` 和 Seatbelt 配置文件。
pub struct MacosSeatbeltBackend;

impl MacosSeatbeltBackend {
    pub fn new() -> Self {
        Self
    }

    /// 检查 sandbox-exec 是否可用。
    pub fn is_seatbelt_available() -> bool {
        std::path::Path::new("/usr/bin/sandbox-exec").exists()
    }

    /// 使用 SeatbeltProfileBuilder 从 SandboxPolicy 生成 Seatbelt 配置文件。
    fn generate_profile(&self, policy: &SandboxPolicy) -> String {
        // 使用 SeatbeltProfileBuilder 进行更清晰的配置文件生成
        let mut builder = SeatbeltProfileBuilder::new();

        // 添加读取路径
        for root in &policy.filesystem.readable_roots {
            builder = builder.allow_read(PathBuf::from(root));
        }

        // 添加写入路径
        for root in &policy.filesystem.writable_roots {
            builder = builder.allow_write(PathBuf::from(root));
        }

        // 写入保护（.git/hooks、.poem 等）在写入允许之后追加 deny 规则
        for path in policy.protected_write_paths() {
            builder = builder.deny_write(path);
        }

        // 配置网络访问
        builder = builder.with_network(policy.network.level == NetworkAccessLevel::Full);

        // 允许基本执行
        builder = builder
            .allow_exec(PathBuf::from("/bin/*"))
            .allow_exec(PathBuf::from("/usr/bin/*"));

        builder.build()
    }
}

#[async_trait]
impl SandboxBackendImpl for MacosSeatbeltBackend {
    fn is_available(&self) -> bool {
        Self::is_seatbelt_available()
    }

    fn supports_policy(&self, policy: &SandboxPolicy) -> bool {
        self.is_available() && policy.network.level != NetworkAccessLevel::Restricted
    }

    async fn execute(
        &self,
        program: &str,
        args: &[String],
        env: HashMap<String, String>,
        cwd: Option<std::path::PathBuf>,
        policy: &SandboxPolicy,
    ) -> SandboxOpResult<SandboxResult> {
        let start = std::time::Instant::now();

        let profile = self.generate_profile(policy);
        let mut command = std::process::Command::new("/usr/bin/sandbox-exec");
        command
            .arg("-p")
            .arg(&profile)
            .arg(program)
            .args(args)
            .env_clear();
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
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
        let mut transformed = vec!["-p".to_string(), self.generate_profile(policy)];
        transformed.push(program.to_string());
        transformed.extend(args.iter().cloned());
        Ok(("/usr/bin/sandbox-exec".to_string(), transformed))
    }

    fn backend_type(&self) -> SandboxBackend {
        SandboxBackend::MacosSeatbelt
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_profile_generation() {
        let sb = MacosSeatbeltBackend::new();
        let policy = SandboxPolicy::strict().with_readable_root("/usr");
        let profile = sb.generate_profile(&policy);
        assert!(profile.contains("(deny default)"));
    }

    #[tokio::test]
    async fn seatbelt_denies_write_outside_workspace() {
        use std::collections::HashMap;

        assert!(MacosSeatbeltBackend::is_seatbelt_available());
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let escaped = outside.path().join("escaped.txt");
        let mut policy = SandboxPolicy::strict();
        policy.filesystem.level = FsAccessLevel::ReadWrite;
        policy.filesystem.readable_roots = vec![
            "/bin".to_string(),
            "/usr".to_string(),
            "/System".to_string(),
            "/Library".to_string(),
            "/private".to_string(),
        ];
        policy.filesystem.writable_roots = vec![workspace.path().to_string_lossy().into_owned()];

        let result = MacosSeatbeltBackend::new()
            .execute(
                "/bin/sh",
                &[
                    "-c".to_string(),
                    format!("printf escaped > '{}'", escaped.display()),
                ],
                HashMap::new(),
                Some(workspace.path().to_path_buf()),
                &policy,
            )
            .await
            .unwrap();
        assert!(
            !result.success,
            "Seatbelt allowed workspace escape: {result:?}"
        );
        assert!(!escaped.exists());
    }
}
