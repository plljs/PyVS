use chat_recency_regression::session::SessionHandler;
use poem_config::{ProjectConfig, settings_patch};
use serde_json::json;

#[test]
fn f01_gui_api_patch_is_editable_by_cli_and_preserves_permissions() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("settings.local.json");
    let mut root = json!({"permissions":{"deny":["Bash(*)"]}});
    settings_patch::apply(&mut root, &json!({"model":"fixture-model"})).unwrap();
    std::fs::write(&path, root.to_string()).unwrap();
    assert!(poem_config::loader::read_legacy_settings_config_file(&path).is_ok());
    let parsed = poem_config::loader::project_from_settings_overlay(&root).unwrap();
    assert_eq!(parsed.permissions.deny, vec!["Bash(*)"]);
    poem_config::commands::config_set(&path, "theme", "light").unwrap();
}

#[test]
fn f02_explicit_null_api_setting_clears_shared_runtime_inheritance() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("settings.local.json");
    let mut root = json!({});
    settings_patch::apply(&mut root, &json!({"temperature":null})).unwrap();
    std::fs::write(&path, root.to_string()).unwrap();
    let base = ProjectConfig::parse_legacy_json_sample(
        r#"{"language":"zh-CN","api":{"temperature":0.7}}"#,
    )
    .unwrap();
    let overlay = poem_config::loader::read_legacy_settings_config_file(&path).unwrap();
    assert!(settings_patch::extract(&root)["temperature"].is_null());
    assert_eq!(base.merge(&overlay).api.temperature, None);
}

#[test]
fn f03_cli_and_gui_theme_writers_accept_same_values() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("settings.json");
    for theme in [
        "system",
        "auto",
        "dark",
        "light",
        "dark-daltonized",
        "light-daltonized",
        "dark-ansi",
        "light-ansi",
    ] {
        poem_config::commands::config_set(&path, "theme", theme).unwrap();
        settings_patch::apply(&mut json!({}), &json!({"theme":theme})).unwrap();
    }
}

#[test]
fn f04_bom_and_empty_overlays_are_accepted_by_both_readers() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("settings.json");
    for source in ["\u{feff}{\"theme\":\"dark\"}", " \r\n"] {
        std::fs::write(&path, source).unwrap();
        assert!(poem_config::loader::read_legacy_settings_config_file(&path).is_ok());
        assert!(poem_config::loader::decode_settings_overlay(source).is_ok());
    }
}

#[test]
fn f17_empty_child_poem_directory_preserves_parent_settings_on_first_save() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let child = root.join("child");
    std::fs::create_dir_all(root.join(".poem")).unwrap();
    std::fs::create_dir_all(child.join(".poem")).unwrap();
    let parent = root.join(".poem/settings.json");
    std::fs::write(&parent, r#"{"memoryMode":"memos"}"#).unwrap();
    let before = poem_config::loader::discover_legacy_settings_files(&child);
    assert_eq!(before[0].1, parent);
    let target = poem_config::loader::local_settings_file_path(&child);
    assert_eq!(target, root.join(".poem/settings.local.json"));
    std::fs::write(&target, r#"{"theme":"light"}"#).unwrap();
    let after = poem_config::loader::discover_legacy_settings_files(&child);
    assert_eq!(after.len(), 2);
    assert_eq!(after[0].1, parent);
    assert_eq!(after[1].1, target);
}

#[test]
fn f13_delete_failure_restores_chat_transcript() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let handler = SessionHandler::new(temp.path().join("gui"));
    handler.set_poemai_working_directory(&workspace);
    let session = handler
        .create_session(
            Some("fixture".into()),
            Some(workspace.display().to_string()),
        )
        .unwrap();
    let state = poem_config::cache_migration::workspace_state_directory(&workspace);
    std::fs::write(state.join("memory.sqlite"), "fixture invalid sqlite").unwrap();
    let result = handler.delete_session(&session.id);
    assert!(result.is_err());
    assert!(
        state
            .join("sessions")
            .join(&session.id)
            .join("transcript.poemai.txt")
            .exists()
    );
    assert!(handler.get_session(&session.id).is_some());
}

#[test]
fn f14_duplicate_chat_stays_deleted_without_destroying_backup() {
    let temp = tempfile::tempdir().unwrap();
    let a = temp.path().join("a");
    let b = temp.path().join("b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let handler = SessionHandler::new(temp.path().join("gui"));
    handler.set_poemai_working_directory(&a);
    let session = handler
        .create_session(Some("fixture".into()), Some(a.display().to_string()))
        .unwrap();
    let ar = poem_config::cache_migration::workspace_state_directory(&a).join("sessions");
    let br = poem_config::cache_migration::workspace_state_directory(&b).join("sessions");
    std::fs::create_dir_all(br.join(&session.id)).unwrap();
    std::fs::copy(
        ar.join(&session.id).join("transcript.poemai.txt"),
        br.join(&session.id).join("transcript.poemai.txt"),
    )
    .unwrap();
    poem_session::root_registry::register(&br).unwrap();
    handler.delete_session(&session.id).unwrap();
    assert!(
        !handler
            .list_sessions_across_workspaces()
            .iter()
            .any(|entry| entry.id == session.id)
    );
    assert!(br.join(&session.id).join("transcript.poemai.txt").is_file());
    assert!(handler.get_session(&session.id).is_none());
}

#[test]
fn f15_legacy_gui_working_directory_alias_is_supported_by_editable_extractor() {
    let root = json!({"gui":{"workingDirectory":"D:/fixture/legacy"}});
    assert_eq!(
        settings_patch::extract(&root)["working_directory"],
        "D:/fixture/legacy"
    );
}
#[test]
fn f19_sandbox_reset_patch_removes_old_unsafe_and_nested_fields() {
    let mut root = json!({"sandbox":{"enabled":false,"allowUnsandboxedCommands":true,"failIfUnavailable":false,"network":{"allowedDomains":["fixture.invalid"]}}});
    settings_patch::apply(&mut root, &json!({"sandbox":{"enabled":true}})).unwrap();
    assert_eq!(root["sandbox"], json!({"enabled":true}));
}

#[test]
fn explicitly_imported_backup_restores_a_deleted_session() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let handler = SessionHandler::new(temp.path().join("gui"));
    handler.set_poemai_working_directory(&workspace);
    let session = handler
        .create_session(
            Some("restorable".into()),
            Some(workspace.display().to_string()),
        )
        .unwrap();
    let backup = handler.export_session_bundle(&session.id).unwrap();
    handler.delete_session(&session.id).unwrap();
    assert!(handler.get_session(&session.id).is_none());
    let restored = handler.import_session_bundle(&backup).unwrap();
    assert_eq!(restored.id, session.id);
    assert!(handler.get_session(&session.id).is_some());
}
#[test]
fn sandbox_reset_replaces_inherited_policy_and_deep_overlay_display() {
    let base=poem_config::loader::project_from_settings_overlay(&json!({"sandbox":{"allowUnsandboxedCommands":true,"network":{"allowedDomains":["fixture.invalid"]}}})).unwrap();
    let mut root = json!({});
    settings_patch::apply(&mut root, &json!({"sandbox":{"enabled":true}})).unwrap();
    let overlay = poem_config::loader::project_from_settings_overlay(&root).unwrap();
    assert_eq!(base.merge(&overlay).sandbox, Some(json!({"enabled":true})));
    let mut editable = json!({"sandbox":{"allowUnsandboxedCommands":true}});
    settings_patch::merge_overlay(&mut editable, &root);
    assert_eq!(editable["sandbox"], json!({"enabled":true}));
}
#[test]
fn explicit_api_clear_survives_grouped_overlays_and_can_be_overridden() {
    let parse = |value: &serde_json::Value| {
        poem_config::loader::project_from_settings_overlay(value).unwrap()
    };
    let base = parse(&json!({"api":{"temperature":0.7}}));
    let clear = parse(&json!({"api":{"temperature":null}}));
    let grouped = clear.merge(&parse(&json!({"theme":"light"})));
    assert_eq!(base.merge(&grouped).api.temperature, None);
    assert_eq!(
        base.merge(&grouped)
            .merge(&parse(&json!({"api":{"temperature":0.2}})))
            .api
            .temperature,
        Some(0.2)
    );
}
#[test]
fn bom_and_empty_overlays_remain_editable_after_first_write() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("settings.local.json");
    for source in ["\u{feff}{\"api\":{\"model\":\"old\"}}", " \r\n"] {
        std::fs::write(&path, source).unwrap();
        poem_config::commands::config_set(&path, "theme", "light").unwrap();
        assert_eq!(
            poem_config::loader::read_legacy_settings_config_file(&path)
                .unwrap()
                .theme
                .as_deref(),
            Some("light")
        );
    }
}

#[test]
fn delayed_backend_selection_cannot_revert_newer_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let a = temp.path().join("a");
    let b = temp.path().join("b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let handler = SessionHandler::new(temp.path().join("gui"));
    handler.set_poemai_working_directory(&a);
    let first = handler
        .create_session(Some("A".into()), Some(a.display().to_string()))
        .unwrap();
    let last = handler
        .create_session(Some("B".into()), Some(b.display().to_string()))
        .unwrap();
    let stale = handler.reserve_selection_revision();
    let latest = handler.reserve_selection_revision();
    assert!(
        handler.activate_loaded_session_if_newer(&last, latest, || handler
            .set_poemai_working_directory(&b))
    );
    assert!(
        !handler.activate_loaded_session_if_newer(&first, stale, || panic!(
            "stale selection must not change workspace"
        ))
    );
    assert_eq!(handler.get_current_session().unwrap().id, last.id);
}

#[test]
fn runtime_api_override_supersedes_an_explicit_clear_without_stale_metadata() {
    let mut config =
        poem_config::loader::project_from_settings_overlay(&json!({"api":{"temperature":null}}))
            .unwrap();
    let mut api = poem_config::ApiConfig::default();
    api.temperature = Some(0.3);
    config.apply_api_overlay(&api);
    assert_eq!(
        ProjectConfig::default().merge(&config).api.temperature,
        Some(0.3)
    );
}
