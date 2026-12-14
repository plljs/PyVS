use chat_recency_regression::session::SessionHandler;
use poem_config::{ProjectConfig, settings_patch};
use serde_json::json;
fn parse(value: serde_json::Value) -> ProjectConfig {
    poem_config::loader::project_from_settings_overlay(&value).unwrap()
}
#[test]
fn inherited_vector_validation_persists_only_changed_leaves() {
    let base = json!({"memory_vector":{"endpoint":"https://example.invalid","collection":"fixture","dimensions":3,"apiKey":"old"}});
    let mut local = json!({"memoryVector":{"collection":"local"},"unrelated":42});
    settings_patch::apply_with_base(
        &mut local,
        &json!({"memory_vector":{"apiKey":"new"}}),
        &base,
    )
    .unwrap();
    assert_eq!(
        local,
        json!({"memoryVector":{"collection":"local","apiKey":"new"},"unrelated":42})
    );
    let before = local.clone();
    assert!(
        settings_patch::apply_with_base(
            &mut local,
            &json!({"memory_vector":{"dimensions":0}}),
            &base
        )
        .is_err()
    );
    assert_eq!(local, before);
}
#[test]
fn sandbox_reset_removes_marker_and_restores_inheritance() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("local.json");
    let mut root = json!({});
    settings_patch::apply(&mut root, &json!({"sandbox":{"enabled":false}})).unwrap();
    std::fs::write(&path, root.to_string()).unwrap();
    poem_config::commands::config_reset(&path, "sandbox").unwrap();
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(raw.get("sandboxPolicyReplacement").is_none());
    let base =
        parse(json!({"sandbox":{"enabled":true,"network":{"allowedDomains":["fixture.invalid"]}}}));
    assert_eq!(base.merge(&parse(raw)).sandbox, base.sandbox);
    assert_eq!(
        base.merge(&parse(json!({"sandboxPolicyReplacement":true})))
            .sandbox,
        base.sandbox
    );
}
#[test]
fn memory_directory_clear_survives_grouping_and_later_concrete_override() {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old");
    let new = temp.path().join("new");
    let base = parse(json!({"autoMemoryDirectory":old}));
    let mut root = json!({});
    settings_patch::apply(&mut root, &json!({"native_memory_directory":null})).unwrap();
    let clear = parse(root).merge(&parse(json!({"theme":"light"})));
    assert_eq!(base.merge(&clear).memory.auto_memory_directory, None);
    let concrete = clear.merge(&parse(json!({"autoMemoryDirectory":new})));
    assert_eq!(
        base.merge(&concrete).memory.auto_memory_directory,
        Some(new)
    );
    assert_eq!(
        base.merge(&parse(json!({}))).memory.auto_memory_directory,
        Some(old)
    );
}
#[test]
fn creation_and_compatibility_selection_share_a_logical_clock() {
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path().join("workspace");
    std::fs::create_dir_all(&work).unwrap();
    let h = SessionHandler::new(temp.path().join("gui"));
    h.set_poemai_working_directory(&work);
    let a = h
        .create_session(Some("A".into()), Some(work.display().to_string()))
        .unwrap();
    let stale = h.reserve_selection_revision();
    let b = h
        .create_session(Some("B".into()), Some(work.display().to_string()))
        .unwrap();
    assert!(
        !h.activate_loaded_session_if_newer(&a, stale, || panic!("old request changed workspace"))
    );
    assert_eq!(h.get_current_session().unwrap().id, b.id);
    let current = h.reserve_selection_revision();
    assert!(current > stale);
    assert!(h.activate_loaded_session_if_newer(&a, current, || {}));
    assert!(!h.activate_loaded_session_if_newer(&b, 1_000_500, || {}));
    let next = h.reserve_selection_revision();
    assert_eq!(next, current + 1);
    assert!(h.activate_loaded_session_if_newer(&b, next, || {}));
}
#[test]
fn late_creation_is_persisted_without_stealing_newer_selection() {
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path().join("workspace");
    std::fs::create_dir_all(&work).unwrap();
    let h = SessionHandler::new(temp.path().join("gui"));
    h.set_poemai_working_directory(&work);
    let stale = h.reserve_selection_revision();
    let current = h
        .create_session(None, Some(work.display().to_string()))
        .unwrap();
    let old = h
        .create_session_with_revision(None, Some(work.display().to_string()), stale)
        .unwrap();
    assert!(h.get_session(&old.id).is_some());
    assert_eq!(h.get_current_session().unwrap().id, current.id);
}
#[test]
fn marketplace_url_validation_is_atomic_and_normalizes_clears() {
    let mut root = json!({"theme":"dark"});
    let before = root.clone();
    for url in [
        "ftp://example.invalid",
        "garbage",
        "https://",
        "http://example.invalid",
    ] {
        assert!(
            settings_patch::apply(
                &mut root,
                &json!({"theme":"light","plugin_marketplace_url":url})
            )
            .is_err()
        );
        assert_eq!(root, before);
    }
    settings_patch::apply(
        &mut root,
        &json!({"plugin_marketplace_url":"  https://example.invalid/api/  "}),
    )
    .unwrap();
    assert_eq!(root["pluginMarketplaceUrl"], "https://example.invalid/api");
    settings_patch::apply(&mut root, &json!({"plugin_marketplace_url":"  "})).unwrap();
    assert!(root["pluginMarketplaceUrl"].is_null());
}

#[test]
fn child_workspace_permission_target_matches_shared_local_settings_root() {
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().join("project");
    let child = parent.join("child");
    std::fs::create_dir_all(parent.join(".poem")).unwrap();
    std::fs::create_dir_all(&child).unwrap();
    std::fs::write(
        parent.join(".poem/settings.json"),
        json!({"permissions":{"deny":["Bash(danger *)"]}}).to_string(),
    )
    .unwrap();
    let user = temp.path().join("user.json");
    std::fs::write(&user, json!({"theme":"dark"}).to_string()).unwrap();
    let original = std::fs::read(&user).unwrap();
    let load = || {
        poem_config::load_runtime_config_with_user_settings_path(
            &child,
            None,
            poem_config::EnvConfig::default(),
            Default::default(),
            Some(user.clone()),
        )
        .unwrap()
    };
    let target = poem_config::permission_persistence_for_source(
        &load(),
        poem_config::PermissionSettingsSource::LocalSettings,
    )
    .unwrap();
    assert_eq!(
        target.path(),
        poem_config::loader::editable_local_settings_path(&child)
    );
    assert_eq!(target.path(), parent.join(".poem/settings.local.json"));
    target
        .replace_rule_set(poem_config::PermissionRuleSet::new(
            vec!["Read".into()],
            vec![],
            vec![],
        ))
        .unwrap();
    assert_eq!(std::fs::read(&user).unwrap(), original);
    let effective = load();
    assert!(effective.project.permissions.allow.contains(&"Read".into()));
    assert!(
        effective
            .project
            .permissions
            .deny
            .contains(&"Bash(danger *)".into())
    );
}
#[test]
fn partial_vector_patch_survives_disk_reload_with_inherited_configuration() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    std::fs::create_dir_all(workspace.join(".poem")).unwrap();
    let user = temp.path().join("user.json");
    let inherited = json!({"memoryVector":{"endpoint":"https://example.invalid","collection":"fixture","dimensions":3,"apiKey":"old"}});
    std::fs::write(&user, inherited.to_string()).unwrap();
    let local = workspace.join(".poem/settings.local.json");
    poem_config::commands::mutate_json_config_atomic(&local, |object| {
        let mut value = serde_json::Value::Object(object.clone());
        settings_patch::apply_with_base(
            &mut value,
            &json!({"memory_vector":{"apiKey":"new"}}),
            &settings_patch::extract(&inherited),
        )
        .unwrap();
        *object = value.as_object().unwrap().clone();
        Ok(())
    })
    .unwrap();
    let resolved = poem_config::load_runtime_config_with_user_settings_path(
        &workspace,
        None,
        poem_config::EnvConfig::default(),
        Default::default(),
        Some(user.clone()),
    )
    .unwrap();
    let vector =
        poem_config::memory_vector::parse(&resolved.project.legacy_extra["memoryVector"]).unwrap();
    assert_eq!(vector.api_key.as_deref(), Some("new"));
    assert_eq!(vector.dimensions, 3);
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(local).unwrap()).unwrap();
    assert_eq!(saved, json!({"memoryVector":{"apiKey":"new"}}));
}
#[test]
fn deleted_session_cannot_be_reactivated_with_a_current_ticket() {
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path().join("workspace");
    std::fs::create_dir_all(&work).unwrap();
    let h = SessionHandler::new(temp.path().join("gui"));
    h.set_poemai_working_directory(&work);
    let session = h
        .create_session(None, Some(work.display().to_string()))
        .unwrap();
    h.delete_session(&session.id).unwrap();
    let ticket = h.reserve_selection_revision();
    assert!(
        !h.activate_loaded_session_if_newer(&session, ticket, || panic!(
            "deleted session changed workspace"
        ))
    );
    assert!(h.get_current_session().is_none());
    assert!(h.clear_selection_if_current(ticket));
    assert!(!h.clear_selection_if_current(ticket - 1));
}

