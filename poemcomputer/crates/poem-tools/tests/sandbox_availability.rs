use poem_protocol::{ToolUse, ToolUseId};
use poem_shell::SandboxExecutionOptions;
use poem_tools::{ToolRegistry, WorkspaceToolRuntimeOptions};
use serde_json::json;

fn registry(root: &std::path::Path, shell_enabled: bool) -> ToolRegistry {
    let options = WorkspaceToolRuntimeOptions::default()
        .with_sandbox_options(SandboxExecutionOptions::from_resolved_settings(None, root).unwrap());
    let options = if shell_enabled {
        options
    } else {
        options.without_shell_tools()
    };
    registry_with_options(root, options)
}

fn registry_with_options(
    root: &std::path::Path,
    options: WorkspaceToolRuntimeOptions,
) -> ToolRegistry {
    ToolRegistry::with_workspace_tools_and_session_roots_and_runtime_options(
        root.into(),
        None,
        root.join("results"),
        vec![],
        vec![],
        vec![],
        vec![],
        options,
    )
    .unwrap()
}

fn call(name: &str, input: serde_json::Value) -> ToolUse {
    ToolUse::new(ToolUseId::generated(), name, input.to_string()).unwrap()
}

#[test]
fn unavailable_shell_keeps_file_tools_and_rejects_process_calls() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("source.txt"), "chat still works").unwrap();
    let registry = registry(root.path(), false);
    for name in ["Shell", "Bash", "PowerShell", "REPL"] {
        assert!(
            registry.find(name).is_none(),
            "{name} must not be advertised"
        );
        assert!(
            registry
                .execute_with_permission_grant(&call(name, json!({})))
                .is_err(),
            "a stale {name} call must fail even with an approval grant"
        );
    }
    for name in ["Read", "Write", "Edit", "Grep", "Glob"] {
        assert!(
            registry.find(name).is_some(),
            "{name} must remain available"
        );
    }
    let result = registry
        .execute(&call("Read", json!({"file_path": "source.txt"})))
        .unwrap();
    assert!(!result.result.is_error);
    assert!(result.result.content.contains("chat still works"));
    registry
        .execute(&call(
            "Write",
            json!({"file_path": "ordinary.txt", "content": "allowed"}),
        ))
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(root.path().join("ordinary.txt")).unwrap(),
        "allowed"
    );
}

#[test]
fn unavailable_shell_preserves_metadata_and_external_path_protection() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join(".git/hooks")).unwrap();
    let outside = tempfile::tempdir().unwrap();
    let registry = registry(root.path(), false);
    for path in [
        root.path().join(".git/hooks/pre-commit"),
        root.path().join(".git/config"),
        root.path().join(".poem/settings.json"),
        root.path().join(".agents/agent.md"),
        outside.path().join("escape.txt"),
    ] {
        assert!(
            registry
                .execute_with_permission_grant(&call(
                    "Write",
                    json!({"file_path": path, "content": "must not be written"}),
                ))
                .is_err(),
            "write must fail for {}",
            path.display()
        );
        assert!(!path.exists());
    }
    assert!(!root.path().join(".agents").exists());
}

#[cfg(any(unix, windows))]
#[test]
fn protected_metadata_cannot_be_written_through_a_directory_alias() {
    let root = tempfile::tempdir().unwrap();
    let hooks = root.path().join(".git/hooks");
    let alias = root.path().join("hooks-alias");
    std::fs::create_dir_all(&hooks).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&hooks, &alias).unwrap();
    #[cfg(windows)]
    {
        let alias_text = alias.to_string_lossy().replace('/', "\\");
        let hooks_text = hooks.to_string_lossy().replace('/', "\\");
        let output = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(alias_text.trim_start_matches(r"\\?\"))
            .arg(hooks_text.trim_start_matches(r"\\?\"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "junction creation failed: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let registry = registry(root.path(), false);
    assert!(
        registry
            .execute_with_permission_grant(&call(
                "Write",
                json!({"file_path": alias.join("new-directory/pre-commit"), "content": "blocked"}),
            ))
            .is_err()
    );
    assert!(!hooks.join("new-directory").exists());
    registry
        .execute(&call(
            "Write",
            json!({"file_path": ".agents-suffix/ordinary.txt", "content": "allowed"}),
        ))
        .unwrap();
    assert!(root.path().join(".agents-suffix/ordinary.txt").is_file());
}

#[test]
fn shell_withholding_is_local_to_the_registry_being_built() {
    let root = tempfile::tempdir().unwrap();
    let unavailable = registry(root.path(), false);
    let enabled = registry(root.path(), true);
    let sandbox = SandboxExecutionOptions::from_resolved_settings(None, root.path()).unwrap();
    for name in ["Shell", "Bash", "PowerShell"] {
        assert!(unavailable.find(name).is_none());
        let sandbox_ready = if name == "PowerShell" {
            sandbox.shell_tools_available(poem_shell::ShellKind::PowerShell)
        } else {
            sandbox.command_tools_available()
        };
        assert_eq!(enabled.find(name).is_some(), sandbox_ready, "{name}");
    }
    assert!(enabled.find("REPL").is_none());
    let host = registry_with_options(
        root.path(),
        WorkspaceToolRuntimeOptions::default()
            .with_sandbox_options(SandboxExecutionOptions::disabled(root.path())),
    );
    assert!(host.find("REPL").is_some());
}

#[cfg(windows)]
#[test]
fn isolated_runtime_fallback_preserves_commands_without_advertising_broken_clr() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("source.txt"),
        "readable after startup check",
    )
    .unwrap();
    let registry = registry(root.path(), true);
    let sandbox = SandboxExecutionOptions::from_resolved_settings(None, root.path()).unwrap();
    for name in ["Shell", "Bash", "PowerShell"] {
        let ready = sandbox.shell_tools_available(if name == "PowerShell" {
            poem_shell::ShellKind::PowerShell
        } else {
            poem_shell::ShellKind::System
        });
        assert_eq!(registry.find(name).is_some(), ready, "{name}");
        if !ready {
            assert!(
                registry
                    .execute_with_permission_grant(&call(name, json!({})))
                    .is_err()
            );
        }
    }
    let read = registry
        .execute(&call("Read", json!({"file_path": "source.txt"})))
        .unwrap();
    assert!(!read.result.is_error);
    assert!(read.result.content.contains("readable after startup check"));
    registry
        .execute(&call(
            "Write",
            json!({"file_path": "ordinary.txt", "content": "allowed"}),
        ))
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(root.path().join("ordinary.txt")).unwrap(),
        "allowed"
    );
    // Execute through the actual registry/executor, not only its preflight.
    // The marker proves the compatible interpreter can run under AppContainer.
    let (program, _) = poem_shell::ShellKind::System
        .try_sandbox_program_and_args("")
        .expect("this Windows test requires a compatible command interpreter");
    let is_cmd = program
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"));
    let command = if is_cmd {
        assert!(registry.find("Bash").unwrap().description().contains("CMD"));
        "echo sandbox-runtime-ok>runtime-marker.txt"
    } else {
        "echo sandbox-runtime-ok > runtime-marker.txt"
    };
    let execution = registry
        .execute_with_permission_grant(&call("Bash", json!({"command": command})))
        .unwrap();
    assert!(!execution.result.is_error, "{}", execution.result.content);
    assert!(
        std::fs::read_to_string(root.path().join("runtime-marker.txt"))
            .unwrap()
            .contains("sandbox-runtime-ok")
    );
}

#[test]
fn unenforceable_path_denials_withhold_commands_but_keep_guarded_files() {
    let root = tempfile::tempdir().unwrap();
    for enabled in [true, false] {
        let options = SandboxExecutionOptions::from_resolved_settings(
            Some(&json!({"enabled": enabled, "filesystem": {"denyWrite": ["private"]}})),
            root.path(),
        )
        .unwrap();
        let registry = registry_with_options(
            root.path(),
            WorkspaceToolRuntimeOptions::default().with_sandbox_options(options),
        );
        for name in ["Shell", "Bash", "PowerShell", "REPL"] {
            assert!(registry.find(name).is_none(), "{name}, enabled={enabled}");
        }
        registry
            .execute(&call(
                "Write",
                json!({"file_path": format!("ordinary-{enabled}.txt"), "content": "ok"}),
            ))
            .unwrap();
        assert!(
            registry
                .execute_with_permission_grant(&call(
                    "Write",
                    json!({
                        "file_path": "private/secret.txt", "content": "blocked"
                    })
                ))
                .is_err()
        );
        assert!(!root.path().join("private/secret.txt").exists());
    }
}

#[test]
fn unsupported_backend_policy_withholds_commands_without_a_caller_override() {
    let root = tempfile::tempdir().unwrap();
    let mut options = SandboxExecutionOptions::from_resolved_settings(None, root.path()).unwrap();
    // No current backend enforces domain-level process networking.
    options.policy.network.level = poem_sandbox::NetworkAccessLevel::Restricted;
    let registry = registry_with_options(
        root.path(),
        WorkspaceToolRuntimeOptions::default().with_sandbox_options(options),
    );
    for name in ["Shell", "Bash", "PowerShell", "REPL"] {
        assert!(registry.find(name).is_none(), "{name}");
    }
    assert!(registry.find("Read").is_some());
}

#[test]
fn host_path_denials_preserve_approved_unrelated_external_writes() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let options = SandboxExecutionOptions::from_resolved_settings(
        Some(&json!({"enabled": false, "filesystem": {"denyWrite": ["private"]}})),
        root.path(),
    )
    .unwrap();
    let registry = registry_with_options(
        root.path(),
        WorkspaceToolRuntimeOptions::default().with_sandbox_options(options),
    );
    let output = outside.path().join("approved.txt");
    registry
        .execute_with_permission_grant(&call(
            "Write",
            json!({
                "file_path": output, "content": "approved"
            }),
        ))
        .unwrap();
    assert_eq!(std::fs::read_to_string(output).unwrap(), "approved");
}

#[derive(Debug)]
struct LiveOptions(std::sync::RwLock<Result<SandboxExecutionOptions, String>>);

impl poem_shell::executor::LiveSandboxSettings for LiveOptions {
    fn load(&self) -> Result<SandboxExecutionOptions, String> {
        self.0.read().unwrap().clone()
    }
}

#[test]
fn registry_uses_live_policy_instead_of_stale_initial_options() {
    let root = tempfile::tempdir().unwrap();
    let current = SandboxExecutionOptions::from_resolved_settings(
        Some(&json!({"filesystem": {"denyRead": ["private"]}})),
        root.path(),
    )
    .unwrap();
    let registry = registry_with_options(
        root.path(),
        WorkspaceToolRuntimeOptions::default()
            .with_sandbox_options(SandboxExecutionOptions::disabled(root.path()))
            .with_live_sandbox_settings(std::sync::Arc::new(LiveOptions(std::sync::RwLock::new(
                Ok(current),
            )))),
    );
    for name in ["Shell", "Bash", "PowerShell", "REPL"] {
        assert!(registry.find(name).is_none(), "{name}");
    }
    assert!(registry.find("Read").is_some());
}

#[test]
fn repl_rechecks_live_policy_even_when_called_directly() {
    let root = tempfile::tempdir().unwrap();
    let live = std::sync::Arc::new(LiveOptions(std::sync::RwLock::new(Ok(
        SandboxExecutionOptions::disabled(root.path()),
    ))));
    let registry = registry_with_options(
        root.path(),
        WorkspaceToolRuntimeOptions::default()
            .with_sandbox_options(SandboxExecutionOptions::disabled(root.path()))
            .with_live_sandbox_settings(live.clone()),
    );
    let repl = registry.find("REPL").unwrap();
    let use_repl = call(
        "REPL",
        json!({"code": "print('must-not-run')", "language": "python"}),
    );
    for current in [
        Ok(SandboxExecutionOptions::from_resolved_settings(None, root.path()).unwrap()),
        Err("invalid live sandbox configuration".to_string()),
    ] {
        *live.0.write().unwrap() = current;
        assert!(matches!(
            repl.execute(&use_repl),
            Err(poem_tools::ToolError::PermissionDenied { .. })
        ));
        assert!(registry.execute_with_permission_grant(&use_repl).is_err());
    }
}
