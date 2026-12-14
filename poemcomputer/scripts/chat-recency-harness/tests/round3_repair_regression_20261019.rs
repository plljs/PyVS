//! Positive repair regressions against extracted production CLI and GUI functions.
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
fn readonly_get_succeeds_and_reset_is_rejected_without_mutation() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(".poem/settings.local.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, json!({"language":"en"}).to_string()).unwrap();
    let mut c = context(temp.path().into());
    c.allow_write = false;
    let before = std::fs::read(&path).unwrap();
    assert!(cli_config::render_config_get(&c, "language").is_ok());
    assert!(matches!(
        cli_config::reset_config_with_source(&mut c, "language", None),
        Err(CliError::PermissionDenied)
    ));
    assert_eq!(std::fs::read(path).unwrap(), before);
}
#[test]
fn auto_save_uses_local_layer_and_leaves_auxiliary_mcp_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(".mcp.json");
    let before = json!({"mcpServers":{}}).to_string();
    std::fs::write(&path, &before).unwrap();
    let mut c = context(temp.path().into());
    c.runtime_config.loaded_files.push(path.clone());
    cli_config::set_config_with_source(&mut c, "theme".into(), "light".into(), None).unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), before);
    assert!(temp.path().join(".poem/settings.local.json").is_file());
    assert_eq!(c.runtime_config.project.theme.as_deref(), Some("light"));
}
#[test]
fn auto_first_save_has_a_path_and_honors_source_filter() {
    let temp = tempfile::tempdir().unwrap();
    let mut c = context(temp.path().into());
    assert_eq!(
        cli_config::get_config_path_for_source(&c, None).unwrap(),
        temp.path().join(".poem/settings.local.json")
    );
    c.runtime_config.setting_source_filter = Some(vec![]);
    assert!(cli_config::get_config_path_for_source(&c, None).is_err());
    assert!(cli_config::get_config_path_for_source(&c, Some("local")).is_err());
}
#[test]
fn commit_rebuilds_inherited_values_and_generic_memory_keys() {
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path().join("workspace");
    std::fs::create_dir_all(work.join(".poem")).unwrap();
    let user = temp.path().join("user.json");
    let local = work.join(".poem/settings.local.json");
    std::fs::write(&user, json!({"api":{"model":"user-model"}}).to_string()).unwrap();
    std::fs::write(
        &local,
        json!({"api":{"model":"local-model"},"memoryMode":"native"}).to_string(),
    )
    .unwrap();
    let load = || {
        poem_config::load_runtime_config_with_user_settings_path(
            &work,
            None,
            Default::default(),
            Default::default(),
            Some(user.clone()),
        )
        .unwrap()
    };
    let mut c = context(work.clone());
    c.runtime_config = load();
    cli_config::set_config_with_source(&mut c, "model".into(), "new-user".into(), Some("user"))
        .unwrap();
    assert_eq!(
        c.runtime_config.project.api.model.as_deref(),
        Some("local-model")
    );
    cli_config::reset_config_with_source(&mut c, "model", Some("local")).unwrap();
    assert_eq!(
        c.runtime_config.project.api.model.as_deref(),
        Some("new-user")
    );
    cli_config::set_config_with_source(&mut c, "memoryMode".into(), "memos".into(), None).unwrap();
    assert_eq!(c.runtime_config.project.legacy_extra["memoryMode"], "memos");
    assert_eq!(c.runtime_config.project.api.model, load().project.api.model);
}
#[test]
fn reload_preserves_explicit_model_override() {
    let temp = tempfile::tempdir().unwrap();
    let mut c = context(temp.path().into());
    c.runtime_config_overrides.model = Some("request-model".into());
    cli_config::set_config_with_source(&mut c, "model".into(), "disk-model".into(), None).unwrap();
    assert_eq!(
        c.runtime_config.project.api.model.as_deref(),
        Some("request-model")
    );
}
#[test]
fn project_reset_does_not_invalidate_partial_project_overlay() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(".poemrc.json");
    std::fs::write(
        &path,
        json!({"language":"en","api":{"model":"project-model"}}).to_string(),
    )
    .unwrap();
    let mut c = context(temp.path().into());
    cli_config::reset_config_with_source(&mut c, "language", Some("project")).unwrap();
    assert_eq!(
        c.runtime_config.project.api.model.as_deref(),
        Some("project-model")
    );
    assert_eq!(
        c.runtime_config.project.language,
        ProjectConfig::default().language
    );
}
mod commands {
    pub mod config {
        use serde::Serialize;
        use std::{fs, path::PathBuf};
        thread_local! {static PATH:std::cell::RefCell<PathBuf>=std::cell::RefCell::new(PathBuf::new());}
        pub fn set_path(path: PathBuf) {
            PATH.with(|value| *value.borrow_mut() = path);
        }
        fn get_config_path() -> PathBuf {
            PATH.with(|value| value.borrow().clone())
        }
        #[derive(Default)]
        pub struct AppConfig {
            pub api_key: String,
            pub base_url: String,
            pub provider: String,
            pub model: String,
            pub max_tokens: u32,
            pub temperature: Option<f64>,
            pub top_p: Option<f64>,
            pub timeout_ms: Option<u64>,
            pub retry_count: Option<u32>,
            pub retry_interval_ms: Option<u64>,
            pub proxy_url: Option<String>,
            pub input_price_per_million: Option<f64>,
            pub output_price_per_million: Option<f64>,
        }
        include!(concat!(
            env!("OUT_DIR"),
            "/round3_collections_production.rs"
        ));
    }
    pub mod prompts {
        use super::config::{mutate_gui_items, read_gui_items};
        use poem_i18n::t_with_params;
        use serde::{Deserialize, Serialize};
        type GuiError = String;
        fn prompt_error(_: &str, _: &str, detail: impl Into<String>) -> String {
            detail.into()
        }
        #[derive(Clone, Serialize, Deserialize)]
        pub struct PromptTemplate {
            pub id: String,
            pub name: String,
            pub category: String,
            pub content: String,
            pub description: String,
        }
        include!(concat!(env!("OUT_DIR"), "/round3_prompt_production.rs"));
    }
}
mod query_probe {
    include!(concat!(
        env!("OUT_DIR"),
        "/round3_query_overrides_production.rs"
    ));
}
#[test]
fn real_query_override_builder_preserves_policy_clears_and_transport() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join(".poem")).unwrap();
    std::fs::write(temp.path().join(".poem/settings.json"),json!({"language":"en","permissionMode":"bypassPermissions","api":{"timeout_ms":99000,"retry_count":1,"temperature":0.8}}).to_string()).unwrap();
    let config = commands::config::AppConfig {
        api_key: "fixture".into(),
        base_url: "https://example.invalid".into(),
        provider: "openai".into(),
        model: "profile-model".into(),
        max_tokens: 4096,
        timeout_ms: Some(12000),
        retry_count: Some(3),
        retry_interval_ms: Some(20),
        proxy_url: Some("http://127.0.0.1:3333".into()),
        ..Default::default()
    };
    let overrides = query_probe::query_config_overrides(&config, Some(64000)).unwrap();
    let loaded = poem_config::load_runtime_config_with_user_settings_path(
        temp.path(),
        None,
        Default::default(),
        overrides,
        None,
    )
    .unwrap();
    assert_eq!(loaded.project.permission_mode, "bypassPermissions");
    assert_eq!(loaded.project.language, "en-US");
    assert_eq!(loaded.project.api.timeout_ms, Some(12000));
    assert_eq!(loaded.project.api.retry_count, Some(3));
    assert_eq!(loaded.project.api.temperature, None);
    assert_eq!(loaded.project.api.context_window, Some(64000));
    assert_eq!(loaded.project.api.proxy_url, config.proxy_url);
}
#[test]
fn template_first_edit_delete_and_empty_collection_roundtrip_real_file() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    commands::config::set_path(file.clone());
    let defaults = commands::prompts::list_prompt_templates().unwrap();
    let count = defaults.len();
    assert!(count > 1);
    let mut edited = defaults[0].clone();
    edited.content = "fixture-edited".into();
    commands::prompts::save_prompt_template(edited.clone()).unwrap();
    assert_eq!(
        commands::prompts::list_prompt_templates().unwrap().len(),
        count
    );
    commands::prompts::delete_prompt_template(edited.id).unwrap();
    assert_eq!(
        commands::prompts::list_prompt_templates().unwrap().len(),
        count - 1
    );
    for item in commands::prompts::list_prompt_templates().unwrap() {
        commands::prompts::delete_prompt_template(item.id).unwrap();
    }
    assert!(
        commands::prompts::list_prompt_templates()
            .unwrap()
            .is_empty()
    );
    assert!(
        commands::prompts::list_prompt_templates()
            .unwrap()
            .is_empty()
    );
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    assert_eq!(raw["gui"]["prompt_templates"], json!([]));
}
mod permission_probe {
    use super::*;
    type GuiError = String;
    #[derive(Clone)]
    struct PermissionRequest {
        request_id: String,
        tool_name: String,
        parameters: serde_json::Value,
        permission_updates_json: Option<String>,
        supported_decisions: Vec<String>,
    }
    #[derive(Clone)]
    struct PermissionResponse {
        decision: String,
        edited_rule: Option<String>,
    }
    struct PendingPermission {
        request: PermissionRequest,
        session_id: Option<String>,
        working_directory: PathBuf,
        config_overrides: poem_config::ConfigOverrides,
        response_tx: std::sync::mpsc::Sender<PermissionResponse>,
    }
    #[derive(Clone)]
    struct Snapshot {
        request: PermissionRequest,
    }
    static PENDING_PERMISSIONS: parking_lot::Mutex<Vec<PendingPermission>> =
        parking_lot::Mutex::new(Vec::new());
    static WRITES: parking_lot::Mutex<Vec<(PathBuf, serde_json::Value)>> =
        parking_lot::Mutex::new(Vec::new());
    fn pending_permission_request(id: &str) -> Option<Snapshot> {
        PENDING_PERMISSIONS
            .lock()
            .iter()
            .find(|p| p.request.request_id == id)
            .map(|p| Snapshot {
                request: p.request.clone(),
            })
    }
    fn permission_error(_: &str, _: &str, detail: impl Into<String>) -> String {
        detail.into()
    }
    fn persist_permission_updates_for_context(
        path: &std::path::Path,
        _: &poem_config::ConfigOverrides,
        updates: &str,
    ) -> Result<bool, String> {
        WRITES
            .lock()
            .push((path.into(), serde_json::from_str(updates).unwrap()));
        Ok(true)
    }
    fn permission_update_destinations(_: Option<&str>) -> Vec<String> {
        vec!["localSettings".into()]
    }
    mod poem_cli {
        pub mod sandbox_permissions {
            pub fn normalize_sandbox_host(_: &str) -> String {
                panic!("not part of Bash probe")
            }
        }
    }
    include!(concat!(env!("OUT_DIR"), "/round3_permission_production.rs"));
    #[test]
    fn approval_uses_captured_workspace_and_does_not_release_other_pending_requests() {
        let request = |id: &str, command: &str| PermissionRequest {
            request_id: id.into(),
            tool_name: "Bash".into(),
            parameters: json!({"command":command}),
            permission_updates_json: None,
            supported_decisions: vec!["always_allow".into(), "allow".into()],
        };
        let a = request("A", "cat Secrets.txt");
        let b = request("B", "cat secrets.txt");
        assert!(!same_terminal_command_request(&a, &b));
        let (a_tx, a_rx) = std::sync::mpsc::channel();
        let (b_tx, b_rx) = std::sync::mpsc::channel();
        let mut pending = PENDING_PERMISSIONS.lock();
        pending.clear();
        pending.push(PendingPermission {
            request: a,
            session_id: Some("A-session".into()),
            working_directory: PathBuf::from("captured-A"),
            config_overrides: Default::default(),
            response_tx: a_tx,
        });
        pending.push(PendingPermission {
            request: b,
            session_id: Some("B-session".into()),
            working_directory: PathBuf::from("captured-B"),
            config_overrides: Default::default(),
            response_tx: b_tx,
        });
        drop(pending);
        WRITES.lock().clear();
        let ids = handle_permission_response(
            "A".into(),
            PermissionResponse {
                decision: "always_allow".into(),
                edited_rule: None,
            },
        )
        .unwrap();
        assert_eq!(ids, vec!["A"]);
        assert_eq!(a_rx.try_recv().unwrap().decision, "always_allow");
        assert!(b_rx.try_recv().is_err());
        let writes = WRITES.lock();
        assert_eq!(writes[0].0, PathBuf::from("captured-A"));
        assert_eq!(writes[0].1[0]["destination"], "localSettings");
        drop(writes);
        assert_eq!(PENDING_PERMISSIONS.lock().len(), 1);
        PENDING_PERMISSIONS.lock().clear();
    }
}

mod rule_sources {
    use std::{collections::BTreeMap, path::Path};
    mod poem_gui_core {
        pub mod query {
            pub fn cli_env_config_from_process() -> poem_config::EnvConfig {
                Default::default()
            }
        }
    }
    include!(concat!(
        env!("OUT_DIR"),
        "/round3_rule_sources_production.rs"
    ));
    #[test]
    fn inherited_deny_is_readonly_and_shadowed_local_allow_is_preserved() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join(".poem")).unwrap();
        std::fs::write(
            temp.path().join(".poem/settings.json"),
            r#"{"permissions":{"deny":["Round3UniqueTool"]}}"#,
        )
        .unwrap();
        std::fs::write(
            temp.path().join(".poem/settings.local.json"),
            r#"{"permissions":{"allow":["Round3UniqueTool","Round3LocalTool"]}}"#,
        )
        .unwrap();
        let rules = editable_permission_rules_for_workspace(temp.path()).unwrap();
        assert!(rules.iter().any(|r| r.rule.tool_name == "Round3UniqueTool"
            && r.rule.behavior == "deny"
            && r.inherited));
        assert!(rules.iter().any(|r| r.rule.tool_name == "Round3UniqueTool"
            && r.rule.behavior == "allow"
            && !r.inherited));
        assert!(
            rules
                .iter()
                .any(|r| r.rule.tool_name == "Round3LocalTool" && !r.inherited)
        );
    }
}
