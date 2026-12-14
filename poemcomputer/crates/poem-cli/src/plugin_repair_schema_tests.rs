use super::*;
use crate::plugin_group_transaction::PayloadFingerprint;
fn package(root: &Path, id: &str, version: &str) {
    fs::create_dir(root).unwrap();
    fs::write(
        root.join("plugin.json"),
        encode(&serde_json::json!({"name":id,"version":version})).unwrap(),
    )
    .unwrap();
}
fn lock(root: &Path) -> File {
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join(".plugin-store.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    lock
}
#[test]
fn journals_without_settings_bind_current_aliases_and_legacy_enabled_arrays() {
    for (group, legacy_array) in [(false, false), (false, true), (true, false), (true, true)] {
        let temp = tempfile::tempdir().unwrap();
        let root = checked(temp.path()).unwrap();
        let lock = lock(&root);
        fs::create_dir(root.join(".transactions")).unwrap();
        let staging = root.join(".install-fresh");
        package(&staging, "fresh@market", "1.0.0");
        let payload = PayloadFingerprint::capture(&staging).unwrap();
        let config = root.join("settings.json");
        let transaction_id = uuid::Uuid::new_v4().to_string();
        let (name, journal) = if group {
            (
                format!("group-{transaction_id}.json"),
                serde_json::json!({"version":1,"transaction_id":transaction_id,"store":root,"phase":"Prepared","plan_sha256":"a".repeat(64),"entries":[{"id":"fresh@market","target":"fresh","staging":".install-fresh","recovery":format!("group-{transaction_id}-0"),"failed":format!("failed-group-{transaction_id}-0"),"old":null,"new":payload}],"index_before":null,"index_before_sha256":null,"index_after_sha256":"b".repeat(64),"settings":null}),
            )
        } else {
            (
                format!("{transaction_id}.json"),
                serde_json::json!({"version":3,"target":root.join("fresh"),"staging":staging,"recovery":root.join(".trash/original"),"old_fingerprint":null,"new_fingerprint":payload.content_sha256,"config":null,"index":null,"index_digest":null}),
            )
        };
        let journal = encode(&journal).unwrap();
        fs::write(root.join(".transactions").join(&name), &journal).unwrap();
        let enabled = if legacy_array {
            serde_json::json!(["fresh"])
        } else {
            serde_json::json!({"fresh":["PRIVATE_COMPONENT/path.md"]})
        };
        fs::write(
            &config,
            encode(&serde_json::json!({"apiKey":"UNRELATED_PRIVATE_KEY","enabledPlugins":enabled}))
                .unwrap(),
        )
        .unwrap();
        let bad = preview::preview_with_held_lock(&root, &root, Some(&config), &lock);
        assert!(
            !bad.current_state_consistent,
            "uninstalled alias was enabled: group={group} array={legacy_array}"
        );
        assert!(bad.records[0].settings_revisions.contains_key("fresh"));
        assert!(bad.records[0].settings_membership.is_some());
        let serialized = encode(&bad).unwrap();
        assert!(!String::from_utf8(serialized).unwrap().contains("PRIVATE_"));
        fs::write(
            &config,
            br#"{"apiKey":"UNRELATED_PRIVATE_KEY","enabledPlugins":{}}"#,
        )
        .unwrap();
        let empty = preview::preview_with_held_lock(&root, &root, Some(&config), &lock);
        assert!(empty.current_state_consistent, "{empty:?}");
        let bytes = br#"{"apiKey":"UNRELATED_PRIVATE_KEY","enabledPlugins":{"fresh":false}}"#;
        fs::write(&config, bytes).unwrap();
        assert!(
            stage_with_held_lock(
                &root,
                &root,
                Some(&config),
                empty.review_token.as_ref().unwrap(),
                &lock
            )
            .is_err()
        );
        assert!(!root.join(".repair-evidence").exists());
        let ready = preview::preview_with_held_lock(&root, &root, Some(&config), &lock);
        assert!(ready.current_state_consistent, "{ready:?}");
        assert_ne!(empty.review_token, ready.review_token);
        let fence = stage_with_held_lock(
            &root,
            &root,
            Some(&config),
            ready.review_token.as_ref().unwrap(),
            &lock,
        )
        .unwrap();
        let settings = read(
            &fence.evidence_directory(&root).join("settings.json"),
            MAX_STAGE,
        )
        .unwrap();
        assert!(
            !String::from_utf8(settings)
                .unwrap()
                .contains("UNRELATED_PRIVATE_KEY")
        );
        plugin_repair_fence::create_with_held_lock(&root, &root, &lock, &fence).unwrap();
        complete_with_held_lock(
            &root,
            &root,
            Some(&config),
            &fence,
            &fence.review_token,
            &lock,
        )
        .unwrap();
        assert_eq!(fs::read(&config).unwrap(), bytes);
        assert!(!root.join("fresh").exists());
        assert!(staging.exists());
    }
}
#[test]
fn legacy_v2_unpublished_install_stays_uninstalled_and_dangling_index_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let root = checked(temp.path()).unwrap();
    let lock = lock(&root);
    fs::create_dir(root.join(".transactions")).unwrap();
    let staging = root.join(".install-fresh");
    package(&staging, "fresh", "1.0.0");
    let fingerprint = crate::plugin::plugin_content_fingerprint(&staging).unwrap();
    let config = root.join("settings.json");
    let settings = br#"{"enabledPlugins":{"fresh":false}}"#;
    fs::write(&config, settings).unwrap();
    let target = root.join("fresh");
    let name = format!("{}.json", uuid::Uuid::new_v4());
    let journal=encode(&serde_json::json!({"version":2,"target":target,"staging":staging,"recovery":root.join(".trash/original"),"old_fingerprint":null,"new_fingerprint":fingerprint,"config":{"path":config,"id":"fresh","previous":null},"index":null,"index_digest":null})).unwrap();
    fs::write(root.join(".transactions").join(&name), &journal).unwrap();
    fs::write(
        root.join("installed_plugins.json"),
        encode(
            &serde_json::json!({"plugins":{"fresh":[{"installPath":target,"version":"1.0.0"}]}}),
        )
        .unwrap(),
    )
    .unwrap();
    let bad = preview::preview_with_held_lock(&root, &root, Some(&config), &lock);
    assert!(!bad.current_state_consistent);
    assert!(bad.records.iter().any(|r| {
        r.reasons
            .iter()
            .any(|reason| reason == "current_index_references_missing_package")
    }));
    fs::remove_file(root.join("installed_plugins.json")).unwrap();
    let plan = preview::preview_with_held_lock(&root, &root, Some(&config), &lock);
    assert!(plan.current_state_consistent, "{plan:?}");
    let fence = stage_with_held_lock(
        &root,
        &root,
        Some(&config),
        plan.review_token.as_ref().unwrap(),
        &lock,
    )
    .unwrap();
    plugin_repair_fence::create_with_held_lock(&root, &root, &lock, &fence).unwrap();
    complete_with_held_lock(
        &root,
        &root,
        Some(&config),
        &fence,
        &fence.review_token,
        &lock,
    )
    .unwrap();
    assert!(!target.exists());
    assert!(!root.join("installed_plugins.json").exists());
    assert_eq!(fs::read(&config).unwrap(), settings);
    assert_eq!(
        crate::plugin::plugin_content_fingerprint(&staging).unwrap(),
        fingerprint
    );
    assert_eq!(
        read(
            &fence.evidence_directory(&root).join("journals").join(name),
            MAX_STAGE
        )
        .unwrap(),
        journal
    );
}
#[test]
fn legacy_group_prepared_committed_and_mixed_layouts_preserve_current_packages() {
    for (phase, forward, mixed, fresh) in [
        ("Prepared", false, false, false),
        ("Prepared", true, false, false),
        ("Committed", true, false, false),
        ("Committed", false, false, false),
        ("Prepared", false, true, false),
        ("Prepared", false, false, true),
        ("Committed", false, false, true),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = checked(temp.path()).unwrap();
        let lock = lock(&root);
        fs::create_dir(root.join(".transactions")).unwrap();
        fs::create_dir(root.join(".trash")).unwrap();
        let transaction_id = uuid::Uuid::new_v4().to_string();
        let mut entries = Vec::new();
        let mut index = serde_json::Map::new();
        let mut before = Vec::new();
        for (number, id) in ["one", "two"].into_iter().enumerate() {
            let target = root.join(id);
            let staging = root.join(format!(".install-{id}"));
            let recovery_name = format!("group-{transaction_id}-{number}");
            let recovery = root.join(".trash").join(&recovery_name);
            let old = if fresh {
                None
            } else {
                package(&target, id, "1.0.0");
                Some(PayloadFingerprint::capture(&target).unwrap())
            };
            package(&staging, id, "2.0.0");
            let new = PayloadFingerprint::capture(&staging).unwrap();
            let current_forward = if mixed && number == 1 {
                !forward
            } else {
                forward
            };
            if current_forward {
                if target.exists() {
                    fs::rename(&target, &recovery).unwrap();
                }
                fs::rename(&staging, &target).unwrap();
            }
            if target.exists() {
                index.insert(id.into(),serde_json::json!([{"installPath":target,"version":if current_forward{"2.0.0"}else{"1.0.0"}}]));
            }
            entries.push(serde_json::json!({"id":id,"target":id,"staging":format!(".install-{id}"),"recovery":recovery_name,"failed":format!("failed-group-{transaction_id}-{number}"),"old":old,"new":new}));
            for path in [target, staging, recovery] {
                let fingerprint = if path.exists() {
                    Some(PayloadFingerprint::capture(&path).unwrap())
                } else {
                    None
                };
                before.push((path, fingerprint));
            }
        }
        let index_bytes = if index.is_empty() {
            None
        } else {
            Some(encode(&serde_json::json!({"plugins":index})).unwrap())
        };
        if let Some(bytes) = &index_bytes {
            fs::write(root.join("installed_plugins.json"), bytes).unwrap();
        }
        let name = format!("group-{transaction_id}.json");
        let journal=encode(&serde_json::json!({"version":1,"transaction_id":transaction_id,"store":root,"phase":phase,"plan_sha256":"a".repeat(64),"entries":entries,"index_before":null,"index_before_sha256":null,"index_after_sha256":"b".repeat(64),"settings":null})).unwrap();
        fs::write(root.join(".transactions").join(&name), &journal).unwrap();
        let plan = preview::preview_with_held_lock(&root, &root, None, &lock);
        let ready = !mixed && (phase != "Committed" || forward);
        assert_eq!(
            plan.current_state_consistent, ready,
            "phase={phase} forward={forward} mixed={mixed} fresh={fresh}: {plan:?}"
        );
        if ready {
            let fence = stage_with_held_lock(
                &root,
                &root,
                None,
                plan.review_token.as_ref().unwrap(),
                &lock,
            )
            .unwrap();
            plugin_repair_fence::create_with_held_lock(&root, &root, &lock, &fence).unwrap();
            complete_with_held_lock(&root, &root, None, &fence, &fence.review_token, &lock)
                .unwrap();
            assert_eq!(
                read(
                    &fence.evidence_directory(&root).join("journals").join(&name),
                    MAX_STAGE
                )
                .unwrap(),
                journal
            );
            assert!(!crate::plugin::plugin_store_recovery_pending(&root));
        } else {
            assert!(
                stage_with_held_lock(
                    &root,
                    &root,
                    None,
                    plan.review_token.as_deref().unwrap_or("invalid"),
                    &lock
                )
                .is_err()
            );
            assert!(!root.join(".repair-evidence").exists());
            assert_eq!(
                fs::read(root.join(".transactions").join(&name)).unwrap(),
                journal
            );
        }
        assert_eq!(
            fs::read(root.join("installed_plugins.json")).ok(),
            index_bytes
        );
        for (path, expected) in before {
            assert_eq!(path.exists(), expected.is_some());
            if let Some(expected) = expected {
                assert_eq!(PayloadFingerprint::capture(&path).unwrap(), expected);
            }
        }
    }
}
