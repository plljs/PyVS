use chat_recency_regression::session::{SessionHandler,normalize_default_work_root};
use std::{fs,path::PathBuf};
mod poem_gui_core { pub use chat_recency_regression::session; }
static SETTINGS: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
fn get_config_path()->PathBuf { SETTINGS.get().unwrap().clone() }
include!(concat!(env!("OUT_DIR"),"/workspace_default_production.rs"));

#[test]
fn default_path_patch_survives_reload_and_creates_separate_session_directories() {
 let temp=tempfile::tempdir().unwrap();let work=temp.path().join("configured work");let settings=temp.path().join("settings.json");
 SETTINGS.set(settings.clone()).unwrap();
 let mut root=serde_json::json!({"unknown":{"keep":true}});
 poem_config::settings_patch::apply(&mut root,&serde_json::json!({"default_work_directory":work})).unwrap();
 fs::write(&settings,serde_json::to_vec(&root).unwrap()).unwrap();
 assert_eq!(root["gui"]["default_work_directory"],work.display().to_string());assert_eq!(root["unknown"]["keep"],true);
 let saved=read_default_work_directory().unwrap();assert_eq!(PathBuf::from(&saved),work);
 let h=SessionHandler::new(temp.path().join("gui"));
 let a=h.create_session_with_work_root(None,None,h.reserve_selection_revision(),Some(&saved)).unwrap();
 let b=h.create_session_with_work_root(None,Some("  ".into()),h.reserve_selection_revision(),Some(&saved)).unwrap();
 assert_eq!(PathBuf::from(a.working_directory.as_ref().unwrap()),work.join(&a.id));
 assert_eq!(PathBuf::from(b.working_directory.as_ref().unwrap()),work.join(&b.id));
 assert_ne!(a.working_directory,b.working_directory);assert!(work.join(&a.id).is_dir());assert!(work.join(&b.id).is_dir());
 let fresh=SessionHandler::new(temp.path().join("gui"));
 assert_eq!(fresh.get_session(&a.id).unwrap().working_directory,a.working_directory);
 assert_eq!(fresh.get_session(&b.id).unwrap().working_directory,b.working_directory);
 let project=temp.path().join("explicit project");let c=h.create_session_with_work_root(None,Some(project.display().to_string()),h.reserve_selection_revision(),Some(&saved)).unwrap();
 assert_eq!(PathBuf::from(c.working_directory.unwrap()),project);assert!(!project.join(c.id).exists());
 fs::write(&settings,r#"{"gui":{"default_work_directory":42}}"#).unwrap();assert!(read_default_work_directory().is_err());
 fs::write(&settings,"{broken").unwrap();assert!(read_default_work_directory().is_err());
}
#[test]
fn default_root_is_home_based_and_relative_configuration_is_rejected() {
 let home=dirs::home_dir().unwrap();assert_eq!(normalize_default_work_root("").unwrap(),home.join("poemai").join("work"));
 assert_eq!(normalize_default_work_root("~/poemai/work").unwrap(),home.join("poemai").join("work"));
 assert_eq!(normalize_default_work_root(r"~\poemai\work").unwrap(),home.join(r"poemai\work"));
 assert!(normalize_default_work_root("relative-work").is_err());
 let temp=tempfile::tempdir().unwrap();let file=temp.path().join("file");fs::write(&file,"x").unwrap();assert!(normalize_default_work_root(&file.display().to_string()).is_err());
 let mut root=serde_json::json!({});assert!(poem_config::settings_patch::apply(&mut root,&serde_json::json!({"default_work_directory":"relative"})).is_err());
}
