//! Current production helper bodies; isolated configuration boundaries and temporary files.
mod cache {
    use std::path::PathBuf;
    pub struct GuiState;
    pub struct State<'a, T>(&'a T);
    pub struct PoemaiCacheSummary;
    fn inspect_poemai_cache_for_root(_: PathBuf) -> Result<PoemaiCacheSummary, String> {
        panic!("invalid target must not inspect any fallback directory")
    }
    include!(concat!(env!("OUT_DIR"), "/round5_cache_production.rs"));
    #[test]
    fn explicit_session_error_is_returned_without_fallback_inspection() {
        let state = GuiState;
        assert!(inspect_poemai_cache(Some("missing".into()), State(&state)).is_err());
    }
}
mod commands {
    pub mod config {
        pub struct Config {
            pub working_directory: String,
        }
        pub fn try_effective_config_for_session(
            _: Option<&str>,
            _: &crate::cache::State<'_, crate::cache::GuiState>,
        ) -> Result<Config, String> {
            Err("target session settings unavailable".into())
        }
    }
}
use plans::runtime;
mod plans {
    use poem_protocol::SessionId;
    use poem_session::LegacyResumeMetadata;
    use std::{collections::HashMap, fs, io::ErrorKind, path::PathBuf};
    #[derive(Debug)]
    enum CliError {
        Config { reason: String },
    }
    struct CliContext {
        config: HashMap<String, String>,
        path: PathBuf,
        fail_write: bool,
    }
    pub(crate) mod runtime {
        use super::*;
        pub(crate) fn session_plan_file_path_for_runtime(
            context: &CliContext,
            _: &SessionId,
        ) -> Result<PathBuf, CliError> {
            Ok(context.path.clone())
        }
    }
    fn atomic_write_text(path: &std::path::Path, text: &str) -> Result<(), String> {
        if path.file_name().unwrap() == "write-fails" {
            return Err("injected write failure".into());
        }
        poem_session::atomic_write_text(path, text).map_err(|e| e.to_string())
    }
    include!(concat!(env!("OUT_DIR"), "/round5_plan_production.rs"));
    #[test]
    fn plan_read_and_write_errors_remain_observable_and_success_is_durable() {
        let temp = tempfile::tempdir().unwrap();
        let id = SessionId::new("round5-plan").unwrap();
        let metadata = LegacyResumeMetadata {
            recovered_plan_content: Some("recover this plan".into()),
            ..Default::default()
        };
        let mut context = CliContext {
            config: HashMap::from([("environmentKind".into(), "byoc".into())]),
            path: temp.path().to_path_buf(),
            fail_write: false,
        };
        assert!(recover_legacy_resume_plan_file_if_remote(&context, &id, &metadata).is_err());
        context.path = temp.path().join("write-fails");
        assert!(recover_legacy_resume_plan_file_if_remote(&context, &id, &metadata).is_err());
        context.path = temp.path().join("plan.md");
        recover_legacy_resume_plan_file_if_remote(&context, &id, &metadata).unwrap();
        assert_eq!(
            fs::read_to_string(&context.path).unwrap(),
            "recover this plan"
        );
    }
}
