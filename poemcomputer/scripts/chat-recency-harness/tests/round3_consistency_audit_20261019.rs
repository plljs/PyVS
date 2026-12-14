//! Historical defect probes against extracted, unmodified production CLI functions.
//! Minimal CliContext/CliError shapes; real configuration loader and atomic writes.
use poem_config::{ProjectConfig, ResolvedConfig, ResolvedSettingSourceKind, SettingSource};
use poem_i18n::{t, t_with_params};
use serde_json::json;
use std::{collections::BTreeMap, path::PathBuf};
#[derive(Debug)]
pub enum CliError {
    PermissionDenied,
    Config { reason: String },
}
impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PermissionDenied => f.write_str("permission denied"),
            Self::Config { reason } => f.write_str(reason),
        }
    }
}
pub struct CliContext {
    workspace_root: PathBuf,
    allow_write: bool,
    config: BTreeMap<String, String>,
    runtime_config: ResolvedConfig,
    runtime_config_overrides: poem_config::ConfigOverrides,
    timeout: std::time::Duration,
}
include!(concat!(env!("OUT_DIR"), "/round3_cli_production.rs"));
fn context(workspace: PathBuf) -> CliContext {
    CliContext {
        workspace_root: workspace,
        allow_write: true,
        config: BTreeMap::new(),
        runtime_config: ResolvedConfig::new(ProjectConfig::default(), vec![]),
        runtime_config_overrides: Default::default(),
        timeout: std::time::Duration::from_secs(300),
    }
}
#[test]
#[ignore = "Historical round-3 defect reproduction; see round3_repair_regression_20261019"]
fn s05_read_only_config_get_is_denied_but_config_reset_writes() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join(".poemrc.json");
    std::fs::write(&file, json!({"language":"en"}).to_string()).unwrap();
    let mut c = context(temp.path().into());
    c.allow_write = false;
    c.runtime_config.loaded_files.push(file.clone());
    assert!(matches!(
        cli_config::render_config_get(&c, "language"),
        Err(CliError::PermissionDenied)
    ));
    cli_config::reset_config_with_source(&mut c, "language", None).unwrap();
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    assert!(raw.get("language").is_none());
}
#[test]
#[ignore = "Historical round-3 defect reproduction; see round3_repair_regression_20261019"]
fn s06_auto_target_can_be_mcp_file_and_saved_value_is_not_applied() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join(".mcp.json");
    std::fs::write(&file, json!({"mcpServers":{}}).to_string()).unwrap();
    let mut c = context(temp.path().into());
    c.runtime_config = poem_config::load_runtime_config_with_user_settings_path(
        temp.path(),
        None,
        Default::default(),
        Default::default(),
        None,
    )
    .unwrap();
    assert_eq!(c.runtime_config.loaded_files.first(), Some(&file));
    let output =
        cli_config::set_config_with_source(&mut c, "theme".into(), "light".into(), None).unwrap();
    assert!(output.contains("config_persisted=true"));
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(raw["theme"], "light");
    let resolved = poem_config::load_runtime_config_with_user_settings_path(
        temp.path(),
        None,
        Default::default(),
        Default::default(),
        None,
    )
    .unwrap();
    assert_ne!(resolved.project.theme.as_deref(), Some("light"));
}
#[test]
#[ignore = "Historical round-3 defect reproduction; see round3_repair_regression_20261019"]
fn s07_auto_first_save_has_no_path_without_environment_even_though_user_scope_has_path() {
    let before = ["POEM_CONFIG_DIR", "CLAUDE_CONFIG_DIR"].map(|key| (key, std::env::var_os(key)));
    for (key, _) in &before {
        unsafe {
            std::env::remove_var(key);
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let c = context(temp.path().into());
    let auto = cli_config::get_config_path_for_source(&c, None);
    let user = cli_config::get_config_path_for_source(&c, Some("user"));
    for (key, value) in before {
        unsafe {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
    assert!(auto.is_err());
    assert!(user.is_ok());
}
#[test]
#[ignore = "Historical round-3 defect reproduction; see round3_repair_regression_20261019"]
fn s08_set_and_reset_context_do_not_recompute_inheritance() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    std::fs::create_dir_all(workspace.join(".poem")).unwrap();
    let user = temp.path().join("user.json");
    std::fs::write(&user, json!({"api":{"model":"user-model"}}).to_string()).unwrap();
    let local = workspace.join(".poem/settings.local.json");
    std::fs::write(&local, json!({"api":{"model":"local-model"}}).to_string()).unwrap();
    let load = || {
        poem_config::load_runtime_config_with_user_settings_path(
            &workspace,
            None,
            Default::default(),
            Default::default(),
            Some(user.clone()),
        )
        .unwrap()
    };
    let mut c = context(workspace.clone());
    c.runtime_config = load();
    cli_config::set_config_with_source(&mut c, "model".into(), "new-user".into(), Some("user"))
        .unwrap();
    assert_eq!(
        c.runtime_config.project.api.model.as_deref(),
        Some("new-user")
    );
    assert_eq!(load().project.api.model.as_deref(), Some("local-model"));
    cli_config::reset_config_with_source(&mut c, "model", Some("local")).unwrap();
    assert_eq!(c.runtime_config.project.api.model, None);
    assert_eq!(load().project.api.model.as_deref(), Some("new-user"));
}
#[test]
#[ignore = "Historical round-3 defect reproduction; see round3_repair_regression_20261019"]
fn s09_setting_supported_memory_key_keeps_old_context_until_reload() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(".poem");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("settings.json");
    std::fs::write(
        &file,
        json!({"language":"en","memoryMode":"native"}).to_string(),
    )
    .unwrap();
    let mut c = context(temp.path().into());
    c.runtime_config = poem_config::load_runtime_config_with_user_settings_path(
        temp.path(),
        None,
        Default::default(),
        Default::default(),
        None,
    )
    .unwrap();
    cli_config::set_config_with_source(&mut c, "memoryMode".into(), "memos".into(), None).unwrap();
    assert_eq!(
        c.runtime_config.project.legacy_extra["memoryMode"],
        "native"
    );
    let disk = poem_config::load_runtime_config_with_user_settings_path(
        temp.path(),
        None,
        Default::default(),
        Default::default(),
        None,
    )
    .unwrap();
    assert_eq!(disk.project.legacy_extra["memoryMode"], "memos");
}
#[test]
#[ignore = "Historical round-3 defect reproduction; see round3_repair_regression_20261019"]
fn s10_inherited_deny_rule_cannot_be_removed_by_saving_local_allow() {
    let base = poem_config::loader::project_from_settings_overlay(
        &json!({"permissions":{"deny":["Write"]}}),
    )
    .unwrap();
    let local = poem_config::loader::project_from_settings_overlay(
        &json!({"permissions":{"allow":["Write"],"deny":[]}}),
    )
    .unwrap();
    let merged = base.merge(&local);
    assert!(merged.permissions.deny.contains(&"Write".into()));
    assert!(merged.permissions.allow.contains(&"Write".into()));
}
#[test]
#[ignore = "Historical round-3 defect reproduction; see round3_repair_regression_20261019"]
fn s04_default_filled_query_flag_overlay_resets_real_settings() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join(".poem")).unwrap();
    std::fs::write(temp.path().join(".poem/settings.json"),json!({"language":"en","permissionMode":"bypassPermissions","api":{"timeout_ms":99000,"retry_count":1,"temperature":null,"proxy_url":"http://127.0.0.1:3000"}}).to_string()).unwrap();
    let direct = poem_config::load_runtime_config_with_user_settings_path(
        temp.path(),
        None,
        Default::default(),
        Default::default(),
        None,
    )
    .unwrap();
    assert_eq!(direct.project.api.timeout_ms, Some(99000));
    assert_eq!(direct.project.api.retry_count, Some(1));
    assert_eq!(direct.project.api.temperature, None);
    assert_eq!(direct.project.permission_mode, "bypassPermissions");
    assert_eq!(direct.project.language, "en-US");
    // Same populated override fields as production send_query after applying a request-only profile.
    let overrides = poem_config::ConfigOverrides {
        model: Some("profile-model".into()),
        provider: Some("openai".into()),
        base_url: Some("https://example.invalid".into()),
        api_key: Some("fixture".into()),
        flag_settings: Some(ProjectConfig {
            api: poem_config::ApiConfig {
                max_tokens: Some(4096),
                ..Default::default()
            },
            ..Default::default()
        }),
        ..Default::default()
    };
    let loaded = poem_config::load_runtime_config_with_user_settings_path(
        temp.path(),
        None,
        Default::default(),
        overrides,
        None,
    )
    .unwrap();
    assert_eq!(loaded.project.api.model.as_deref(), Some("profile-model"));
    assert_eq!(loaded.project.api.timeout_ms, Some(300000));
    assert_eq!(loaded.project.api.retry_count, Some(10));
    assert_eq!(loaded.project.api.temperature, Some(1.0));
    assert_eq!(
        loaded.project.permission_mode,
        ProjectConfig::default().permission_mode
    );
    assert_ne!(loaded.project.permission_mode, "bypassPermissions");
    assert_ne!(loaded.project.language, direct.project.language);
    assert_eq!(
        loaded.project.api.proxy_url.as_deref(),
        Some("http://127.0.0.1:3000")
    );
}
#[cfg(any())]
mod prompt_probe {
    use super::*;
    use serde::{Deserialize, Serialize};
    static ITEMS: std::sync::Mutex<Vec<PromptTemplate>> = std::sync::Mutex::new(Vec::new());
    #[derive(Clone, Serialize, Deserialize)]
    struct PromptTemplate {
        id: String,
        name: String,
        category: String,
        content: String,
        description: String,
    }
    type GuiError = String;
    fn prompt_error(_: &str, _: &str, detail: impl Into<String>) -> String {
        detail.into()
    }
    struct Config {
        prompt_templates: Vec<PromptTemplate>,
    }
    fn load_config_internal() -> Config {
        Config {
            prompt_templates: ITEMS.lock().unwrap().clone(),
        }
    }
    fn mutate_gui_items(
        _: &str,
        update: impl FnOnce(&mut Vec<PromptTemplate>),
    ) -> Result<(), String> {
        update(&mut ITEMS.lock().unwrap());
        Ok(())
    }
    include!(concat!(env!("OUT_DIR"), "/round3_prompt_production.rs"));
    #[test]
#[ignore = "Historical round-3 defect reproduction; see round3_repair_regression_20261019"]
    fn s17_default_template_delete_is_noop_and_first_edit_hides_other_defaults() {
        ITEMS.lock().unwrap().clear();
        let defaults = list_prompt_templates();
        let count = defaults.len();
        assert!(count > 1);
        delete_prompt_template(defaults[0].id.clone()).unwrap();
        assert_eq!(list_prompt_templates().len(), count);
        let mut edited = defaults[0].clone();
        edited.content = "fixture-edited".into();
        save_prompt_template(edited.clone()).unwrap();
        assert_eq!(list_prompt_templates().len(), 1);
        delete_prompt_template(edited.id).unwrap();
        assert_eq!(list_prompt_templates().len(), count);
    }
}
#[cfg(any())]
mod permission_probe {
    use super::*;
    type GuiError = String;
    #[derive(Clone)]
    struct PermissionRequest {
        request_id: String,
        tool_name: String,
        parameters: serde_json::Value,
        permission_updates_json: Option<String>,
    }
    #[derive(Clone)]
    struct PermissionResponse {
        decision: String,
        edited_rule: Option<String>,
    }
    #[derive(Clone)]
    struct PendingPermissionSnapshot {
        request: PermissionRequest,
    }
    struct PendingPermission {
        request: PermissionRequest,
        session_id: Option<String>,
        response_tx: std::sync::mpsc::Sender<PermissionResponse>,
    }
    static PENDING_PERMISSIONS: parking_lot::Mutex<Vec<PendingPermission>> =
        parking_lot::Mutex::new(Vec::new());
    fn pending_permission_request(id: &str) -> Option<PendingPermissionSnapshot> {
        PENDING_PERMISSIONS
            .lock()
            .iter()
            .find(|p| p.request.request_id == id)
            .map(|p| PendingPermissionSnapshot {
                request: p.request.clone(),
            })
    }
    fn permission_error(_: &str, _: &str, detail: impl Into<String>) -> String {
        detail.into()
    }
    fn persist_permission_updates_json_if_supported(_: &str) -> Result<bool, String> {
        panic!("suggestion persistence is outside this probe")
    }
    fn permission_update_destinations(_: Option<&str>) -> Vec<String> {
        panic!("suggestion persistence is outside this probe")
    }
    fn persist_always_allow_rule_for_request(
        _: &PermissionRequest,
        _: Option<&str>,
    ) -> Result<bool, String> {
        Ok(true)
    }
    mod poem_cli {
        pub mod sandbox_permissions {
            pub fn normalize_sandbox_host(_: &str) -> String {
                panic!("WebFetch is outside this Bash probe")
            }
        }
    }
    include!(concat!(env!("OUT_DIR"), "/round3_permission_production.rs"));
    #[test]
#[ignore = "Historical round-3 defect reproduction; see round3_repair_regression_20261019"]
    fn s13_always_allow_batch_releases_other_session_and_case_distinct_bash_command() {
        let request = |id: &str, command: &str| PermissionRequest {
            request_id: id.into(),
            tool_name: "Bash".into(),
            parameters: json!({"command":command}),
            permission_updates_json: None,
        };
        let a = request("request-A", "cat Secrets.txt");
        let b = request("request-B", "cat secrets.txt");
        assert!(same_terminal_command_request(&a, &b));
        let (a_tx, a_rx) = std::sync::mpsc::channel();
        let (b_tx, b_rx) = std::sync::mpsc::channel();
        let mut pending = PENDING_PERMISSIONS.lock();
        pending.clear();
        pending.push(PendingPermission {
            request: a,
            session_id: Some("workspace-A-session".into()),
            response_tx: a_tx,
        });
        pending.push(PendingPermission {
            request: b,
            session_id: Some("workspace-B-session".into()),
            response_tx: b_tx,
        });
        drop(pending);
        let ids = handle_permission_response(
            "request-A".into(),
            PermissionResponse {
                decision: "always_allow".into(),
                edited_rule: None,
            },
        )
        .unwrap();
        assert_eq!(ids.len(), 2);
        assert_eq!(a_rx.try_recv().unwrap().decision, "always_allow");
        assert_eq!(b_rx.try_recv().unwrap().decision, "always_allow");
    }
}
