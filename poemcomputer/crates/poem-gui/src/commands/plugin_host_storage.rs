//! Workspace and plugin scoped storage, outside the installed package and its grant hash.
use super::*;
static STORAGE_LOCK: Mutex<()> = Mutex::new(());
pub fn validate_public_key(params: &Value) -> Result<(), String> {
    poem_plugins::host_contract::validate_storage_key(&text(params, "key")?)
}

pub fn execute(
    state: &GuiState,
    plugin_id: &str,
    workspace: &Path,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    let base = state
        .app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("plugin-storage");
    execute_at(&base, plugin_id, workspace, method, params)
}
pub fn execute_public_checked(
    state: &GuiState,
    plugin_id: &str,
    workspace: &Path,
    method: &str,
    params: &Value,
    target: Option<u32>,
    check: impl Fn() -> Result<(), String>,
) -> Result<Value, String> {
    let base = super::storage_migrations::base(state)?;
    execute_public_at_checked(&base, plugin_id, workspace, method, params, target, check)
}
fn execute_public_at_checked(
    base: &Path,
    plugin_id: &str,
    workspace: &Path,
    method: &str,
    params: &Value,
    target: Option<u32>,
    check: impl Fn() -> Result<(), String>,
) -> Result<Value, String> {
    poem_plugins::host_contract::validate_storage_params(method, params)?;
    validate_public_key(params)?;
    let _guard = STORAGE_LOCK
        .lock()
        .map_err(|_| "Plugin storage lock poisoned")?;
    poem_plugins::storage::execute_checked(
        base, plugin_id, workspace, method, params, target, check,
    )
}
fn execute_at(
    base: &Path,
    plugin_id: &str,
    workspace: &Path,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    let _guard = STORAGE_LOCK
        .lock()
        .map_err(|_| "Plugin storage lock poisoned")?;
    poem_plugins::storage::execute(base, plugin_id, workspace, method, params)
}
pub fn execute_checked(
    state: &GuiState,
    plugin_id: &str,
    workspace: &Path,
    method: &str,
    params: &Value,
    check: impl Fn() -> Result<(), String>,
) -> Result<Value, String> {
    let base = state
        .app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("plugin-storage");
    let _guard = STORAGE_LOCK
        .lock()
        .map_err(|_| "Plugin storage lock poisoned")?;
    poem_plugins::storage::execute_checked(&base, plugin_id, workspace, method, params, None, check)
}

#[cfg(test)]
mod storage_tests {
    use super::*;
    #[test]
    fn public_checked_storage_retains_namespace_schema_and_commit_guards() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("data");
        let workspace = temp.path();
        assert!(
            execute_public_at_checked(
                &base,
                "owner",
                workspace,
                "storage.set",
                &json!({"key":"__host_pages","value":1}),
                None,
                || Ok(())
            )
            .is_err()
        );
        assert!(!base.exists());
        execute_public_at_checked(
            &base,
            "owner",
            workspace,
            "storage.set",
            &json!({"key":"draft","value":"original"}),
            None,
            || Ok(()),
        )
        .unwrap();
        let before = execute_public_at_checked(
            &base,
            "owner",
            workspace,
            "storage.readVersioned",
            &json!({"key":"draft"}),
            None,
            || Ok(()),
        )
        .unwrap();
        let calls = std::cell::Cell::new(0);
        let result = execute_public_at_checked(
            &base,
            "owner",
            workspace,
            "storage.compareAndSet",
            &json!({"key":"draft","value":"changed","expectedRevision":before["revision"]}),
            None,
            || {
                calls.set(calls.get() + 1);
                if calls.get() == 3 {
                    Err("permission expired".into())
                } else {
                    Ok(())
                }
            },
        );
        assert!(result.unwrap_err().contains("permission expired"));
        assert!(
            execute_public_at_checked(
                &base,
                "owner",
                workspace,
                "storage.set",
                &json!({"key":"draft","value":"schema bypass"}),
                Some(2),
                || Ok(())
            )
            .unwrap_err()
            .contains("schema")
        );
        assert_eq!(
            execute_public_at_checked(
                &base,
                "owner",
                workspace,
                "storage.readVersioned",
                &json!({"key":"draft"}),
                Some(2),
                || Ok(())
            )
            .unwrap(),
            before
        );
    }
    #[test]
    fn reserved_key_aliases_cannot_read_or_overwrite_host_records() {
        let base = tempfile::tempdir().unwrap();
        let workspace = Path::new("workspace");
        execute_at(
            base.path(),
            "owner",
            workspace,
            "storage.set",
            &json!({"key":"__host_pages","value":{"private":"host-owned"}}),
        )
        .unwrap();
        for method in [
            "storage.get",
            "storage.readVersioned",
            "storage.set",
            "storage.remove",
            "storage.compareAndSet",
        ] {
            for key in ["__host_pages", " __host_pages", "\t__host_pages\n"] {
                let params = json!({"key":key,"value":"overwrite","expectedRevision":"initial"});
                let public_result = validate_public_key(&params)
                    .and_then(|()| execute_at(base.path(), "owner", workspace, method, &params));
                assert!(public_result.is_err());
            }
        }
        assert_eq!(
            execute_at(
                base.path(),
                "owner",
                workspace,
                "storage.get",
                &json!({"key":"__host_pages"})
            )
            .unwrap(),
            json!({"private":"host-owned"})
        );
    }
    #[test]
    fn process_storage_writer_fixture() {
        let Some(root) = std::env::var_os("POEM_STORAGE_FIXTURE_ROOT") else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let worker = std::env::var("POEM_STORAGE_FIXTURE_WORKER").unwrap();
        let mut success = 0;
        for index in 0..20 {
            match execute_at(
                &root.join("storage"),
                "owner",
                Path::new("workspace"),
                "storage.set",
                &json!({"key":format!("{worker}-{index}"),"value":"fixture"}),
            ) {
                Ok(_) => success += 1,
                Err(error) => assert!(error.contains("quota"), "{error}"),
            }
        }
        std::fs::write(root.join(format!("result-{worker}")), success.to_string()).unwrap();
    }
    #[test]
    fn independent_processes_cannot_exceed_namespace_key_quota() {
        let root = tempfile::tempdir().unwrap();
        let workers:Vec<_>=(0..4).map(|worker|std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","commands::plugin_host::storage::storage_tests::process_storage_writer_fixture","--nocapture"])
            .env("POEM_STORAGE_FIXTURE_ROOT",root.path()).env("POEM_STORAGE_FIXTURE_WORKER",worker.to_string())
            .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).spawn().unwrap()).collect();
        for worker in workers {
            let output = worker.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let total: u32 = (0..4)
            .map(|worker| {
                std::fs::read_to_string(root.path().join(format!("result-{worker}")))
                    .unwrap()
                    .parse::<u32>()
                    .unwrap()
            })
            .sum();
        assert_eq!(total, 64);
    }
    #[test]
    fn persisted_values_are_workspace_and_plugin_isolated() {
        for key in ["__host_pages", " __host_pages", "\t__host_pages\n"] {
            assert!(validate_public_key(&json!({"key":key})).is_err());
        }
        assert!(validate_public_key(&json!({"key":"draft"})).is_ok());
        let base = tempfile::tempdir().unwrap();
        let a = Path::new("workspace-a");
        let b = Path::new("workspace-b");
        execute_at(
            base.path(),
            "first",
            a,
            "storage.set",
            &json!({"key":"draft","value":{"slide":3}}),
        )
        .unwrap();
        assert_eq!(
            execute_at(
                base.path(),
                "first",
                a,
                "storage.get",
                &json!({"key":"draft"})
            )
            .unwrap()["slide"],
            3
        );
        assert!(
            execute_at(
                base.path(),
                "first",
                b,
                "storage.get",
                &json!({"key":"draft"})
            )
            .unwrap()
            .is_null()
        );
        assert!(
            execute_at(
                base.path(),
                "second",
                a,
                "storage.get",
                &json!({"key":"draft"})
            )
            .unwrap()
            .is_null()
        );
        assert!(
            execute_at(
                base.path(),
                "first",
                a,
                "storage.set",
                &json!({"key":"../escape","value":true})
            )
            .is_err()
        );
        execute_at(
            base.path(),
            "first",
            a,
            "storage.remove",
            &json!({"key":"draft"}),
        )
        .unwrap();
        assert!(
            execute_at(
                base.path(),
                "first",
                a,
                "storage.get",
                &json!({"key":"draft"})
            )
            .unwrap()
            .is_null()
        );
    }
    #[test]
    fn quotas_reject_overflow_without_overwriting_saved_values() {
        let base = tempfile::tempdir().unwrap();
        let workspace = Path::new("workspace");
        execute_at(
            base.path(),
            "test",
            workspace,
            "storage.set",
            &json!({"key":"one","value":"original"}),
        )
        .unwrap();
        assert!(
            execute_at(
                base.path(),
                "test",
                workspace,
                "storage.set",
                &json!({"key":"one","value":"x".repeat(1024*1024)})
            )
            .is_err()
        );
        assert_eq!(
            execute_at(
                base.path(),
                "test",
                workspace,
                "storage.get",
                &json!({"key":"one"})
            )
            .unwrap(),
            "original"
        );
        for i in 0..63 {
            execute_at(
                base.path(),
                "test",
                workspace,
                "storage.set",
                &json!({"key":format!("key{i}"),"value":i}),
            )
            .unwrap();
        }
        assert!(
            execute_at(
                base.path(),
                "test",
                workspace,
                "storage.set",
                &json!({"key":"overflow","value":0})
            )
            .is_err()
        );
    }
}

/// Session deletion uses the same cross-process storage transaction as writers.
pub(super) fn remove_session_data(state: &GuiState, key: &str) -> Result<(), String> {
    let _guard = STORAGE_LOCK
        .lock()
        .map_err(|_| "Plugin storage lock poisoned")?;
    let base = state
        .app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("plugin-storage");
    poem_plugins::storage::remove_internal_key(&base, key)
}
