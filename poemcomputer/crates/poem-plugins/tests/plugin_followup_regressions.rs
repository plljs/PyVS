//! Follow-up audit regression tests.
use poem_plugins::{
    PluginDiscovery,
    pvix::{PvixManifest, extract_archive, inspect_archive, pack_directory},
};
use std::fs;

fn package(path: &std::path::Path) {
    fs::create_dir_all(path).unwrap();
    fs::write(
        path.join("plugin.json"),
        r#"{"name":"example","version":"1.0.0"}"#,
    )
    .unwrap();
}

#[test]
fn project_overrides_user() {
    let root = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let user = root.path().join("user-package");
    let project = root.path().join("project-package");
    package(&user);
    package(&project);
    fs::write(root.path().join("installed_plugins.json"), serde_json::json!({"plugins":{
        "example@official":[
            {"scope":"user","version":"1.0.0","installPath":user},
            {"scope":"project","projectPath":workspace.path(),"version":"1.0.0","installPath":project}
        ]
    }}).to_string()).unwrap();
    let report = PluginDiscovery::new(root.path())
        .for_workspace(workspace.path())
        .discover_report()
        .unwrap();
    assert_eq!(report.plugins.len(), 1);
    assert_eq!(report.plugins[0].root_dir, project);
    assert!(report.diagnostics.is_empty());
}

#[test]
fn invalid_record_does_not_hide_valid_record() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("example");
    package(&path);
    fs::write(
        root.path().join("installed_plugins.json"),
        serde_json::json!({"plugins":{
            "example@official":[
                {"version":"2.0.0","installPath":path},
                {"version":"1.0.0","installPath":path}
            ]
        }})
        .to_string(),
    )
    .unwrap();
    let report = PluginDiscovery::new(root.path()).discover_report().unwrap();
    assert_eq!(report.plugins.len(), 1);
    assert!(!report.diagnostics.is_empty());
}

#[test]
fn pvix_inspection_matches_loaded_declaration() {
    let source = tempfile::tempdir().unwrap();
    fs::write(
        source.path().join("plugin.json"),
        r#"{"name":"example","version":"1.0.0","permissions":["actual"],"capabilities":["page"]}"#,
    )
    .unwrap();
    let output = tempfile::tempdir().unwrap();
    let archive = output.path().join("example.pvix");
    let mut outer = PvixManifest::new("example", "1.0.0");
    outer.runtime = "declarative".into();
    pack_directory(source.path(), &archive, &outer).unwrap();
    let inspected = inspect_archive(&archive).unwrap();
    assert_eq!(inspected.manifest.permissions, vec!["actual"]);
    assert_eq!(inspected.manifest.capabilities, vec!["page"]);
    let target = output.path().join("extracted");
    extract_archive(&archive, &target).unwrap();
    let loaded = PluginDiscovery::discover_plugin_dir(&target).unwrap();
    assert_eq!(loaded.manifest.permissions, vec!["actual"]);
    assert_eq!(loaded.manifest.capabilities, vec!["page"]);
}
