//! WSL commands are argument vectors, never interpolated host-shell scripts.
use crate::{ShellError, ShellKind, ShellRequest};
use poem_sandbox::{FsAccessLevel, NetworkAccessLevel, SandboxPolicy};
use std::path::{Path, PathBuf};
fn invalid(reason: impl Into<String>) -> ShellError {
    ShellError::InvalidInput {
        reason: reason.into(),
    }
}
pub fn selected(request: &ShellRequest) -> bool {
    setting(request, "POEM_EXEC_ENVIRONMENT") == Some("wsl")
}
fn setting<'a>(request: &'a ShellRequest, key: &str) -> Option<&'a str> {
    request
        .env
        .iter()
        .rev()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}
fn prefix(request: &ShellRequest) -> Vec<String> {
    setting(request, "POEM_WSL_DISTRO")
        .filter(|s| !s.is_empty())
        .map(|s| vec!["--distribution".into(), s.into()])
        .unwrap_or_default()
}
fn launcher() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
        .join("System32/wsl.exe")
}
pub fn mapped_path(request: &ShellRequest, path: &Path) -> Result<String, ShellError> {
    let text = path.to_string_lossy();
    if text.starts_with('/') {
        return Ok(text.into_owned());
    }
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let mut command = std::process::Command::new(launcher());
    command
        .args(prefix(request))
        .args(["--exec", "wslpath", "-a", "-u", text]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = command
        .output()
        .map_err(|e| invalid(format!("WSL path mapping failed: {e}")))?;
    if !output.status.success() {
        return Err(invalid(format!(
            "WSL path mapping failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    let mapped = String::from_utf8(output.stdout)
        .map_err(|_| invalid("invalid WSL path encoding"))?
        .trim()
        .to_owned();
    if !mapped.starts_with('/') || mapped.contains(['\n', '\r', '\0']) {
        return Err(invalid("invalid WSL mapped path"));
    }
    Ok(mapped)
}
pub fn command(
    request: &ShellRequest,
    cwd: &Path,
    sandbox: Option<&SandboxPolicy>,
    approved: &[PathBuf],
) -> Result<(PathBuf, Vec<String>), ShellError> {
    if !cfg!(windows) {
        return Err(invalid("WSL requires Windows"));
    }
    if !matches!(request.shell, ShellKind::Bash | ShellKind::System) {
        return Err(invalid("WSL execution requires Bash; select the Bash tool"));
    }
    let cwd_linux = mapped_path(request, cwd)?;
    let shell = setting(request, "POEM_WSL_SHELL")
        .filter(|s| !s.is_empty())
        .unwrap_or("/bin/bash");
    if !shell.starts_with('/') || shell.contains(['\n', '\r', '\0']) {
        return Err(invalid("invalid WSL shell path"));
    }
    let mut args = prefix(request);
    args.extend(["--cd".into(), cwd_linux.clone(), "--exec".into()]);
    if let Some(policy) = sandbox {
        if policy.network.level == NetworkAccessLevel::Restricted
            && !policy.network.allowed_hosts.is_empty()
            || !policy.network.denied_hosts.is_empty()
            || policy.network.proxy.is_some()
        {
            return Err(ShellError::SandboxUnavailable { reason:"WSL domain/proxy restrictions require a Linux network proxy; refusing an unenforced policy".into() });
        }
        args.extend([
            "/usr/bin/bwrap".into(),
            "--unshare-all".into(),
            "--die-with-parent".into(),
            "--new-session".into(),
            "--cap-drop".into(),
            "ALL".into(),
        ]);
        if policy.network.level == NetworkAccessLevel::Full {
            args.push("--share-net".into());
        }
        if policy.filesystem.level == FsAccessLevel::Full {
            args.extend(["--bind".into(), "/".into(), "/".into()]);
        } else {
            for path in [
                "/usr",
                "/bin",
                "/sbin",
                "/lib",
                "/lib64",
                "/etc/ld.so.cache",
                "/etc/alternatives",
                "/etc/ssl/certs",
                "/etc/resolv.conf",
            ] {
                args.extend(["--ro-bind-try".into(), path.into(), path.into()]);
            }
            args.extend([
                "--proc".into(),
                "/proc".into(),
                "--dev".into(),
                "/dev".into(),
                "--tmpfs".into(),
                "/tmp".into(),
            ]);
            for root in &policy.filesystem.readable_roots {
                let root = if root == "." {
                    cwd.to_path_buf()
                } else {
                    PathBuf::from(root)
                };
                let path = mapped_path(request, &root)?;
                args.extend(["--ro-bind".into(), path.clone(), path]);
            }
            if policy.filesystem.level == FsAccessLevel::ReadWrite {
                for root in policy
                    .filesystem
                    .writable_roots
                    .iter()
                    .map(PathBuf::from)
                    .chain(approved.iter().cloned())
                {
                    let root = if root == Path::new(".") {
                        cwd.to_path_buf()
                    } else {
                        root
                    };
                    let path = mapped_path(request, &root)?;
                    args.extend(["--bind".into(), path.clone(), path]);
                }
            }
        }
        if policy.filesystem.level == FsAccessLevel::ReadWrite {
            for root in policy
                .filesystem
                .writable_roots
                .iter()
                .map(PathBuf::from)
                .chain(approved.iter().cloned())
            {
                let root = if root == Path::new(".") {
                    cwd.to_path_buf()
                } else {
                    root
                };
                if !root.is_dir() {
                    continue;
                }
                for name in [".poem", ".poemai"] {
                    let directory = root.join(name);
                    std::fs::create_dir_all(&directory).map_err(|error| {
                        invalid(format!("cannot protect WSL configuration: {error}"))
                    })?;
                    let actual = std::fs::canonicalize(&directory)
                        .map_err(|error| invalid(error.to_string()))?;
                    let canonical_root =
                        std::fs::canonicalize(&root).map_err(|error| invalid(error.to_string()))?;
                    if !actual.starts_with(canonical_root) {
                        return Err(invalid("WSL configuration directory escapes writable root"));
                    }
                    let path = mapped_path(request, &actual)?;
                    args.extend(["--ro-bind".into(), path.clone(), path]);
                }
            }
        }
        args.extend([
            "--chdir".into(),
            cwd_linux,
            "--".into(),
            "/usr/bin/prlimit".into(),
        ]);
        if policy.max_memory_mb > 0 {
            args.push(format!(
                "--as={}",
                u64::from(policy.max_memory_mb) * 1024 * 1024
            ));
        }
        if policy.max_processes > 0 {
            args.push(format!("--nproc={}", policy.max_processes));
        }
        if policy.max_open_files > 0 {
            args.push(format!("--nofile={}", policy.max_open_files));
        }
        args.push("--".into());
    }
    // Guest-side timeout also bounds execution if the host launcher disconnects.
    args.extend([
        "/usr/bin/timeout".into(),
        "--signal=TERM".into(),
        "--kill-after=2s".into(),
        format!("{}s", request.timeout.as_secs().max(1)),
        shell.into(),
        "-lc".into(),
    ]);
    Ok((launcher(), args))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn real_wsl_execution_and_sandbox_boundary() {
        if std::env::var("POEM_TEST_WSL").as_deref() != Ok("1") {
            return;
        }
        let cwd = std::env::current_dir().unwrap();
        let mut request = ShellRequest::new(ShellKind::Bash, "printf WSL_REAL_OK", cwd.clone());
        request
            .env
            .push(("POEM_EXEC_ENVIRONMENT".into(), "wsl".into()));
        request
            .env
            .push(("POEM_WSL_DISTRO".into(), "Ubuntu".into()));
        let (program, mut args) = command(&request, &cwd, None, &[]).unwrap();
        args.push(request.command.clone());
        let output = std::process::Command::new(program)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "WSL_REAL_OK");
        let mut policy = SandboxPolicy::strict();
        policy.filesystem.level = FsAccessLevel::ReadOnly;
        policy
            .filesystem
            .readable_roots
            .push(cwd.to_string_lossy().into_owned());
        let (program, mut args) = command(&request, &cwd, Some(&policy), &[]).unwrap();
        args.push("test ! -e /mnt/c/Users && printf WSL_ISOLATED_OK".into());
        let output = std::process::Command::new(program)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "WSL_ISOLATED_OK");
        policy.filesystem.level = FsAccessLevel::ReadWrite;
        policy
            .filesystem
            .writable_roots
            .push(cwd.to_string_lossy().into_owned());
        let (program, mut args) = command(&request, &cwd, Some(&policy), &[]).unwrap();
        args.push("if printf unsafe > .poem/poem-wsl-protection-test.json; then exit 91; else printf WSL_CONFIG_PROTECTED; fi".into());
        let output = std::process::Command::new(program)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "WSL_CONFIG_PROTECTED"
        );
    }
}
