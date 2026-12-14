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
#[ignore = "historical defect assertion; use round4_repair_regression_20261019"]
fn audit_t04_cli_returns_error_after_local_commit_when_other_source_is_corrupt() {
 let temp=tempfile::tempdir().unwrap();std::fs::create_dir_all(temp.path().join(".poem")).unwrap();
 std::fs::write(temp.path().join(".poem/settings.json"),"{broken").unwrap();
 let mut c=context(temp.path().into());let result=cli_config::set_config_with_source(&mut c,"theme".into(),"light".into(),Some("local"));
 assert!(result.is_err());let local:serde_json::Value=serde_json::from_slice(&std::fs::read(temp.path().join(".poem/settings.local.json")).unwrap()).unwrap();assert_eq!(local["theme"],"light");
}
