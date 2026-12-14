use poem_plugins::{
    PluginDiscovery,
    pvix::{PvixManifest, pack_directory},
};
use std::fs;

#[test]
fn pvix_rejects_a_different_embedded_identity_and_version() {
    for (id, version) in [("other", "1.0.0"), ("example", "2.0.0")] {
        let source = tempfile::tempdir().unwrap();
        fs::write(
            source.path().join("plugin.json"),
            serde_json::json!({"name":id,"version":version}).to_string(),
        )
        .unwrap();
        let output = tempfile::tempdir().unwrap();
        let mut manifest = PvixManifest::new("example", "1.0.0");
        manifest.runtime = "declarative".into();
        assert!(
            pack_directory(source.path(), &output.path().join("plugin.pvix"), &manifest)
                .unwrap_err()
                .to_string()
                .contains("conflicts")
        );
    }
}

#[test]
fn indexed_identity_replaces_flat_scan_identity() {
    let root = tempfile::tempdir().unwrap();
    let package = root.path().join("example");
    fs::create_dir_all(&package).unwrap();
    fs::write(
        package.join("plugin.json"),
        r#"{"name":"example","version":"1.0.0"}"#,
    )
    .unwrap();
    fs::write(
        root.path().join("installed_plugins.json"),
        serde_json::json!({
            "version":2,"plugins":{"example@official":[{"version":"1.0.0","installPath":package}]}
        })
        .to_string(),
    )
    .unwrap();
    let report = PluginDiscovery::new(root.path()).discover_report().unwrap();
    assert!(report.diagnostics.is_empty());
    assert_eq!(report.plugins.len(), 1);
    assert_eq!(report.plugins[0].manifest.id, "example@official");
}

#[test]
fn pvix_rejects_conflicting_software_lifecycle() {
    let source = tempfile::tempdir().unwrap();
    fs::write(
        source.path().join("plugin.json"),
        r#"{"name":"example","version":"1.0.0","type":"skill"}"#,
    )
    .unwrap();
    let output = tempfile::tempdir().unwrap();
    let mut manifest = PvixManifest::new("example", "1.0.0");
    manifest.runtime = "declarative".into();
    manifest.plugin_type = Some("software".into());
    assert!(
        pack_directory(source.path(), &output.path().join("plugin.pvix"), &manifest)
            .unwrap_err()
            .to_string()
            .contains("lifecycle")
    );
}

#[test]
fn project_scoped_index_records_do_not_leak_to_other_workspaces() {
    let root = tempfile::tempdir().unwrap();
    let selected = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let package = root.path().join("example");
    fs::create_dir_all(&package).unwrap();
    fs::write(
        package.join("plugin.json"),
        r#"{"name":"example","version":"1.0.0"}"#,
    )
    .unwrap();
    fs::write(root.path().join("installed_plugins.json"), serde_json::json!({
        "version":2,"plugins":{"example@official":[{"scope":"project","projectPath":selected.path(),"version":"1.0.0","installPath":package}]}
    }).to_string()).unwrap();
    assert_eq!(
        PluginDiscovery::new(root.path())
            .for_workspace(selected.path())
            .discover_report()
            .unwrap()
            .plugins
            .len(),
        1
    );
    assert!(
        PluginDiscovery::new(root.path())
            .for_workspace(other.path())
            .discover_report()
            .unwrap()
            .plugins
            .is_empty()
    );
}

#[test]
fn installed_manifest_snapshot_survives_marketplace_version_changes() {
    let root = tempfile::tempdir().unwrap();
    let package = root.path().join("cache/example/1.0.0");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("README.md"), "Installed LSP plugin").unwrap();
    fs::write(root.path().join("installed_plugins.json"), serde_json::json!({
        "version":2,"plugins":{"example@official":[{"scope":"user","version":"1.0.0","installPath":package}]}
    }).to_string()).unwrap();
    let snapshots = root.path().join(".manifest-snapshots/example@official");
    fs::create_dir_all(&snapshots).unwrap();
    fs::write(snapshots.join("1.0.0.json"), r#"{"name":"example","version":"1.0.0","strict":false,"lspServers":{"rust":{"command":"rust-analyzer","extensionToLanguage":{".rs":"rust"}}}}"#).unwrap();
    let catalog = root.path().join("marketplaces/official/.claude-plugin");
    fs::create_dir_all(&catalog).unwrap();
    fs::write(
        catalog.join("marketplace.json"),
        r#"{"plugins":[{"name":"example","version":"2.0.0","strict":false}]}"#,
    )
    .unwrap();
    let report = PluginDiscovery::new(root.path()).discover_report().unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    assert_eq!(report.plugins[0].manifest.version, "1.0.0");
    assert!(report.plugins[0].manifest.lsp_servers.is_some());
}
