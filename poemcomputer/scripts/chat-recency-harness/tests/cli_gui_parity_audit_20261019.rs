use chat_recency_regression::session::SessionHandler;
use poem_config::{ProjectConfig, settings_patch};
use serde_json::{Value, json};

#[test]
#[ignore = "Historical defect reproduction; repaired behavior is tested in cli_gui_consistency_repair_20261019"]
fn f01_gui_api_patch_makes_cli_config_set_and_gui_raw_permissions_parser_fail() {
    let temp=tempfile::tempdir().unwrap(); let path=temp.path().join("settings.local.json");
    let mut root=json!({"permissions":{"deny":["Bash(*)"]}});
    settings_patch::apply(&mut root,&json!({"model":"fixture-model"})).unwrap();
    std::fs::write(&path,root.to_string()).unwrap();
    assert!(poem_config::loader::read_legacy_settings_config_file(&path).is_ok());
    let err=ProjectConfig::parse_legacy_json_sample(&root.to_string()).unwrap_err();
    assert!(err.to_string().contains("language"));
    let err=poem_config::commands::config_set(&path,"theme","light").unwrap_err();
    assert!(err.to_string().contains("language"));
}

#[test]
#[ignore = "Historical defect reproduction; repaired behavior is tested in cli_gui_consistency_repair_20261019"]
fn f02_explicit_null_api_setting_does_not_clear_shared_runtime_inheritance() {
    let temp=tempfile::tempdir().unwrap(); let path=temp.path().join("settings.local.json");
    let mut root=json!({});settings_patch::apply(&mut root,&json!({"temperature":null})).unwrap();
    std::fs::write(&path,root.to_string()).unwrap();
    let base=ProjectConfig::parse_legacy_json_sample(r#"{"language":"zh-CN","api":{"temperature":0.7}}"#).unwrap();
    let overlay=poem_config::loader::read_legacy_settings_config_file(&path).unwrap();
    assert!(settings_patch::extract(&root)["temperature"].is_null());
    assert_eq!(base.merge(&overlay).api.temperature,Some(0.7));
}

#[test]
#[ignore = "Historical defect reproduction; repaired behavior is tested in cli_gui_consistency_repair_20261019"]
fn f03_cli_and_gui_theme_writers_accept_different_values() {
    let temp=tempfile::tempdir().unwrap();let path=temp.path().join("settings.json");
    poem_config::commands::config_set(&path,"theme","dark-daltonized").unwrap();
    assert!(settings_patch::apply(&mut json!({}),&json!({"theme":"dark-daltonized"})).is_err());
    assert!(settings_patch::apply(&mut json!({}),&json!({"theme":"system"})).is_ok());
    assert!(poem_config::commands::config_set(&path,"theme","system").is_err());
}

#[test]
#[ignore = "Historical defect reproduction; repaired behavior is tested in cli_gui_consistency_repair_20261019"]
fn f04_bom_and_empty_overlays_are_accepted_by_cli_but_rejected_by_gui_json_reader() {
    let temp=tempfile::tempdir().unwrap();let path=temp.path().join("settings.json");
    for source in ["\u{feff}{\"theme\":\"dark\"}"," \r\n"] {
        std::fs::write(&path,source).unwrap();
        assert!(poem_config::loader::read_legacy_settings_config_file(&path).is_ok());
        assert!(serde_json::from_str::<Value>(source).is_err());
    }
}

#[test]
#[ignore = "Historical defect reproduction; repaired behavior is tested in cli_gui_consistency_repair_20261019"]
fn f17_empty_child_poem_directory_makes_first_save_hide_parent_settings() {
    let temp=tempfile::tempdir().unwrap(); let root=temp.path();let child=root.join("child");
    std::fs::create_dir_all(root.join(".poem")).unwrap();std::fs::create_dir_all(child.join(".poem")).unwrap();
    let parent=root.join(".poem/settings.json");std::fs::write(&parent,r#"{"memoryMode":"memos"}"#).unwrap();
    let before=poem_config::loader::discover_legacy_settings_files(&child);
    assert_eq!(before[0].1,parent);
    let target=poem_config::loader::local_settings_file_path(&child);
    assert_eq!(target,child.join(".poem/settings.local.json"));
    std::fs::write(&target,r#"{"theme":"light"}"#).unwrap();
    let after=poem_config::loader::discover_legacy_settings_files(&child);
    assert_eq!(after.len(),1);assert_eq!(after[0].1,target);
}

#[test]
#[ignore = "Historical defect reproduction; repaired behavior is tested in cli_gui_consistency_repair_20261019"]
fn f13_delete_failure_has_already_removed_chat_transcript() {
    let temp=tempfile::tempdir().unwrap();let workspace=temp.path().join("workspace");std::fs::create_dir_all(&workspace).unwrap();
    let handler=SessionHandler::new(temp.path().join("gui"));handler.set_poemai_working_directory(&workspace);
    let session=handler.create_session(Some("fixture".into()),Some(workspace.display().to_string())).unwrap();
    let state=poem_config::cache_migration::workspace_state_directory(&workspace);
    std::fs::write(state.join("memory.sqlite"),"fixture invalid sqlite").unwrap();
    let result=handler.delete_session(&session.id);assert!(result.is_err());
    assert!(!state.join("sessions").join(&session.id).join("transcript.poemai.txt").exists());
}

#[test]
#[ignore = "Historical defect reproduction; repaired behavior is tested in cli_gui_consistency_repair_20261019"]
fn f14_duplicate_chat_reappears_after_successful_delete() {
    let temp=tempfile::tempdir().unwrap();let a=temp.path().join("a");let b=temp.path().join("b");
    std::fs::create_dir_all(&a).unwrap();std::fs::create_dir_all(&b).unwrap();
    let handler=SessionHandler::new(temp.path().join("gui"));handler.set_poemai_working_directory(&a);
    let session=handler.create_session(Some("fixture".into()),Some(a.display().to_string())).unwrap();
    let ar=poem_config::cache_migration::workspace_state_directory(&a).join("sessions");
    let br=poem_config::cache_migration::workspace_state_directory(&b).join("sessions");
    std::fs::create_dir_all(br.join(&session.id)).unwrap();
    std::fs::copy(ar.join(&session.id).join("transcript.poemai.txt"),br.join(&session.id).join("transcript.poemai.txt")).unwrap();
    poem_session::root_registry::register(&br).unwrap();
    handler.delete_session(&session.id).unwrap();
    assert!(handler.list_sessions_across_workspaces().iter().any(|entry|entry.id==session.id));
}

#[test]
#[ignore = "Historical defect reproduction; repaired behavior is tested in cli_gui_consistency_repair_20261019"]
fn f15_legacy_gui_working_directory_alias_is_invisible_to_editable_extractor() {
    let root=json!({"gui":{"workingDirectory":"D:/fixture/legacy"}});
    assert!(settings_patch::extract(&root).get("working_directory").is_none());
}
#[test]
#[ignore = "Historical defect reproduction; repaired behavior is tested in cli_gui_consistency_repair_20261019"]
fn f19_sandbox_reset_patch_preserves_old_unsafe_and_nested_fields() {
    let mut root=json!({"sandbox":{"enabled":false,"allowUnsandboxedCommands":true,"failIfUnavailable":false,"network":{"allowedDomains":["fixture.invalid"]}}});
    settings_patch::apply(&mut root,&json!({"sandbox":{"enabled":true}})).unwrap();
    assert_eq!(root["sandbox"]["allowUnsandboxedCommands"],true);
    assert_eq!(root["sandbox"]["failIfUnavailable"],false);
    assert_eq!(root["sandbox"]["network"]["allowedDomains"][0],"fixture.invalid");
}
