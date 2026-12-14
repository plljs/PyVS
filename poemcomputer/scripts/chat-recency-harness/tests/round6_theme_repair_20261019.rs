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

mod theme {
    use super::*;
    use settings_path::{map_config_error,writable_user_settings_path};
    use poem_config::commands::{CommandOutput,persist_legacy_theme_field};
    include!(concat!(env!("OUT_DIR"),"/round6_theme_production.rs"));
}
#[test]
fn theme_commit_respects_local_precedence_and_reloads_effective_value() {
    let temp=tempfile::tempdir().unwrap();let work=temp.path().join("workspace");
    std::fs::create_dir_all(work.join(".poem")).unwrap();
    let user=temp.path().join("user.json");std::fs::write(&user,r#"{"theme":"dark"}"#).unwrap();
    std::fs::write(work.join(".poem/settings.local.json"),r#"{"theme":"dark"}"#).unwrap();
    let mut c=context(work.clone());
    c.runtime_config=poem_config::load_runtime_config_with_user_settings_path(&work,None,Default::default(),Default::default(),Some(user.clone())).unwrap();
    theme::render_theme(&mut c,Some("light")).unwrap();
    assert_eq!(c.runtime_config.project.theme.as_deref(),Some("dark"));
    assert_eq!(serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(user).unwrap()).unwrap()["theme"],"light");
}
