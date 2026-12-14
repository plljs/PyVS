//! Long-lived stdio processes with a zero-network AppContainer and workspace ACLs.
use crate::windows_app_container::AppContainerProfile;
use crate::{
    FsAccessLevel, FsPolicy, NetworkAccessLevel, SandboxCancellationToken, SandboxPolicy,
    WindowsLaunchRequest,
};
use std::{fs::File, io, os::windows::process::ExitStatusExt, process::ExitStatus, sync::mpsc};

pub struct WindowsWorkspaceProcess {
    pub stdin: Option<File>,
    pub stdout: Option<File>,
    pub stderr: Option<File>,
    cancellation: SandboxCancellationToken,
    finished: mpsc::Receiver<Result<u32, String>>,
    status: Option<ExitStatus>,
}

impl WindowsWorkspaceProcess {
    /// Empty root lists authorize cwd at the requested restricted access level.
    /// Once roots are supplied, cwd must belong to one of those explicit roots.
    /// Network access and workspace metadata writes are always disabled.
    /// Inherited environment variables are limited to the sandbox allowlist;
    /// explicit request values take precedence, including profile paths.
    pub fn spawn(request: WindowsLaunchRequest, mut filesystem: FsPolicy) -> Result<Self, String> {
        // Win32 profile/launch handles remain on their owning thread. Only pipes
        // and completion messages cross into the async transport.
        let WindowsLaunchRequest {
            program,
            args,
            cwd,
            env,
            inherit_environment,
            pipe_stdin,
            active_process_limit,
            max_job_memory_bytes,
            cpu_time_limit_ms,
            ..
        } = request;
        let workspace = cwd.ok_or("Workspace stdio process requires an explicit cwd")?;
        if !matches!(
            filesystem.level,
            FsAccessLevel::ReadOnly | FsAccessLevel::ReadWrite
        ) {
            return Err(
                "Workspace stdio process requires ReadOnly or ReadWrite filesystem access".into(),
            );
        }
        if filesystem.readable_roots.is_empty() && filesystem.writable_roots.is_empty() {
            let root = workspace.to_string_lossy().into_owned();
            filesystem.readable_roots.push(root.clone());
            if filesystem.level == FsAccessLevel::ReadWrite {
                filesystem.writable_roots.push(root);
            }
        }
        let workspace_access =
            crate::windows_backend::workspace_access_level(&workspace, &filesystem)
                .map_err(|e| e.to_string())?;
        let mut policy = SandboxPolicy::moderate();
        policy.filesystem = filesystem;
        policy.network.level = NetworkAccessLevel::Disabled;
        let inherited = if inherit_environment {
            std::env::vars_os().collect::<Vec<_>>()
        } else {
            // Preserve the profile metadata needed by existing workers, but
            // merge before explicit values so callers can choose private paths.
            ["USERPROFILE", "LOCALAPPDATA", "APPDATA"]
                .into_iter()
                .filter_map(|name| std::env::var_os(name).map(|value| (name.into(), value)))
                .collect()
        };
        let env = crate::windows_environment::filter_sandbox_environment(inherited, &env);
        let cancellation = SandboxCancellationToken::new();
        let stop = cancellation.clone();
        let (started_tx, started_rx) = mpsc::sync_channel(1);
        let (finished_tx, finished) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("poem-workspace-process".into())
            .spawn(move || {
                let run = || -> Result<u32, String> {
                    let mut launch = WindowsLaunchRequest::new(program)
                        .with_args(args)
                        .with_env(env)
                        .with_cwd(&workspace)
                        .with_inherit_environment(false)
                        .with_stdin_pipe(pipe_stdin);
                    launch.program = crate::windows_launcher::resolve_launch_executable(&launch)?;
                    let profile = AppContainerProfile::for_workspace(&workspace)
                        .map_err(|e| e.to_string())?;
                    profile
                        .grant_workspace_access(&workspace, workspace_access)
                        .map_err(|e| e.to_string())?;
                    for root in &policy.filesystem.readable_roots {
                        let path = std::path::Path::new(root);
                        if path != workspace {
                            // Best-effort: system roots (e.g. C:\Windows) cannot be re-ACLed.
                            if let Err(e) =
                                profile.grant_workspace_access(path, FsAccessLevel::ReadOnly)
                            {
                                tracing::warn!(path = %path.display(), error = %e, "skipping read root ACL grant");
                            }
                        }
                    }
                    if policy.filesystem.level == FsAccessLevel::ReadWrite {
                        for root in &policy.filesystem.writable_roots {
                            let path = std::path::Path::new(root);
                            if path != workspace {
                                profile.grant_workspace_access(path, FsAccessLevel::ReadWrite)
                                    .map_err(|e| e.to_string())?;
                            }
                        }
                    }
                    profile
                        .protect_runtime_configuration(&workspace)
                        .map_err(|e| e.to_string())?;
                    profile.protect_metadata(&policy).map_err(|e| e.to_string())?;
                    profile.authorize_executable(&launch.program).map_err(|e| e.to_string())?;
                    launch = launch
                        .with_security_capabilities(Some(profile.security_capabilities()))
                        .with_primary_token(profile.restricted_token())
                        .with_desktop(profile.desktop_name());
                    launch.active_process_limit = active_process_limit;
                    launch.max_job_memory_bytes = max_job_memory_bytes;
                    launch.cpu_time_limit_ms = cpu_time_limit_ms;
                    let mut process = crate::launch_windows_process(launch)?;
                    started_tx
                        .send(Ok((
                            process.take_stdin(),
                            process.take_stdout(),
                            process.take_stderr(),
                        )))
                        .map_err(|_| "Workspace process caller closed during launch")?;
                    loop {
                        if stop.is_cancelled() {
                            process.terminate(1);
                        }
                        if process.wait(20)? {
                            return process.exit_code();
                        }
                    }
                };
                let outcome = run();
                if let Err(error) = &outcome {
                    let _ = started_tx.send(Err(error.clone()));
                }
                let _ = finished_tx.send(outcome);
            })
            .map_err(|e| e.to_string())?;
        let (stdin, stdout, stderr) = started_rx.recv().map_err(|e| e.to_string())??;
        Ok(Self {
            stdin,
            stdout,
            stderr,
            cancellation,
            finished,
            status: None,
        })
    }

    pub fn start_kill(&mut self) -> io::Result<()> {
        self.cancellation.cancel();
        Ok(())
    }

    pub fn kill(&mut self) -> io::Result<()> {
        self.start_kill()
    }

    pub fn wait_timeout(&mut self, timeout: std::time::Duration) -> io::Result<Option<ExitStatus>> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if let Some(status) = self.try_wait()? {
                return Ok(Some(status));
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(remaining.min(std::time::Duration::from_millis(20)));
        }
    }

    pub fn wait_blocking(&mut self) -> io::Result<ExitStatus> {
        if let Some(status) = self.status {
            return Ok(status);
        }
        let code = self
            .finished
            .recv()
            .map_err(io::Error::other)?
            .map_err(io::Error::other)?;
        let status = ExitStatus::from_raw(code);
        self.status = Some(status);
        Ok(status)
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if let Some(status) = self.status {
            return Ok(Some(status));
        }
        match self.finished.try_recv() {
            Ok(result) => {
                let status = ExitStatus::from_raw(result.map_err(io::Error::other)?);
                self.status = Some(status);
                Ok(Some(status))
            }
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(error) => Err(io::Error::other(error)),
        }
    }

    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        loop {
            if let Some(status) = self.try_wait()? {
                return Ok(status);
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
}

impl Drop for WindowsWorkspaceProcess {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn read_only_workspace_process_reads_without_granting_writes() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::write(workspace.path().join("data.txt"), "hello").unwrap();
        let mut child = WindowsWorkspaceProcess::spawn(
            WindowsLaunchRequest::new("cmd.exe")
                .with_args([
                    "/D",
                    "/C",
                    "type data.txt & echo changed>data.txt 2>nul & echo done",
                ])
                .with_cwd(workspace.path()),
            FsPolicy {
                level: FsAccessLevel::ReadOnly,
                readable_roots: vec![workspace.path().to_string_lossy().into_owned()],
                writable_roots: vec![
                    workspace
                        .path()
                        .join("data.txt")
                        .to_string_lossy()
                        .into_owned(),
                ],
            },
        )
        .unwrap();
        let mut output = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        assert!(child.wait_blocking().unwrap().success());
        assert!(output.starts_with("hello"), "{output}");
        assert!(output.contains("done"), "{output}");
        assert_eq!(
            std::fs::read_to_string(workspace.path().join("data.txt")).unwrap(),
            "hello"
        );
    }
}
