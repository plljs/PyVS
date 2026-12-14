//! Index mutations in these tests use the real management commands. Only the
//! interruption/replayed-journal fixture is injected; no fake index writer is
//! substituted for the public import/remove path under test.
use super::super::*;
use super::*;
use crate::plugin_group_transaction::{
    GroupJournal, GroupStoreLock, PackageChange, PayloadFingerprint,
};

fn source(root: &Path, version: &str, payload: &str) {
    fs::create_dir_all(root).unwrap();
    fs::write(
        root.join("plugin.json"),
        serde_json::json!({"id":"base","version":version,"entry":"index.js","permissions":[]})
            .to_string(),
    )
    .unwrap();
    fs::write(root.join("index.js"), payload).unwrap();
}
fn context(root: &Path) -> CliContext {
    let settings = root.join(".poemrc.json");
    fs::write(&settings, r#"{"language":"en"}"#).unwrap();
    let store = root.join("installed");
    fs::create_dir_all(&store).unwrap();
    let mut context = CliContext::snapshot().with_workspace_root(root);
    context.allow_write = true;
    context.runtime_config = poem_config::ResolvedConfig::new(Default::default(), vec![settings]);
    context
        .config
        .insert("plugins.dir".into(), store.display().to_string());
    context
}
fn imported(root: &Path) -> (CliContext, PathBuf) {
    let mut context = context(root);
    let input = root.join("source");
    source(&input, "1.0.0", "old");
    let store = prepare_plugins_dir(&context).unwrap();
    fs::write(store.join(INDEX),serde_json::json!({"version":2,"plugins":{"base":[{"scope":"user","version":"1.0.0","installPath":input}]}}).to_string()).unwrap();
    render_plugin(&mut context, &["import".into(), "base".into()]).unwrap();
    (context, store)
}
fn pending(root: &Path) -> PathBuf {
    let entries = fs::read_dir(root.join(".transactions"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect::<Vec<_>>();
    assert_eq!(entries.len(), 1);
    entries[0].clone()
}
fn prepare_journal(context: &CliContext, store: &Path, group: bool) -> PathBuf {
    let input = load_plugin_source(&context.workspace_root.join("source")).unwrap();
    let (staging, _) = stage_plugin_copy(&input, store).unwrap();
    if group {
        let lease = GroupStoreLock::acquire(store).unwrap();
        let captured = capture(store).unwrap();
        let change = PackageChange {
            id: "base".into(),
            target_name: "base".into(),
            staging_name: staging.file_name().unwrap().to_string_lossy().into(),
            expected_old: Some(PayloadFingerprint::capture(&store.join("base")).unwrap()),
            expected_new: PayloadFingerprint::capture(&staging).unwrap(),
        };
        let journal = GroupJournal::prepare_with_index_snapshot(
            &lease,
            &"a".repeat(64),
            &[change],
            &captured.state,
            captured.bytes.as_deref().unwrap(),
            None,
        )
        .unwrap();
        drop(journal);
    } else {
        let _lease =
            poem_plugins::persistence::exclusive_lock(&store.join(".plugin-store.lock")).unwrap();
        transaction::Journal::begin(
            store,
            &store.join("base"),
            &recovery_path(store, "base", "aba").unwrap(),
            &staging,
        )
        .unwrap();
    }
    pending(store)
}

#[test]
fn public_remove_import_aba_blocks_replayed_group_and_single_before_package_recovery() {
    for group in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", root.join("profile"));
        let (mut context, store) = imported(root);
        let old = capture(&store).unwrap();
        let payload = PayloadFingerprint::capture(&store.join("base")).unwrap();
        let journal = prepare_journal(&context, &store, group);
        let saved = root.join("interrupted-journal.json");
        // Temporarily remove only the journal fixture so real public commands
        // can complete the cooperating A -> B -> A writes under their OS locks.
        fs::rename(&journal, &saved).unwrap();
        render_plugin(&mut context, &["remove".into(), "base".into()]).unwrap();
        assert_ne!(fs::read(store.join(INDEX)).ok(), old.bytes);
        render_plugin(&mut context, &["import".into(), "base".into()]).unwrap();
        let after = capture(&store).unwrap();
        assert_eq!(
            after.bytes, old.bytes,
            "public ABA must restore identical raw index bytes"
        );
        assert_ne!(after.state.token, old.state.token);
        assert_eq!(
            PayloadFingerprint::capture(&store.join("base")).unwrap(),
            payload
        );
        fs::rename(&saved, &journal).unwrap();
        let evidence = fs::read(&journal).unwrap();
        let error = render_plugin(&mut context, &["recover".into()])
            .unwrap_err()
            .to_string();
        assert!(error.contains("index_ownership_conflict"), "{error}");
        assert_eq!(fs::read(&journal).unwrap(), evidence);
        assert_eq!(capture(&store).unwrap().bytes, old.bytes);
        assert_eq!(
            PayloadFingerprint::capture(&store.join("base")).unwrap(),
            payload
        );
        let report = inspect_plugin_recovery(&context);
        assert!(report.records[0].record_valid);
        assert_eq!(
            report.records[0].error.as_deref(),
            Some("index_ownership_conflict")
        );
    }
}

#[test]
fn legacy_journals_are_diagnosed_unrecoverable_without_modifying_user_data() {
    for group in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", root.join("profile"));
        let (mut context, store) = imported(root);
        let before = capture(&store).unwrap();
        let payload = PayloadFingerprint::capture(&store.join("base")).unwrap();
        let path = prepare_journal(&context, &store, group);
        let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        value["version"] = if group { 1 } else { 3 }.into();
        value.as_object_mut().unwrap().remove("index_ownership");
        fs::write(&path, value.to_string()).unwrap();
        let evidence = fs::read(&path).unwrap();
        let report = inspect_plugin_recovery(&context);
        assert!(!report.records[0].record_valid);
        assert_eq!(
            report.records[0].error.as_deref(),
            Some("legacy_index_ownership_unavailable")
        );
        assert!(
            render_plugin(&mut context, &["recover".into()])
                .unwrap_err()
                .to_string()
                .contains("legacy_index_ownership_unavailable")
        );
        assert_eq!(fs::read(path).unwrap(), evidence);
        assert_eq!(snapshot(&store).unwrap(), before.state);
        assert_eq!(
            PayloadFingerprint::capture(&store.join("base")).unwrap(),
            payload
        );
    }
}

fn crash_child(root: &Path, recover: bool, phase: &str) {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    if recover {
        command
            .args(["--exact", "plugin::tests::recovery_fixture", "--nocapture"])
            .env("POEM_RECOVERY_TX_ROOT", root);
    } else {
        command
            .args([
                "--exact",
                "plugin::tests::interrupted_update_fixture",
                "--nocapture",
            ])
            .env("POEM_PLUGIN_TX_ROOT", root);
    }
    let mut child = command
        .env("POEM_PLUGIN_TX_STOP", phase)
        .env("POEM_CONFIG_DIR", root.join("profile"))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("index crash fixture timed out: {phase}");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(86),
        "{phase}: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn single_index_revision_first_crash_and_recovery_revision_crash_resume_in_fresh_process() {
    for phase in ["index-versioned", "index-written"] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", root.join("profile"));
        let mut context = context(root);
        source(&root.join("source"), "1.0.0", "old");
        render_plugin(
            &mut context,
            &["install".into(), root.join("source").display().to_string()],
        )
        .unwrap();
        let store = prepare_plugins_dir(&context).unwrap();
        let old=serde_json::json!({"version":2,"plugins":{"base":[{"scope":"user","version":"1.0.0","installPath":store.join("base")}]}}).to_string();
        fs::write(store.join(INDEX), old.as_bytes()).unwrap();
        source(&root.join("source"), "2.0.0", "new");
        crash_child(root, false, phase);
        let report = inspect_plugin_recovery(&context);
        assert!(report.records[0].record_valid);
        assert!(report.records[0].error.is_none());
        crash_child(root, true, "recover-index-versioned");
        assert!(plugin_recovery_pending(&context));
        render_plugin(&mut context, &["recover".into()]).unwrap();
        assert_eq!(
            fs::read_to_string(store.join("base/index.js")).unwrap(),
            "old"
        );
        assert_eq!(fs::read(store.join(INDEX)).unwrap(), old.as_bytes());
        assert!(!plugin_recovery_pending(&context));
        assert_ne!(snapshot(&store).unwrap().token, "initial");
    }
}
