use chat_recency_regression::session::SessionHandler;
use poem_config::{settings_patch,ProjectConfig};
use serde_json::json;
fn parse(value:serde_json::Value)->ProjectConfig{poem_config::loader::project_from_settings_overlay(&value).unwrap()}
#[test]
#[ignore = "Historical negative reproduction; see round2_repair_regression_20261019"]
fn r01_default_workspace_api_overrides_replace_target_workspace_model(){
 let temp=tempfile::tempdir().unwrap();let a=temp.path().join("a");let b=temp.path().join("b");
 for (workspace,model) in [(&a,"model-A"),(&b,"model-B")] {
  std::fs::create_dir_all(workspace.join(".poem")).unwrap();std::fs::write(workspace.join(".poem/settings.json"),json!({"api":{"provider":"openai","model":model,"base_url":"https://example.invalid","api_key":"fixture-only"}}).to_string()).unwrap();
 }
 let load=|workspace:&std::path::Path,overrides|poem_config::load_runtime_config_with_user_settings_path(workspace,None,poem_config::EnvConfig::default(),overrides,None).unwrap();
 let default=load(&a,Default::default());let direct=load(&b,Default::default());
 let gui=load(&b,poem_config::ConfigOverrides{model:default.project.api.model.clone(),provider:default.project.api.provider.clone(),api_key:default.project.api.api_key.clone(),base_url:default.project.api.base_url.clone(),..Default::default()});
 assert_eq!(direct.project.api.model.as_deref(),Some("model-B"));assert_eq!(gui.project.api.model.as_deref(),Some("model-A"));
}
#[test]
#[ignore = "Historical negative reproduction; see round2_repair_regression_20261019"]
fn r02_cross_layer_vector_patch_is_rejected_without_inherited_required_fields(){
 let complete=json!({"endpoint":"https://example.invalid","collection":"fixture","dimensions":3,"apiKey":"old"});
 assert!(poem_config::memory_vector::parse(&complete).is_ok());
 let mut local=json!({});let error=settings_patch::apply(&mut local,&json!({"memory_vector":{"apiKey":"new"}})).unwrap_err();assert!(error.contains("memoryVector"));
 let mut effective=json!({"memoryVector":complete});settings_patch::apply(&mut effective,&json!({"memory_vector":{"apiKey":"new"}})).unwrap();
}
#[test]
#[ignore = "Historical negative reproduction; see round2_repair_regression_20261019"]
fn r03_cli_sandbox_reset_leaves_replacement_marker_and_discards_inherited_policy(){
 let temp=tempfile::tempdir().unwrap();let path=temp.path().join("settings.local.json");let mut root=json!({});
 settings_patch::apply(&mut root,&json!({"sandbox":{"enabled":true}})).unwrap();std::fs::write(&path,root.to_string()).unwrap();
 poem_config::commands::config_reset(&path,"sandbox").unwrap();
 let raw:serde_json::Value=serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();assert_eq!(raw["sandboxPolicyReplacement"],true);assert!(raw.get("sandbox").is_none());
 let base=parse(json!({"sandbox":{"enabled":true,"failIfUnavailable":true,"network":{"allowedDomains":["fixture.invalid"]}}}));let overlay=parse(raw.clone());
 assert!(base.merge(&overlay).sandbox.is_none());
 let mut display=json!({"sandbox":base.sandbox});settings_patch::merge_overlay(&mut display,&raw);assert!(display["sandbox"].is_object());
}
#[test]
#[ignore = "Historical negative reproduction; see round2_repair_regression_20261019"]
fn r04_native_directory_null_does_not_clear_inherited_directory(){
 let temp=tempfile::tempdir().unwrap();let old=temp.path().join("old");
 let base=parse(json!({"autoMemoryDirectory":old}));let mut root=json!({});settings_patch::apply(&mut root,&json!({"native_memory_directory":null})).unwrap();
 assert!(settings_patch::extract(&root)["native_memory_directory"].is_null());assert_eq!(base.merge(&parse(root)).memory.auto_memory_directory,Some(old));
}
#[test]
#[ignore = "Historical negative reproduction; see round2_repair_regression_20261019"]
fn r07_creation_does_not_advance_backend_selection_gate(){
 let temp=tempfile::tempdir().unwrap();let workspace=temp.path().join("workspace");std::fs::create_dir_all(&workspace).unwrap();let h=SessionHandler::new(temp.path().join("gui"));h.set_poemai_working_directory(&workspace);
 let old=h.create_session(Some("old".into()),Some(workspace.display().to_string())).unwrap();let new=h.create_session(Some("new".into()),Some(workspace.display().to_string())).unwrap();
 assert_eq!(h.get_current_session().unwrap().id,new.id);assert!(h.activate_loaded_session_if_newer(&old,1,||{}));assert_eq!(h.get_current_session().unwrap().id,old.id);
}
#[test]
#[ignore = "Historical negative reproduction; see round2_repair_regression_20261019"]
fn r08_backend_microseconds_can_reject_newer_frontend_millisecond_ticket(){
 let temp=tempfile::tempdir().unwrap();let workspace=temp.path().join("workspace");std::fs::create_dir_all(&workspace).unwrap();let h=SessionHandler::new(temp.path().join("gui"));h.set_poemai_working_directory(&workspace);
 let a=h.create_session(Some("A".into()),Some(workspace.display().to_string())).unwrap();let b=h.create_session(Some("B".into()),Some(workspace.display().to_string())).unwrap();
 assert!(h.activate_loaded_session_if_newer(&a,1_000_500,||{})); // legacy request at 1000.500 ms
 assert!(!h.activate_loaded_session_if_newer(&b,1_000_000,||{})); // later UI request in same millisecond
 assert_eq!(h.get_current_session().unwrap().id,a.id);
}
#[test]
#[ignore = "Historical negative reproduction; see round2_repair_regression_20261019"]
fn r12_invalid_marketplace_url_is_accepted_by_settings_patch(){
 let mut root=json!({});settings_patch::apply(&mut root,&json!({"plugin_marketplace_url":"ftp://example.invalid"})).unwrap();assert_eq!(root["pluginMarketplaceUrl"],"ftp://example.invalid");
}
