use poem_plugins::PluginDiscovery;
use std::fs;

// Indexed marketplace installs must be visible to runtime discovery.
#[test]
fn indexed_nested_installed_cache_is_discovered() {
    let directory = tempfile::tempdir().unwrap();
    let flat = directory.path().join("flat");
    let nested = directory.path().join("nested");
    for path in [
        flat.join("example"),
        nested.join("cache/official/example/1.0.0"),
    ] {
        fs::create_dir_all(path.join(".claude-plugin")).unwrap();
        fs::write(
            path.join(".claude-plugin/plugin.json"),
            r#"{"name":"example","version":"1.0.0"}"#,
        )
        .unwrap();
    }
    fs::write(nested.join("installed_plugins.json"), serde_json::json!({
        "version": 2, "plugins": {"example@official":[{"scope":"user","installPath":nested.join("cache/official/example/1.0.0")}]} 
    }).to_string()).unwrap();
    assert_eq!(
        PluginDiscovery::new(flat)
            .discover_report()
            .unwrap()
            .plugins
            .len(),
        1
    );
    let report = PluginDiscovery::new(nested).discover_report().unwrap();
    assert_eq!(report.plugins.len(), 1);
    assert!(report.diagnostics.is_empty());
}

#[test]
fn indexed_paths_are_deduplicated_and_errors_are_isolated() {
    let directory = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let plugin = directory.path().join("example");
    fs::create_dir_all(plugin.join(".claude-plugin")).unwrap();
    fs::write(
        plugin.join(".claude-plugin/plugin.json"),
        r#"{"name":"example","version":"1.0.0"}"#,
    )
    .unwrap();
    fs::write(
        directory.path().join("installed_plugins.json"),
        serde_json::json!({
            "version": 2, "plugins": {"example@official":[
                {"installPath":"example"}, {"installPath":"example"}, {"scope":"user"},
                {"installPath":"cache/missing"}, {"installPath":outside.path()}
            ]}
        })
        .to_string(),
    )
    .unwrap();
    let report = PluginDiscovery::new(directory.path())
        .discover_report()
        .unwrap();
    assert_eq!(report.plugins.len(), 1);
    assert_eq!(report.diagnostics.len(), 3);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.message.contains("manifest not found"))
    );
}

#[test]
fn malformed_index_does_not_hide_flat_plugins() {
    let directory = tempfile::tempdir().unwrap();
    let plugin = directory.path().join("example");
    fs::create_dir_all(&plugin).unwrap();
    fs::write(
        plugin.join("plugin.json"),
        r#"{"name":"example","version":"1.0.0"}"#,
    )
    .unwrap();
    fs::write(directory.path().join("installed_plugins.json"), "{").unwrap();
    let report = PluginDiscovery::new(directory.path())
        .discover_report()
        .unwrap();
    assert_eq!(report.plugins.len(), 1);
    assert_eq!(report.diagnostics.len(), 1);
}

#[test]
fn absolute_indexed_install_can_live_in_an_external_cache() {
    let registry = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    fs::write(
        cache.path().join("plugin.json"),
        r#"{"name":"external","version":"1.0.0"}"#,
    )
    .unwrap();
    fs::write(
        registry.path().join("installed_plugins.json"),
        serde_json::json!({
            "version": 2, "plugins": {"external@official":[{"installPath":cache.path()}]}
        })
        .to_string(),
    )
    .unwrap();
    let discovery = PluginDiscovery::new(registry.path());
    assert_eq!(discovery.discover_report().unwrap().plugins.len(), 1);
    assert_eq!(discovery.discover().unwrap().len(), 1);
}

#[test]
fn non_strict_marketplace_manifest_restores_lsp_only_indexed_plugin() {
    let root = tempfile::tempdir().unwrap();
    let package = root.path().join("cache/official/rust-lsp/1.0.0");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("README.md"), "LSP package").unwrap();
    let catalog = root.path().join("marketplaces/official/.claude-plugin");
    fs::create_dir_all(&catalog).unwrap();
    let entry = serde_json::json!({"name":"rust-lsp","version":"1.0.0","strict":false,"source":"./plugins/rust-lsp","lspServers":{"rust-analyzer":{"command":"rust-analyzer","extensionToLanguage":{".rs":"rust"}}}});
    fs::write(
        catalog.join("marketplace.json"),
        serde_json::json!({"plugins":[entry]}).to_string(),
    )
    .unwrap();
    fs::write(root.path().join("installed_plugins.json"), serde_json::json!({"version":2,"plugins":{"rust-lsp@official":[{"version":"1.0.0","installPath":package}]}}).to_string()).unwrap();
    let report = PluginDiscovery::new(root.path()).discover_report().unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    assert_eq!(report.plugins.len(), 1);
    let plugin = &report.plugins[0];
    assert_eq!(plugin.manifest.id, "rust-lsp@official");
    assert!(plugin.manifest.lsp_servers.is_some());
    assert!(poem_plugins::verify_integrity(plugin).unwrap());
    let mut strict_entry = serde_json::json!({"name":"rust-lsp","version":"1.0.0","strict":true});
    fs::write(
        catalog.join("marketplace.json"),
        serde_json::json!({"plugins":[strict_entry]}).to_string(),
    )
    .unwrap();
    assert!(
        PluginDiscovery::new(root.path())
            .discover_report()
            .unwrap()
            .plugins
            .is_empty()
    );
    strict_entry["strict"] = false.into();
    strict_entry["version"] = "2.0.0".into();
    fs::write(
        catalog.join("marketplace.json"),
        serde_json::json!({"plugins":[strict_entry]}).to_string(),
    )
    .unwrap();
    let mismatched = PluginDiscovery::new(root.path()).discover_report().unwrap();
    assert!(mismatched.plugins.is_empty());
    assert!(mismatched.diagnostics[0].message.contains("version"));
}

#[test]
fn marketplace_root_skill_uses_installed_identity_and_version_without_startup() {
    let root = tempfile::tempdir().unwrap();
    let package = root.path().join("cache/official/root-skill/2.0.0");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("SKILL.md"), "A reusable instruction").unwrap();
    let catalog = root.path().join("marketplaces/official/.claude-plugin");
    fs::create_dir_all(&catalog).unwrap();
    fs::write(catalog.join("marketplace.json"), serde_json::json!({"plugins":[{"name":"root-skill","strict":false,"source":"./root-skill"}]}).to_string()).unwrap();
    fs::write(root.path().join("installed_plugins.json"), serde_json::json!({"version":2,"plugins":{"root-skill@official":[{"version":"2.0.0","installPath":package}]}}).to_string()).unwrap();
    let report = PluginDiscovery::new(root.path()).discover_report().unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let plugin = &report.plugins[0];
    assert_eq!(plugin.manifest.id, "root-skill@official");
    assert_eq!(plugin.manifest.version, "2.0.0");
    let inspection = poem_plugins::service::inspect_plugin(plugin, "1.5.0");
    assert_eq!(inspection.skills.len(), 1);
    assert!(!inspection.starts_with_app);
}
