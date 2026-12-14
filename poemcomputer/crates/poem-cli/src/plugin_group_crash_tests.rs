//! Real process termination deliberately skips Drop and releases OS locks only
//! through process teardown. All durable state is confined to the parent tempdir.
use super::*;

const IDS: [&str; 3] = ["one", "two", "fresh"];

fn initialize(root: &Path) {
    for id in IDS {
        if id != "fresh" {
            fs::create_dir(root.join(id)).unwrap();
            fs::write(root.join(id).join("payload.txt"), format!("old-{id}")).unwrap();
        }
        fs::create_dir(root.join(format!(".install-{id}"))).unwrap();
        fs::write(
            root.join(format!(".install-{id}")).join("payload.txt"),
            format!("new-{id}"),
        )
        .unwrap();
    }
    fs::write(root.join(INDEX), b"old-index").unwrap();
    poem_config::commands::mutate_json_config_atomic(&root.join("settings.json"), |object| {
        object.insert("theme".into(), "preserved".into());
        object.insert(
            "enabledPlugins".into(),
            serde_json::json!({"one":false,"two":true,"unrelated":true}),
        );
        Ok(())
    })
    .unwrap();
}

fn crash_child(root: &Path, phase: &str, recovering: bool) {
    let fixture = if recovering {
        "plugin_group_transaction::crash_tests::group_recovery_crash_process_fixture"
    } else {
        "plugin_group_transaction::crash_tests::group_crash_process_fixture"
    };
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", fixture, "--nocapture"])
        .env("POEM_GROUP_CRASH_ROOT", root)
        .env("POEM_GROUP_CRASH_PHASE", phase)
        .env("POEM_CONFIG_DIR", root.join("isolated-config"))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("Crash fixture timed out at {phase}, recovering={recovering}");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(86),
        "phase={phase}, recovering={recovering}; stdout={}; stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_consistent(root: &Path, committed: bool, phase: &str) {
    for id in ["one", "two"] {
        assert_eq!(
            fs::read_to_string(root.join(id).join("payload.txt")).unwrap(),
            format!("{}-{id}", if committed { "new" } else { "old" }),
            "phase={phase}"
        );
    }
    if committed {
        assert_eq!(
            fs::read_to_string(root.join("fresh/payload.txt")).unwrap(),
            "new-fresh"
        );
    } else {
        assert!(!root.join("fresh").exists(), "phase={phase}");
    }
    assert_eq!(
        fs::read(root.join(INDEX)).unwrap(),
        if committed {
            b"new-index"
        } else {
            b"old-index"
        },
        "phase={phase}"
    );
    let settings: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("settings.json")).unwrap()).unwrap();
    assert_eq!(settings["theme"], "preserved");
    assert_eq!(settings["enabledPlugins"]["unrelated"], true);
    assert_eq!(
        settings["enabledPlugins"]["one"], committed,
        "phase={phase}"
    );
    assert_eq!(
        settings["enabledPlugins"]["two"], !committed,
        "phase={phase}"
    );
    assert_eq!(
        settings["enabledPlugins"].get("fresh"),
        if committed {
            Some(&serde_json::Value::Bool(true))
        } else {
            None
        },
        "phase={phase}"
    );
    assert!(!has_group_journal(root).unwrap(), "phase={phase}");
}

fn changes(root: &Path) -> Vec<PackageChange> {
    IDS.into_iter()
        .map(|id| {
            let target = root.join(id);
            PackageChange {
                id: id.into(),
                target_name: id.into(),
                staging_name: format!(".install-{id}"),
                expected_old: target
                    .exists()
                    .then(|| PayloadFingerprint::capture(&target).unwrap()),
                expected_new: PayloadFingerprint::capture(&root.join(format!(".install-{id}")))
                    .unwrap(),
            }
        })
        .collect()
}

#[test]
fn group_crash_process_fixture() {
    let Some(root) = std::env::var_os("POEM_GROUP_CRASH_ROOT") else {
        return;
    };
    let root = fs::canonicalize(PathBuf::from(root)).unwrap();
    let settings = root.join("settings.json");
    let lease = GroupStoreLock::acquire(&root).unwrap();
    let ids = IDS.map(str::to_string);
    let mut guard = SettingsGuard::lock(&settings, &ids).unwrap();
    let before = guard.snapshots().unwrap();
    let next = guard
        .prepare(&BTreeMap::from([
            ("one".into(), Some(true.into())),
            ("two".into(), Some(false.into())),
            ("fresh".into(), Some(true.into())),
        ]))
        .unwrap();
    let mut journal = GroupJournal::prepare(
        &lease,
        &"a".repeat(64),
        &changes(&root),
        Some(&hash(b"old-index")),
        b"new-index",
        Some((&guard, next.clone())),
    )
    .unwrap();
    journal.publish_packages(Some(&guard)).unwrap();
    journal.publish_index(b"new-index", Some(&guard)).unwrap();
    guard
        .publish_prepared(&before, &next, || {
            crash_checkpoint(&root, "settings-version-written");
            Ok(())
        })
        .unwrap();
    crash_checkpoint(&root, "settings-written");
    journal.mark_committed(Some(&guard)).unwrap();
    panic!("Requested crash checkpoint was not reached");
}

#[test]
fn group_recovery_crash_process_fixture() {
    let Some(root) = std::env::var_os("POEM_GROUP_CRASH_ROOT") else {
        return;
    };
    let root = fs::canonicalize(PathBuf::from(root)).unwrap();
    let settings = root.join("settings.json");
    let lease = GroupStoreLock::acquire_recovery(&root).unwrap();
    let journal = GroupJournal::open_pending(&lease, Some(&settings))
        .unwrap()
        .unwrap();
    let mut guard = SettingsGuard::lock(&settings, &IDS.map(str::to_string)).unwrap();
    journal.recover(Some(&mut guard)).unwrap();
    panic!("Requested recovery crash checkpoint was not reached");
}

#[test]
fn real_process_crashes_recover_packages_index_and_settings_at_eleven_boundaries() {
    for phase in [
        "prepared",
        "old-moved-0",
        "new-moved-0",
        "old-moved-1",
        "new-moved-1",
        "new-moved-2",
        "index-version-written",
        "index-written",
        "settings-version-written",
        "settings-written",
        "committed",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        initialize(root);
        let settings = root.join("settings.json");
        crash_child(root, phase, false);
        assert!(has_group_journal(root).unwrap(), "phase={phase}");
        // Acquisition and reopening occur only after process exit: this verifies
        // recovery from disk, rather than an in-memory journal being dropped.
        let lease = GroupStoreLock::acquire_recovery(root).unwrap();
        let journal = GroupJournal::open_pending(&lease, Some(&settings))
            .unwrap()
            .unwrap();
        let committed = phase == "committed";
        assert_eq!(journal.is_committed(), committed, "phase={phase}");
        let mut guard = SettingsGuard::lock(&settings, &IDS.map(str::to_string)).unwrap();
        journal.recover(Some(&mut guard)).unwrap();
        drop(guard);
        drop(lease);
        assert_consistent(root, committed, phase);
    }
}

#[test]
fn real_process_crashes_during_recovery_remain_idempotent_at_ten_boundaries() {
    for (forward, recovery) in [
        ("settings-written", "rollback-new-quarantined-2"),
        ("settings-written", "rollback-new-quarantined-1"),
        ("settings-written", "rollback-old-restored-1"),
        ("prepared", "rollback-stage-quarantined-2"),
        ("settings-written", "rollback-index-version-restored"),
        ("settings-written", "rollback-index-restored"),
        ("settings-written", "rollback-settings-prepared"),
        ("settings-written", "rollback-settings-version-restored"),
        ("settings-written", "rollback-settings-values-restored"),
        ("committed", "committed-cleaned"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        initialize(root);
        crash_child(root, forward, false);
        crash_child(root, recovery, true);
        let committed = forward == "committed";
        // The third process lifetime takes fresh OS leases and reads only the
        // persisted journal. A committed cleanup may already have removed it.
        let settings = root.join("settings.json");
        let lease = GroupStoreLock::acquire_recovery(root).unwrap();
        match GroupJournal::open_pending(&lease, Some(&settings)).unwrap() {
            Some(journal) => {
                assert!(!committed, "Committed cleanup left a journal");
                let mut guard = SettingsGuard::lock(&settings, &IDS.map(str::to_string)).unwrap();
                journal.recover(Some(&mut guard)).unwrap();
            }
            None => assert!(
                committed,
                "Prepared rollback unexpectedly discarded recovery evidence"
            ),
        }
        drop(lease);
        assert_consistent(root, committed, recovery);
    }
}
