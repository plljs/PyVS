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
fn audit_t04_cli_returns_error_after_local_commit_when_other_source_is_corrupt() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join(".poem")).unwrap();
    std::fs::write(temp.path().join(".poem/settings.json"), "{broken").unwrap();
    let mut c = context(temp.path().into());
    let result =
        cli_config::set_config_with_source(&mut c, "theme".into(), "light".into(), Some("local"));
    assert!(
        result
            .as_ref()
            .unwrap()
            .contains("committed, runtime reload failed")
    );
    let local: serde_json::Value = serde_json::from_slice(
        &std::fs::read(temp.path().join(".poem/settings.local.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(local["theme"], "light");
}

mod profiles {
    mod poem_api {
        pub const MAX_PROVIDER_MAX_TOKENS: usize = 393_216;
    }
    use serde::{Deserialize, Serialize};
    use std::{collections::HashMap, fs, path::PathBuf};
    static PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    static API_PROFILE_WRITES: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn api_profiles_path() -> PathBuf {
        PATH.get().unwrap().clone()
    }
    include!(concat!(env!("OUT_DIR"), "/round4_profiles_production.rs"));
    #[test]
    fn explicit_null_survives_and_case_distinct_model_ids_roundtrip() {
        let temp = tempfile::tempdir().unwrap();
        PATH.set(temp.path().join("profiles.json")).unwrap();
        let mut profile = ApiProfile {
            name: "fixture".into(),
            base_url: "https://example.invalid".into(),
            api_key: "fixture".into(),
            provider: "openai".into(),
            model: "modela".into(),
            models: vec!["ModelA".into(), "modela".into()],
            max_tokens: 8192,
            temperature: Some(0.7),
            ..Default::default()
        };
        profile
            .model_settings
            .insert("modela".into(), ApiModelSettings::default());
        let saved = save_api_profile(profile).unwrap();
        assert_eq!(saved.model_settings["modela"].temperature, None);
        assert_eq!(saved.models, vec!["ModelA", "modela"]);
        let read = read_api_profiles().unwrap();
        assert_eq!(read[0].models, saved.models);
        assert_eq!(read[0].model_settings["modela"].temperature, None);
        let legacy = ApiProfile {
            id: saved.id.clone(),
            model_settings: HashMap::new(),
            ..saved
        };
        let migrated = save_api_profile(legacy).unwrap();
        assert_eq!(migrated.model_settings["modela"].temperature, Some(0.7));
    }
}

mod mcp_desired {
    use std::sync::atomic::{AtomicBool, Ordering};
    #[derive(Clone)]
    struct GuiState;
    #[derive(Clone)]
    struct State<'a, T>(&'a T);
    static ENABLED: AtomicBool = AtomicBool::new(true);
    mod config {
        use super::*;
        pub fn toggle_skill(_: String, _: bool, _: State<'_, GuiState>) -> Result<(), String> {
            unreachable!()
        }
        pub fn toggle_plugin(_: String, _: bool, _: State<'_, GuiState>) -> Result<(), String> {
            unreachable!()
        }
        pub fn set_mcp_server_enabled(
            _: String,
            enabled: bool,
            _: State<'_, GuiState>,
        ) -> Result<Vec<()>, String> {
            ENABLED.store(enabled, Ordering::SeqCst);
            Ok(vec![])
        }
    }
    mod command {
        use super::*;
        struct Item {
            kind: String,
            id: String,
            runtime_id: String,
            toggle_supported: bool,
            enabled: bool,
            children: Vec<Item>,
        }
        struct Catalog {
            items: Vec<Item>,
        }
        async fn list_plugin_catalog(_: State<'_, GuiState>) -> Result<Catalog, String> {
            tokio::task::yield_now().await;
            Ok(Catalog {
                items: vec![Item {
                    kind: "mcp".into(),
                    id: "fixture".into(),
                    runtime_id: "fixture".into(),
                    toggle_supported: true,
                    enabled: true,
                    children: vec![],
                }],
            })
        }
        include!(concat!(
            env!("OUT_DIR"),
            "/round4_mcp_desired_production.rs"
        ));
        #[tokio::test]
        async fn simultaneous_duplicate_disable_requests_keep_desired_state() {
            let state = GuiState;
            let (a, b) = tokio::join!(
                set_plugin_enabled("mcp".into(), "fixture".into(), false, State(&state)),
                set_plugin_enabled("mcp".into(), "fixture".into(), false, State(&state))
            );
            a.unwrap();
            b.unwrap();
            assert!(!ENABLED.load(Ordering::SeqCst));
        }
    }
}
