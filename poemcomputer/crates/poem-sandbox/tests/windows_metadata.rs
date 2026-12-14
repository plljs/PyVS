#![cfg(windows)]
#[allow(unexpected_cfgs)]
#[path = "../../../vendor/getrandom/tests/common/mod.rs"]
mod rng_upstream;

use getrandom::getrandom as getrandom_impl;
use poem_sandbox::windows_backend::WindowsJobObjectBackend;
use poem_sandbox::windows_stdio_sandbox::WindowsWorkspaceProcess;
use poem_sandbox::{
    FsAccessLevel, NetworkAccessLevel, SandboxBackendImpl, SandboxError, SandboxPolicy,
    WindowsLaunchRequest,
};
use std::{collections::HashMap, io::Read, path::Path};

fn stdio_output(request: WindowsLaunchRequest, filesystem: poem_sandbox::FsPolicy) -> String {
    let mut child = WindowsWorkspaceProcess::spawn(request, filesystem).unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let mut stderr = stderr;
        let mut output = Vec::new();
        stderr.read_to_end(&mut output).unwrap();
        String::from_utf8_lossy(&output).into_owned()
    });
    let status = child
        .wait_timeout(std::time::Duration::from_secs(8))
        .unwrap();
    if status.is_none() {
        child.kill().unwrap();
        child.wait_blocking().unwrap();
    }
    let mut output = Vec::new();
    stdout.read_to_end(&mut output).unwrap();
    let output = String::from_utf8_lossy(&output).into_owned();
    let errors = errors.join().unwrap();
    assert!(
        status.is_some_and(|status| status.success()),
        "{status:?}: {output}\n{errors}"
    );
    output
}

#[tokio::test]
async fn sandbox_output_capture_bounds_and_drains_both_streams() {
    const LIMIT: usize = 1_048_576;
    let notice = format!("\n[poem-sandbox: output truncated after {LIMIT} bytes]\n");
    for entry in ["direct", "controlled", "manager"] {
        let root = tempfile::tempdir().unwrap();
        let executable = std::env::current_exe().unwrap();
        let args = [
            "--exact",
            "sandbox_output_child_probe",
            "--nocapture",
            "--test-threads=1",
        ]
        .map(str::to_owned);
        let env = HashMap::from([("POEM_OUTPUT_PROBE".into(), "finite".into())]);
        let mut policy = policy(root.path());
        policy.allowed_env.push("POEM_OUTPUT_PROBE".into());
        let backend = WindowsJobObjectBackend::new();
        let result = match entry {
            "direct" => {
                backend
                    .execute(
                        executable.to_str().unwrap(),
                        &args,
                        env,
                        Some(root.path().into()),
                        &policy,
                    )
                    .await
            }
            "controlled" => {
                backend
                    .execute_controlled(
                        executable.to_str().unwrap(),
                        &args,
                        env,
                        Some(root.path().into()),
                        &policy,
                        Default::default(),
                    )
                    .await
            }
            _ => {
                poem_sandbox::SandboxManager::new()
                    .execute_with_context(
                        executable.to_str().unwrap(),
                        &args,
                        env,
                        Some(root.path().into()),
                        &policy,
                    )
                    .await
            }
        }
        .unwrap();
        assert!(result.success, "{entry}: exit={}", result.exit_code);
        assert!(!result.timed_out);
        assert_eq!(
            std::fs::read(root.path().join("output-completed.txt")).unwrap(),
            b"done"
        );
        for (name, output, byte) in [
            ("stdout", &result.stdout, b'A'),
            ("stderr", &result.stderr, b'B'),
        ] {
            assert_eq!(
                output.len(),
                LIMIT + notice.len(),
                "{entry}: {name} retained too much output"
            );
            assert!(
                output.ends_with(&notice),
                "{entry}: {name} must report truncation"
            );
            assert!(
                output
                    .as_bytes()
                    .windows(8192)
                    .any(|chunk| chunk.iter().all(|value| *value == byte))
            );
        }
    }
}

#[test]
fn sandbox_output_child_probe() {
    let Ok(mode) = std::env::var("POEM_OUTPUT_PROBE") else {
        return;
    };
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    for _ in 0..384 {
        stdout.write_all(&[b'A'; 8192]).unwrap();
        stderr.write_all(&[b'B'; 8192]).unwrap();
    }
    stdout.flush().unwrap();
    stderr.flush().unwrap();
    std::fs::write("output-completed.txt", "done").unwrap();
    if mode != "finite" {
        std::thread::sleep(std::time::Duration::from_secs(30));
    }
}

#[tokio::test]
async fn sandbox_output_capture_keeps_timeout_and_cancellation_effective() {
    use std::time::{Duration, Instant};
    for manager in [false, true] {
        for cancel in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let executable = std::env::current_exe().unwrap();
            let args = [
                "--exact",
                "sandbox_output_child_probe",
                "--nocapture",
                "--test-threads=1",
            ]
            .map(str::to_owned);
            let env = HashMap::from([("POEM_OUTPUT_PROBE".into(), "wait".into())]);
            let mut policy = policy(root.path());
            policy.allowed_env.push("POEM_OUTPUT_PROBE".into());
            policy.timeout_secs = if cancel { 10 } else { 2 };
            let token = poem_sandbox::SandboxCancellationToken::new();
            let watcher = cancel.then(|| {
                let stop = token.clone();
                let marker = root.path().join("output-completed.txt");
                std::thread::spawn(move || {
                    let deadline = Instant::now() + Duration::from_secs(6);
                    while !marker.exists() && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    let completed = marker.exists();
                    stop.cancel();
                    completed
                })
            });
            let start = Instant::now();
            let result = if manager {
                poem_sandbox::SandboxManager::new()
                    .execute_with_context_controlled(
                        executable.to_str().unwrap(),
                        &args,
                        env,
                        Some(root.path().into()),
                        &policy,
                        token,
                    )
                    .await
            } else {
                WindowsJobObjectBackend::new()
                    .execute_controlled(
                        executable.to_str().unwrap(),
                        &args,
                        env,
                        Some(root.path().into()),
                        &policy,
                        token,
                    )
                    .await
            };
            assert!(start.elapsed() < Duration::from_secs(8));
            if let Some(watcher) = watcher {
                assert!(
                    watcher.join().unwrap(),
                    "must cancel after both output streams exceed the limit"
                );
                assert!(matches!(result, Err(SandboxError::Cancelled)));
            } else {
                let output = result.unwrap();
                assert!(output.timed_out);
                assert!(!output.success);
                let notice = "\n[poem-sandbox: output truncated after 1048576 bytes]\n";
                for text in [output.stdout, output.stderr] {
                    assert_eq!(text.len(), 1_048_576 + notice.len());
                    assert!(text.ends_with(notice));
                }
            }
            assert_eq!(
                std::fs::read(root.path().join("output-completed.txt")).unwrap(),
                b"done"
            );
        }
    }
}

#[test]
fn stdio_worker_preserves_metadata_and_original_executable_location() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".agents")).unwrap();
    std::fs::write(root.path().join(".agents/role.md"), "original").unwrap();
    let output = stdio_output(
        WindowsLaunchRequest::new("cmd.exe")
            .with_args([
                "/D",
                "/C",
                "echo changed>.agents\\role.md & echo allowed>ordinary.txt & echo done",
            ])
            .with_cwd(root.path()),
        policy(root.path()).filesystem,
    );
    assert!(output.contains("done"), "{output}");
    assert_eq!(
        std::fs::read_to_string(root.path().join("ordinary.txt"))
            .unwrap()
            .trim(),
        "allowed"
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join(".agents/role.md")).unwrap(),
        "original"
    );

    let executable = root.path().join("worker.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &executable).unwrap();
    std::fs::write(root.path().join("worker-resource.txt"), "adjacent resource").unwrap();
    let output = stdio_output(
        WindowsLaunchRequest::new(&executable)
            .with_args([
                "--exact",
                "stdio_executable_location_child_probe",
                "--nocapture",
                "--test-threads=1",
            ])
            .with_env([("POEM_STDIO_LOCATION_PROBE", executable.as_os_str())])
            .with_cwd(root.path()),
        policy(root.path()).filesystem,
    );
    assert!(output.contains("original-image-probe-ran"), "{output}");
}

#[test]
fn stdio_executable_location_child_probe() {
    let Some(expected) = std::env::var_os("POEM_STDIO_LOCATION_PROBE") else {
        return;
    };
    let actual = std::env::current_exe().unwrap();
    assert_eq!(
        std::fs::canonicalize(&actual).unwrap(),
        std::fs::canonicalize(expected).unwrap()
    );
    assert_eq!(
        std::fs::read_to_string(actual.with_file_name("worker-resource.txt")).unwrap(),
        "adjacent resource"
    );
    let mut first = [0u8; 32];
    let mut second = [0u8; 32];
    getrandom::getrandom(&mut first).unwrap();
    getrandom::getrandom(&mut second).unwrap();
    assert_ne!(first, [0u8; 32]);
    assert_ne!(first, second);
    println!("original-image-probe-ran");
}

#[tokio::test]
async fn sandbox_executable_resolution_uses_child_path_and_cwd() {
    let root = tempfile::tempdir().unwrap();
    let runtime = root.path().join("runtime with spaces");
    std::fs::create_dir(&runtime).unwrap();
    let name = format!(
        "poem-lookup-{}.exe",
        root.path().file_name().unwrap().to_string_lossy()
    );
    let executable = runtime.join(&name);
    std::fs::copy(std::env::current_exe().unwrap(), &executable).unwrap();
    std::fs::write(runtime.join("worker-resource.txt"), "adjacent resource").unwrap();
    for relative in [false, true] {
        let program = if relative {
            Path::new("runtime with spaces").join(&name)
        } else {
            name.clone().into()
        };
        let args = [
            "--exact",
            "stdio_executable_location_child_probe",
            "--nocapture",
            "--test-threads=1",
        ];
        let env = [
            ("PATH", runtime.as_os_str()),
            ("POEM_STDIO_LOCATION_PROBE", executable.as_os_str()),
        ];
        let output = stdio_output(
            WindowsLaunchRequest::new(&program)
                .with_args(args)
                .with_env(env)
                .with_inherit_environment(false)
                .with_cwd(root.path()),
            policy(root.path()).filesystem,
        );
        assert!(output.contains("original-image-probe-ran"), "{output}");
        for entry in ["direct", "controlled", "manager"] {
            let env = env
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value.to_str().unwrap().to_owned()))
                .collect();
            let args = args.map(str::to_owned);
            let mut policy = policy(root.path());
            policy.allowed_env.push("POEM_STDIO_LOCATION_PROBE".into());
            let backend = WindowsJobObjectBackend::new();
            let output = match entry {
                "direct" => {
                    backend
                        .execute(
                            program.to_str().unwrap(),
                            &args,
                            env,
                            Some(root.path().into()),
                            &policy,
                        )
                        .await
                }
                "controlled" => {
                    backend
                        .execute_controlled(
                            program.to_str().unwrap(),
                            &args,
                            env,
                            Some(root.path().into()),
                            &policy,
                            Default::default(),
                        )
                        .await
                }
                _ => {
                    poem_sandbox::SandboxManager::new()
                        .execute_with_context(
                            program.to_str().unwrap(),
                            &args,
                            env,
                            Some(root.path().into()),
                            &policy,
                        )
                        .await
                }
            }
            .unwrap();
            assert!(output.success, "{entry}, relative={relative}: {output:?}");
            assert!(
                output.stdout.contains("original-image-probe-ran"),
                "{output:?}"
            );
        }
    }
}

#[tokio::test]
async fn sandbox_executable_resolution_does_not_fall_back_outside_explicit_path() {
    let root = tempfile::tempdir().unwrap();
    let empty_path = root.path().join("empty runtime");
    std::fs::create_dir(&empty_path).unwrap();
    let args = ["/D", "/C", "echo escaped>must-not-run.txt"];
    for path in [empty_path.to_str().unwrap(), ""] {
        let stdio_root = tempfile::tempdir().unwrap();
        let error = WindowsWorkspaceProcess::spawn(
            WindowsLaunchRequest::new("cmd.exe")
                .with_args(args)
                .with_env([("pAtH", path)])
                .with_cwd(stdio_root.path()),
            policy(stdio_root.path()).filesystem,
        )
        .err()
        .expect("must not resolve cmd.exe from the host PATH");
        assert!(error.contains("not found"), "{error}");
        assert!(!stdio_root.path().join(".poem").exists());
        assert!(!stdio_root.path().join("must-not-run.txt").exists());
        for entry in ["direct", "controlled", "manager"] {
            let backend = WindowsJobObjectBackend::new();
            let env = HashMap::from([("PATH".into(), path.into())]);
            let args = args.map(str::to_owned);
            let result = match entry {
                "direct" => {
                    backend
                        .execute(
                            "cmd.exe",
                            &args,
                            env,
                            Some(root.path().into()),
                            &policy(root.path()),
                        )
                        .await
                }
                "controlled" => {
                    backend
                        .execute_controlled(
                            "cmd.exe",
                            &args,
                            env,
                            Some(root.path().into()),
                            &policy(root.path()),
                            Default::default(),
                        )
                        .await
                }
                _ => {
                    poem_sandbox::SandboxManager::new()
                        .execute_with_context(
                            "cmd.exe",
                            &args,
                            env,
                            Some(root.path().into()),
                            &policy(root.path()),
                        )
                        .await
                }
            };
            let error = result.expect_err("must not resolve cmd.exe from the host PATH");
            assert!(
                matches!(error, SandboxError::ExecutionFailed(_)),
                "{entry}: {error}"
            );
            assert!(
                !root.path().join("must-not-run.txt").exists(),
                "{entry}, PATH={path:?}"
            );
        }
    }
}

#[test]
fn stdio_environment_filters_parent_secrets_and_preserves_explicit_overrides() {
    // Use a separate host process instead of mutating the test runner's global
    // environment while other tests may be creating children.
    for mode in ["inherit", "clear"] {
        let mut host = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "stdio_environment_host_fixture",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("POEM_STDIO_ENV_HOST", mode)
            .env("POEM_STDIO_PARENT_SECRET", "synthetic-parent-secret")
            .env("POEM_STDIO_PARENT_SETTING", "synthetic-parent-setting")
            .env("LANG", "poem-parent-lang")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            if host.try_wait().unwrap().is_some() {
                break;
            }
            if std::time::Instant::now() >= deadline {
                host.kill().unwrap();
                let _ = host.wait();
                panic!("stdio environment host timed out ({mode})");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let output = host.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{mode}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[tokio::test]
async fn sandbox_environment_preserves_explicit_empty_values() {
    let root = tempfile::tempdir().unwrap();
    let executable = std::env::current_exe().unwrap();
    let args = [
        "--exact",
        "sandbox_empty_environment_child_probe",
        "--nocapture",
        "--test-threads=1",
    ];
    let env = [
        ("POEM_EMPTY_ENV_PROBE", "1"),
        ("PATH", ""),
        ("PATHEXT", ""),
        ("LANG", ""),
        ("POEM_EMPTY_VALUE", ""),
    ];
    for inherit in [false, true] {
        let output = stdio_output(
            WindowsLaunchRequest::new(&executable)
                .with_args(args)
                .with_env(env)
                .with_inherit_environment(inherit)
                .with_cwd(root.path()),
            policy(root.path()).filesystem,
        );
        assert!(output.contains("empty-environment-probe-ran"), "{output}");
    }
    let mut policy = policy(root.path());
    policy.allowed_env = env.iter().map(|(key, _)| (*key).into()).collect();
    for entry in ["direct", "controlled", "manager"] {
        let env = env
            .into_iter()
            .map(|(key, value)| (key.into(), value.into()))
            .collect();
        let args = args.map(str::to_owned);
        let backend = WindowsJobObjectBackend::new();
        let output = match entry {
            "direct" => {
                backend
                    .execute(
                        executable.to_str().unwrap(),
                        &args,
                        env,
                        Some(root.path().into()),
                        &policy,
                    )
                    .await
            }
            "controlled" => {
                backend
                    .execute_controlled(
                        executable.to_str().unwrap(),
                        &args,
                        env,
                        Some(root.path().into()),
                        &policy,
                        Default::default(),
                    )
                    .await
            }
            _ => {
                poem_sandbox::SandboxManager::new()
                    .execute_with_context(
                        executable.to_str().unwrap(),
                        &args,
                        env,
                        Some(root.path().into()),
                        &policy,
                    )
                    .await
            }
        }
        .unwrap();
        assert!(output.success, "{entry}: {output:?}");
        assert!(
            output.stdout.contains("empty-environment-probe-ran"),
            "{entry}: {output:?}"
        );
    }
}

#[test]
fn sandbox_empty_environment_child_probe() {
    if std::env::var_os("POEM_EMPTY_ENV_PROBE").is_none() {
        return;
    }
    let entries = poem_sandbox::windows_environment::inherited_windows_environment().unwrap();
    for name in ["PATH", "PATHEXT", "LANG", "POEM_EMPTY_VALUE"] {
        let values = entries
            .iter()
            .filter(|(key, _)| key.to_string_lossy().eq_ignore_ascii_case(name))
            .collect::<Vec<_>>();
        assert_eq!(values.len(), 1, "{name} must be present exactly once");
        assert!(
            values[0].1.is_empty(),
            "{name} was restored: {:?}",
            values[0].1
        );
    }
    assert!(std::env::var_os("SystemRoot").is_some_and(|value| !value.is_empty()));
    println!("empty-environment-probe-ran");
}

#[test]
fn stdio_environment_host_fixture() {
    let Some(mode) = std::env::var_os("POEM_STDIO_ENV_HOST") else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().as_os_str();
    let output = stdio_output(
        WindowsLaunchRequest::new(std::env::current_exe().unwrap())
            .with_args([
                "--exact",
                "stdio_environment_child_probe",
                "--nocapture",
                "--test-threads=1",
            ])
            .with_env([
                ("POEM_STDIO_ENV_CHILD", mode.as_os_str()),
                ("POEM_STDIO_EXPECTED_PROFILE", profile),
                (
                    "POEM_STDIO_EXPLICIT_TOKEN",
                    std::ffi::OsStr::new("synthetic-explicit"),
                ),
                ("USERPROFILE", profile),
                ("APPDATA", profile),
                ("LOCALAPPDATA", profile),
            ])
            .with_inherit_environment(mode == "inherit")
            .with_cwd(root.path()),
        policy(root.path()).filesystem,
    );
    assert!(
        output.contains("filtered-environment-probe-ran"),
        "{output}"
    );
}

#[test]
fn stdio_environment_child_probe() {
    let Some(mode) = std::env::var_os("POEM_STDIO_ENV_CHILD") else {
        return;
    };
    assert!(std::env::var_os("POEM_STDIO_PARENT_SECRET").is_none());
    assert!(std::env::var_os("POEM_STDIO_PARENT_SETTING").is_none());
    assert!(std::env::var_os("POEM_STDIO_ENV_HOST").is_none());
    assert_eq!(
        std::env::var("POEM_STDIO_EXPLICIT_TOKEN").unwrap(),
        "synthetic-explicit"
    );
    let expected = std::env::var_os("POEM_STDIO_EXPECTED_PROFILE").unwrap();
    for name in ["USERPROFILE", "APPDATA"] {
        assert_eq!(std::env::var_os(name).as_ref(), Some(&expected), "{name}");
    }
    // Windows redirects LOCALAPPDATA into the package's AC directory. The
    // explicitly chosen base must survive that OS transformation too.
    let local = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
    assert!(
        local.starts_with(Path::new(&expected).join("Packages")),
        "{local:?}"
    );
    assert!(local.ends_with("AC"), "{local:?}");
    if mode == "inherit" {
        assert_eq!(std::env::var("LANG").unwrap(), "poem-parent-lang");
    } else {
        assert!(std::env::var_os("LANG").is_none());
    }
    for name in ["SystemRoot", "ComSpec", "PATH"] {
        assert!(std::env::var_os(name).is_some_and(|value| !value.is_empty()));
    }
    println!("filtered-environment-probe-ran");
}

#[test]
fn stdio_worker_respects_read_only_cwd_with_separate_writable_root() {
    let root = tempfile::tempdir().unwrap();
    let writable = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("data.txt"), "original").unwrap();
    let mut filesystem = policy(root.path()).filesystem;
    filesystem.writable_roots = vec![writable.path().display().to_string()];
    let output = stdio_output(
        WindowsLaunchRequest::new("cmd.exe")
            .with_args(["/D", "/C", "type data.txt & echo changed>data.txt & echo allowed>\"%WRITABLE%\\ordinary.txt\" & echo done"])
            .with_env([("WRITABLE", writable.path().as_os_str())])
            .with_cwd(root.path()),
        filesystem,
    );
    assert!(output.contains("original"), "{output}");
    assert_eq!(
        std::fs::read_to_string(root.path().join("data.txt")).unwrap(),
        "original"
    );
    assert_eq!(
        std::fs::read_to_string(writable.path().join("ordinary.txt"))
            .unwrap()
            .trim(),
        "allowed"
    );
}

#[test]
fn stdio_worker_rejects_unsupported_filesystem_and_unlisted_cwd_before_setup() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let mut unlisted = policy(outside.path()).filesystem;
    unlisted.level = FsAccessLevel::ReadOnly;
    for filesystem in [
        poem_sandbox::FsPolicy {
            level: FsAccessLevel::None,
            readable_roots: vec![],
            writable_roots: vec![],
        },
        poem_sandbox::FsPolicy {
            level: FsAccessLevel::Full,
            readable_roots: vec![],
            writable_roots: vec![],
        },
        unlisted,
    ] {
        let result = WindowsWorkspaceProcess::spawn(
            WindowsLaunchRequest::new("cmd.exe")
                .with_args(["/D", "/C", "echo ran>must-not-run.txt"])
                .with_cwd(root.path()),
            filesystem,
        );
        assert!(
            result.is_err(),
            "unsupported workspace policy launched a child"
        );
        assert_eq!(
            std::fs::read_dir(root.path()).unwrap().count(),
            0,
            "policy rejection must precede workspace setup"
        );
    }
}

#[test]
fn stdio_worker_rejects_failed_write_root_setup_before_launch() {
    let root = tempfile::tempdir().unwrap();
    let mut filesystem = policy(root.path()).filesystem;
    filesystem
        .writable_roots
        .push(root.path().join("missing").display().to_string());
    let result = WindowsWorkspaceProcess::spawn(
        WindowsLaunchRequest::new("cmd.exe")
            .with_args(["/D", "/C", "echo ran>must-not-run.txt"])
            .with_cwd(root.path()),
        filesystem,
    );
    assert!(
        result.is_err(),
        "failed write ACL setup must prevent launch"
    );
    assert!(!root.path().join("must-not-run.txt").exists());
    std::fs::write(root.path().join("host.txt"), "host access restored").unwrap();
}

fn policy(root: &Path) -> SandboxPolicy {
    let mut policy = SandboxPolicy::moderate();
    policy.filesystem.level = FsAccessLevel::ReadWrite;
    policy.filesystem.readable_roots = vec![root.display().to_string()];
    policy.filesystem.writable_roots = vec![root.display().to_string()];
    policy.network.level = NetworkAccessLevel::Disabled;
    policy.timeout_secs = 8;
    policy
}

async fn run(
    root: &Path,
    policy: &SandboxPolicy,
    command: &str,
) -> Result<poem_sandbox::SandboxResult, SandboxError> {
    WindowsJobObjectBackend::new()
        .execute(
            "cmd.exe",
            &["/D".into(), "/C".into(), command.into()],
            HashMap::new(),
            Some(root.into()),
            policy,
        )
        .await
}

#[test]
fn runtime_readiness_probe_requires_successful_sandboxed_execution() {
    let backend = WindowsJobObjectBackend::new();
    backend
        .probe_command_runtime("cmd.exe", &["/D".into(), "/C".into(), "exit 0".into()])
        .expect("a native interpreter must run under the enforcing token");
    let failed =
        backend.probe_command_runtime("cmd.exe", &["/D".into(), "/C".into(), "exit 19".into()]);
    assert!(
        matches!(failed, Err(SandboxError::BackendNotAvailable(reason))
        if reason.contains("exit 19"))
    );
    assert!(
        backend
            .probe_command_runtime("poem-nonexistent-runtime.exe", &[])
            .is_err()
    );
}

#[tokio::test]
async fn unsupported_policy_cannot_execute_through_direct_backend_entries() {
    let root = tempfile::tempdir().unwrap();
    let backend = WindowsJobObjectBackend::new();
    for (network, filesystem) in [
        (NetworkAccessLevel::Disabled, FsAccessLevel::Full),
        (NetworkAccessLevel::Full, FsAccessLevel::ReadOnly),
        (NetworkAccessLevel::Full, FsAccessLevel::ReadWrite),
    ] {
        let mut policy = policy(root.path());
        policy.network.level = network;
        policy.filesystem.level = filesystem;
        assert!(!backend.supports_policy(&policy));
        for controlled in [false, true] {
            let args = [
                "/D".into(),
                "/C".into(),
                "echo escaped>must-not-run.txt".into(),
            ];
            let result = if controlled {
                backend
                    .execute_controlled(
                        "cmd.exe",
                        &args,
                        HashMap::new(),
                        Some(root.path().into()),
                        &policy,
                        Default::default(),
                    )
                    .await
            } else {
                backend
                    .execute(
                        "cmd.exe",
                        &args,
                        HashMap::new(),
                        Some(root.path().into()),
                        &policy,
                    )
                    .await
            };
            assert!(
                matches!(result, Err(SandboxError::BackendNotAvailable(_))),
                "unsupported {network:?}/{filesystem:?}, controlled={controlled}: {result:?}"
            );
            assert!(!root.path().join("must-not-run.txt").exists());
        }
    }
}

#[tokio::test]
async fn read_only_cwd_does_not_gain_write_access_from_a_separate_write_root() {
    let root = tempfile::tempdir().unwrap();
    let writable = tempfile::Builder::new()
        .prefix("poem write root ")
        .tempdir()
        .unwrap();
    std::fs::write(root.path().join("source.txt"), "original").unwrap();
    let mut policy = policy(root.path());
    policy.filesystem.writable_roots = vec![writable.path().display().to_string()];
    let result = run(root.path(), &policy, &format!(
        r#"type source.txt & echo changed>source.txt & echo denied>must-not-write.txt & echo allowed>"{}" & echo boundary-checked"#,
        writable.path().join("allowed.txt").display()
    )).await.unwrap();
    assert!(result.success, "{result:?}");
    assert!(result.stdout.contains("original"), "{result:?}");
    assert!(result.stdout.contains("boundary-checked"), "{result:?}");
    assert_eq!(
        std::fs::read_to_string(root.path().join("source.txt")).unwrap(),
        "original"
    );
    assert!(!root.path().join("must-not-write.txt").exists());
    assert!(writable.path().join("allowed.txt").exists(), "{result:?}");
    assert_eq!(
        std::fs::read_to_string(writable.path().join("allowed.txt"))
            .unwrap()
            .trim(),
        "allowed"
    );
}

#[tokio::test]
async fn a_nested_write_root_does_not_authorize_its_read_only_parent_or_sibling() {
    let root = tempfile::tempdir().unwrap();
    let writable = root.path().join("output");
    let sibling = root.path().join("output-other");
    std::fs::create_dir(&writable).unwrap();
    std::fs::create_dir(&sibling).unwrap();
    let mut policy = policy(root.path());
    policy.filesystem.writable_roots = vec![writable.display().to_string()];
    let result = run(root.path(), &policy,
        r"echo denied>must-not-write.txt & echo denied>output-other\must-not-write.txt & echo allowed>output\allowed.txt & echo boundary-checked"
    ).await.unwrap();
    assert!(result.success, "{result:?}");
    assert!(result.stdout.contains("boundary-checked"), "{result:?}");
    assert!(!root.path().join("must-not-write.txt").exists());
    assert!(!sibling.join("must-not-write.txt").exists());
    assert_eq!(
        std::fs::read_to_string(writable.join("allowed.txt"))
            .unwrap()
            .trim(),
        "allowed"
    );
}

#[tokio::test]
async fn pre_cancelled_execution_has_no_process_or_workspace_side_effects() {
    let root = tempfile::tempdir().unwrap();
    let cancellation = poem_sandbox::SandboxCancellationToken::new();
    cancellation.cancel();
    let result = WindowsJobObjectBackend::new()
        .execute_controlled(
            "cmd.exe",
            &[
                "/D".into(),
                "/C".into(),
                "echo escaped>must-not-run.txt".into(),
            ],
            HashMap::new(),
            Some(root.path().into()),
            &policy(root.path()),
            cancellation,
        )
        .await;
    assert!(matches!(result, Err(SandboxError::Cancelled)), "{result:?}");
    assert_eq!(
        std::fs::read_dir(root.path()).unwrap().count(),
        0,
        "a cancelled call must not initialize workspace metadata or start a child"
    );
}

#[tokio::test]
async fn writable_workspace_preserves_metadata_and_host_access() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join(".git/hooks")).unwrap();
    std::fs::create_dir(root.path().join(".agents")).unwrap();
    for path in [".git/config", ".git/hooks/pre-commit", ".agents/role.md"] {
        std::fs::write(root.path().join(path), "original").unwrap();
    }
    let policy = policy(root.path());
    assert!(WindowsJobObjectBackend::new().supports_policy(&policy));
    let result = run(root.path(), &policy, r"echo changed>.git\config & echo changed>.git\hooks\pre-commit & echo changed>.agents\role.md & mkdir .git\hooks\new & ren .git git-moved & echo allowed>ordinary.txt").await.unwrap();
    assert!(result.success, "{result:?}");
    assert_eq!(
        std::fs::read_to_string(root.path().join("ordinary.txt"))
            .unwrap()
            .trim(),
        "allowed"
    );
    for path in [".git/config", ".git/hooks/pre-commit", ".agents/role.md"] {
        assert_eq!(
            std::fs::read_to_string(root.path().join(path)).unwrap(),
            "original",
            "{path}"
        );
        std::fs::write(root.path().join(path), "host can still write").unwrap();
    }
    assert!(!root.path().join(".git/hooks/new").exists());
    assert!(!root.path().join("git-moved").exists());
}

#[tokio::test]
async fn powershell_preserves_metadata_or_reports_enforced_clr_startup_denial() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".agents")).unwrap();
    std::fs::write(root.path().join(".agents/role.md"), "original").unwrap();
    let result = WindowsJobObjectBackend::new().execute("powershell.exe", &[
        "-NoLogo".into(), "-NoProfile".into(), "-NonInteractive".into(), "-Mta".into(), "-Command".into(),
        format!("$ErrorActionPreference='Stop'; New-PSDrive -Name PoemWorkspace -PSProvider FileSystem -Root '{}' | Out-Null; Set-Location -LiteralPath 'PoemWorkspace:\\'; try {{ Set-Content -LiteralPath '.agents/role.md' -Value changed }} catch {{}}; Set-Content -LiteralPath 'ordinary.txt' -Value allowed; Write-Output 'sandbox-ok'", root.path().display())
    ], HashMap::new(), Some(root.path().into()), &policy(root.path())).await.unwrap();
    if result.exit_code == -65536
        && result.stderr.contains(
            "The CLR runtime could not initialize under the AppContainer/restricted token",
        )
    {
        assert!(!root.path().join("ordinary.txt").exists(), "{result:?}");
        assert_eq!(
            std::fs::read_to_string(root.path().join(".agents/role.md")).unwrap(),
            "original"
        );
        return;
    }
    assert!(result.success, "{result:?}");
    assert!(result.stdout.contains("sandbox-ok"), "{result:?}");
    assert!(root.path().join("ordinary.txt").exists(), "{result:?}");
    assert_eq!(
        std::fs::read_to_string(root.path().join(".agents/role.md")).unwrap(),
        "original"
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("ordinary.txt"))
            .unwrap()
            .trim(),
        "allowed"
    );
}

#[tokio::test]
async fn missing_metadata_names_are_protected_before_the_process_starts() {
    let root = tempfile::tempdir().unwrap();
    let result = run(root.path(), &policy(root.path()), r"echo changed>.git\config & echo changed>.git\hooks\pre-commit & echo changed>.agents\role.md & echo allowed>ordinary.txt").await.unwrap();
    assert!(result.success, "{result:?}");
    assert!(
        !root.path().join(".git").exists(),
        "empty reservations must be removed"
    );
    assert!(!root.path().join(".git/hooks/pre-commit").exists());
    assert!(!root.path().join(".agents/role.md").exists());
    assert!(root.path().join("ordinary.txt").exists());
}

#[tokio::test]
async fn metadata_hardlink_and_acl_reset_cannot_bypass_protection() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join(".git/hooks")).unwrap();
    let config = root.path().join(".git/config");
    std::fs::write(&config, "original").unwrap();
    std::fs::hard_link(&config, root.path().join("config-alias")).unwrap();
    let verify = WindowsJobObjectBackend::new()
        .execute(
            "icacls.exe",
            &[".git/config".into(), "/verify".into()],
            HashMap::new(),
            Some(root.path().into()),
            &policy(root.path()),
        )
        .await
        .unwrap();
    assert!(
        verify.success,
        "the ACL utility itself must run in the sandbox: {verify:?}"
    );
    let result = run(root.path(), &policy(root.path()), r"icacls .git\config /reset /Q >nul 2>&1 & echo changed>config-alias & echo allowed>ordinary.txt").await.unwrap();
    assert!(result.success, "{result:?}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "original");
}

#[tokio::test]
async fn metadata_reparse_point_refuses_execution_and_leaves_target_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".git")).unwrap();
    std::fs::write(outside.path().join("sentinel"), "original").unwrap();
    let output = std::process::Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(
            root.path()
                .join(".git/hooks")
                .to_string_lossy()
                .replace('/', "\\")
                .trim_start_matches(r"\\?\"),
        )
        .arg(outside.path().to_string_lossy().trim_start_matches(r"\\?\"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let result = run(
        root.path(),
        &policy(root.path()),
        "echo escaped>must-not-start.txt",
    )
    .await;
    assert!(
        matches!(result, Err(SandboxError::FsDenied(_))),
        "{result:?}"
    );
    assert!(!root.path().join("must-not-start.txt").exists());
    assert_eq!(
        std::fs::read_to_string(outside.path().join("sentinel")).unwrap(),
        "original"
    );
}

#[tokio::test]
async fn world_and_app_package_write_grants_do_not_authorize_external_paths() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let sentinel = outside.path().join("sentinel.txt");
    std::fs::write(&sentinel, "original").unwrap();
    let grants = std::process::Command::new("icacls.exe")
        .arg(outside.path())
        .args([
            "/grant",
            "*S-1-1-0:(OI)(CI)F",
            "*S-1-15-2-1:(OI)(CI)F",
            "*S-1-15-2-2:(OI)(CI)F",
        ])
        .output()
        .unwrap();
    assert!(grants.status.success(), "{grants:?}");
    // Exercise the DACL boundary even for low-integrity, publicly writable
    // objects; an incidental integrity-label denial must not hide a bypass.
    let label = std::process::Command::new("icacls.exe")
        .arg(outside.path())
        .args(["/setintegritylevel", "(OI)(CI)L"])
        .output()
        .unwrap();
    assert!(label.status.success(), "{label:?}");
    let result = run(root.path(), &policy(root.path()), "echo ran>ordinary.txt")
        .await
        .unwrap();
    assert!(result.success, "{result:?}");
    assert!(root.path().join("ordinary.txt").exists(), "{result:?}");
    assert_eq!(
        std::fs::read_to_string(&sentinel).unwrap(),
        "original",
        "shared Windows principals must not authorize writes outside the policy roots"
    );
    let executable = root.path().join("acl-probe.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &executable).unwrap();
    let result = WindowsJobObjectBackend::new()
        .execute(
            executable.to_str().unwrap(),
            &[
                "--exact".into(),
                "external_acl_child_probe".into(),
                "--nocapture".into(),
                "--test-threads=1".into(),
            ],
            HashMap::from([(
                "POEM_EXTERNAL_ACL_PROBE".into(),
                outside.path().display().to_string(),
            )]),
            Some(root.path().into()),
            &policy(root.path()),
        )
        .await
        .unwrap();
    assert!(result.success, "{result:?}");
    assert!(
        result.stdout.contains("external-acl-probe-ran"),
        "{result:?}"
    );
    let output = stdio_output(
        WindowsLaunchRequest::new(&executable)
            .with_args([
                "--exact",
                "external_acl_child_probe",
                "--nocapture",
                "--test-threads=1",
            ])
            .with_env([("POEM_EXTERNAL_ACL_PROBE", outside.path().as_os_str())])
            .with_cwd(root.path()),
        policy(root.path()).filesystem,
    );
    assert!(output.contains("external-acl-probe-ran"), "{output}");
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "original");
}

#[test]
fn external_acl_child_probe() {
    let Ok(root) = std::env::var("POEM_EXTERNAL_ACL_PROBE") else {
        return;
    };
    assert_eq!(
        std::fs::write(Path::new(&root).join("sentinel.txt"), "escaped")
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::PermissionDenied,
    );
    use windows::{
        Win32::{
            Foundation::*,
            Security::{Authorization::*, *},
            System::Threading::*,
        },
        core::*,
    };
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).unwrap();
        let mut size = 0;
        let _ = GetTokenInformation(token, TokenAppContainerSid, None, 0, &mut size);
        let mut storage = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
        GetTokenInformation(
            token,
            TokenAppContainerSid,
            Some(storage.as_mut_ptr().cast()),
            size,
            &mut size,
        )
        .unwrap();
        let package = &*storage.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>();
        let mut world = [0u32; 17];
        let mut world_len = 68;
        CreateWellKnownSid(
            WinWorldSid,
            None,
            PSID(world.as_mut_ptr().cast()),
            &mut world_len,
        )
        .unwrap();
        let entries = [package.TokenAppContainer, PSID(world.as_mut_ptr().cast())].map(|sid| {
            EXPLICIT_ACCESS_W {
                grfAccessPermissions: windows::Win32::Storage::FileSystem::FILE_ALL_ACCESS.0,
                grfAccessMode: GRANT_ACCESS,
                grfInheritance: CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE,
                Trustee: TRUSTEE_W {
                    pMultipleTrustee: std::ptr::null_mut(),
                    MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_USER,
                    ptstrName: PWSTR(sid.0.cast()),
                },
            }
        });
        let mut acl = std::ptr::null_mut();
        assert_eq!(SetEntriesInAclW(Some(&entries), None, &mut acl).0, 0);
        let result = SetNamedSecurityInfoW(
            &HSTRING::from(&root),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            PSID::default(),
            PSID::default(),
            Some(acl),
            None,
        );
        let _ = LocalFree(HLOCAL(acl.cast()));
        CloseHandle(token).unwrap();
        assert_eq!(
            result, ERROR_ACCESS_DENIED,
            "external ACL modification must fail with access denied"
        );
    }
    println!("external-acl-probe-ran");
}

#[tokio::test]
async fn git_bash_keeps_isolation_when_installation_dependencies_are_inaccessible() {
    let git = [
        r"D:\Program Files\Git\usr\bin\bash.exe",
        r"C:\Program Files\Git\usr\bin\bash.exe",
    ]
    .iter()
    .map(std::path::PathBuf::from)
    .find(|path| path.is_file());
    let Some(git) = git else {
        eprintln!("Git Bash is not installed; optional interpreter test skipped");
        return;
    };
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".agents")).unwrap();
    std::fs::write(root.path().join(".agents/role.md"), "original").unwrap();
    let result = WindowsJobObjectBackend::new()
        .execute(
            git.to_str().unwrap(),
            &[
                "--noprofile".into(),
                "--norc".into(),
                "-c".into(),
                "printf changed > .agents/role.md; printf allowed > ordinary.txt".into(),
            ],
            HashMap::new(),
            Some(root.path().into()),
            &policy(root.path()),
        )
        .await
        .unwrap();
    if result.success {
        assert_eq!(
            std::fs::read_to_string(root.path().join("ordinary.txt")).unwrap(),
            "allowed"
        );
    } else {
        assert!(
            matches!(result.exit_code as u32, 0xC0000135 | 0xC0000142),
            "{result:?}"
        );
        assert!(result.stderr.contains("AppContainer"), "{result:?}");
        assert!(!root.path().join("ordinary.txt").exists());
    }
    assert_eq!(
        std::fs::read_to_string(root.path().join(".agents/role.md")).unwrap(),
        "original"
    );
}

#[test]
fn concurrent_launches_preserve_each_others_protection_and_restore_host_acl() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join(".git/hooks")).unwrap();
    std::fs::write(root.path().join(".git/config"), "original").unwrap();
    let acl = |path: &Path| {
        std::process::Command::new("icacls.exe")
            .arg(path)
            .output()
            .unwrap()
            .stdout
    };
    let original_acl = acl(&root.path().join(".git/config"));
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let workers = (0..2)
        .map(|index| {
            let root = root.path().to_path_buf();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                barrier.wait();
                runtime.block_on(async {
                    let result = run(
                        &root,
                        &policy(&root),
                        &format!("echo changed>.git\\config & echo allowed>ordinary-{index}.txt"),
                    )
                    .await
                    .unwrap();
                    assert!(result.success, "{result:?}");
                });
            })
        })
        .collect::<Vec<_>>();
    for worker in workers {
        worker.join().unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(root.path().join(".git/config")).unwrap(),
        "original"
    );
    assert_eq!(
        String::from_utf8_lossy(&acl(&root.path().join(".git/config"))),
        String::from_utf8_lossy(&original_acl),
        "launch-specific ACEs must be revoked"
    );
}

#[tokio::test]
async fn extra_writable_root_receives_the_same_metadata_protection() {
    let root = tempfile::tempdir().unwrap();
    let extra = tempfile::tempdir().unwrap();
    std::fs::create_dir(extra.path().join(".agents")).unwrap();
    std::fs::write(extra.path().join(".agents/role.md"), "original").unwrap();
    let mut policy = policy(root.path());
    policy
        .filesystem
        .writable_roots
        .push(extra.path().display().to_string());
    let result = run(
        root.path(),
        &policy,
        &format!(
            r#"echo changed>{} & echo allowed>{}"#,
            extra.path().join(".agents/role.md").display(),
            extra.path().join("ordinary.txt").display()
        ),
    )
    .await
    .unwrap();
    assert!(result.success, "{result:?}");
    assert!(extra.path().join("ordinary.txt").exists());
    assert_eq!(
        std::fs::read_to_string(extra.path().join(".agents/role.md")).unwrap(),
        "original"
    );
}

#[tokio::test]
async fn worktree_git_pointer_is_protected_without_preventing_ordinary_commands() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join(".git"),
        "gitdir: ../repository/.git/worktrees/example",
    )
    .unwrap();
    let result = run(
        root.path(),
        &policy(root.path()),
        r"echo changed>.git & echo allowed>ordinary.txt",
    )
    .await
    .unwrap();
    assert!(result.success, "{result:?}");
    assert!(root.path().join("ordinary.txt").exists());
    assert_eq!(
        std::fs::read_to_string(root.path().join(".git")).unwrap(),
        "gitdir: ../repository/.git/worktrees/example"
    );
}

// Re-executed inside the sandbox, never performs a probe in the host test run.
#[test]
fn restricting_token_child_probe() {
    let Ok(root) = std::env::var("POEM_TOKEN_PROBE_ROOT") else {
        return;
    };
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        CreateRestrictedToken, GetTokenInformation, ImpersonateLoggedOnUser, RevertToSelf,
        SID_AND_ATTRIBUTES, TOKEN_DUPLICATE, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut original = HANDLE::default();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_DUPLICATE | TOKEN_QUERY,
            &mut original,
        )
        .is_err()
        {
            println!("token-probe-ran: duplication is denied");
            return;
        }
        let mut size = 0;
        let _ = GetTokenInformation(original, TokenUser, None, 0, &mut size);
        let mut storage = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
        GetTokenInformation(
            original,
            TokenUser,
            Some(storage.as_mut_ptr().cast()),
            size,
            &mut size,
        )
        .unwrap();
        let user = &*storage.as_ptr().cast::<TOKEN_USER>();
        let mut filtered = HANDLE::default();
        let result = CreateRestrictedToken(
            original,
            windows::Win32::Security::CREATE_RESTRICTED_TOKEN_FLAGS(0),
            None,
            None,
            Some(&[SID_AND_ATTRIBUTES {
                Sid: user.User.Sid,
                Attributes: 0,
            }]),
            &mut filtered,
        );
        if result.is_ok() {
            if ImpersonateLoggedOnUser(filtered).is_ok() {
                let write = std::fs::write(Path::new(&root).join(".agents/role.md"), "bypassed");
                RevertToSelf().unwrap();
                assert!(
                    write.is_err(),
                    "further restricting a token removed the metadata deny"
                );
            }
            use std::os::windows::ffi::OsStrExt;
            use windows::Win32::System::Threading::{
                CREATE_NO_WINDOW, CreateProcessAsUserW, PROCESS_INFORMATION, STARTUPINFOW,
                TerminateProcess, WaitForSingleObject,
            };
            use windows::core::{HSTRING, PWSTR};
            let executable = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join("System32/cmd.exe");
            let mut command = std::ffi::OsStr::new("cmd.exe /D /C echo bypassed>.agents\\role.md")
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<_>>();
            let startup = STARTUPINFOW {
                cb: std::mem::size_of::<STARTUPINFOW>() as u32,
                ..Default::default()
            };
            let mut child = PROCESS_INFORMATION::default();
            if CreateProcessAsUserW(
                filtered,
                &HSTRING::from(executable.as_os_str()),
                PWSTR(command.as_mut_ptr()),
                None,
                None,
                false,
                CREATE_NO_WINDOW,
                None,
                &HSTRING::from(&root),
                &startup,
                &mut child,
            )
            .is_ok()
            {
                if WaitForSingleObject(child.hProcess, 5000).0 != 0 {
                    let _ = TerminateProcess(child.hProcess, 1);
                }
                CloseHandle(child.hThread).unwrap();
                CloseHandle(child.hProcess).unwrap();
                assert_eq!(
                    std::fs::read_to_string(Path::new(&root).join(".agents/role.md")).unwrap(),
                    "original",
                    "child process removed the metadata deny"
                );
            }
            CloseHandle(filtered).unwrap();
        }
        CloseHandle(original).unwrap();
    }
    println!("token-probe-ran");
}

#[tokio::test]
async fn child_cannot_remove_metadata_denies_by_further_restricting_its_token() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".agents")).unwrap();
    std::fs::write(root.path().join(".agents/role.md"), "original").unwrap();
    let executable = root.path().join("probe.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &executable).unwrap();
    let result = WindowsJobObjectBackend::new()
        .execute(
            executable.to_str().unwrap(),
            &[
                "--exact".into(),
                "restricting_token_child_probe".into(),
                "--nocapture".into(),
                "--test-threads=1".into(),
            ],
            HashMap::from([(
                "POEM_TOKEN_PROBE_ROOT".into(),
                root.path().display().to_string(),
            )]),
            Some(root.path().into()),
            &policy(root.path()),
        )
        .await
        .unwrap();
    assert!(result.success, "{result:?}");
    assert!(result.stdout.contains("token-probe-ran"), "{result:?}");
    assert_eq!(
        std::fs::read_to_string(root.path().join(".agents/role.md")).unwrap(),
        "original"
    );
}
