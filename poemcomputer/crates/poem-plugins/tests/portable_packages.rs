use poem_plugins::package::{AGENT_PLUGIN_SCHEMA, PluginRuntime};
use poem_plugins::{
    LoaderSandboxConfig, PluginDiscovery, PluginLoader, PluginSkillLoadContext, load_plugin_skills,
};
use std::{collections::BTreeMap, fs};

fn write(root: &std::path::Path, relative: &str, source: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, source).unwrap();
}

fn context(plugin: &poem_plugins::DiscoveredPlugin) -> PluginSkillLoadContext {
    PluginSkillLoadContext {
        plugin_name: plugin.manifest.id.clone(),
        source_name: plugin.manifest.id.clone(),
        plugin_root: plugin.root_dir.clone(),
        manifest: plugin.manifest.clone(),
        option_values: BTreeMap::new(),
        secure_option_values: BTreeMap::new(),
    }
}

#[test]
fn standalone_skill_loads_without_js_and_nested_skills_stay_supporting_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("cad-help");
    write(
        &root,
        "SKILL.md",
        "---\nname: CAD Help\ndescription: Inspect CAD\n---\nUse the CAD tools.",
    );
    write(&root, "skills/example/SKILL.md", "Example only");
    let plugin = PluginDiscovery::discover_plugin_dir(&root).unwrap();
    assert_eq!(plugin.manifest.runtime, PluginRuntime::Declarative);
    assert!(plugin.manifest.entry.is_empty());
    let skills = load_plugin_skills(&context(&plugin)).unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].description, "Inspect CAD");
    let mut loader = PluginLoader::new(
        PluginDiscovery::new(temp.path()),
        LoaderSandboxConfig::default(),
    );
    assert_eq!(loader.load_all().unwrap(), vec!["cad-help"]);
    loader.unload("cad-help").unwrap();
}

#[test]
fn portable_root_wins_and_inline_openai_replaces_overlay() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), "plugin.json", &serde_json::json!({"$schema":AGENT_PLUGIN_SCHEMA,"name":"portable","extensions":{"com.openai":{}}}).to_string());
    write(
        temp.path(),
        ".codex-plugin/plugin.json",
        r#"{"name":"overlay","skills":["./not-present"]}"#,
    );
    write(
        temp.path(),
        ".poem-plugin/plugin.json",
        r#"{"name":"legacy","entry":"index.js"}"#,
    );
    let plugin = PluginDiscovery::discover_plugin_dir(temp.path()).unwrap();
    assert_eq!(plugin.manifest.id, "portable");
    assert!(plugin.manifest.skills.is_empty());
    assert!(poem_plugins::verify_integrity(&plugin).unwrap());
}

#[test]
fn portable_wasm_uses_existing_executable_tool_contract() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), "plugin.json", &serde_json::json!({"$schema":AGENT_PLUGIN_SCHEMA,"name":"portable-wasm","extensions":{"com.poem":{
        "apiVersion":"1","runtime":{"kind":"wasm","entry":"./com.poem/plugin.wasm"},
        "tools":[{"name":"echo","description":"Echo","parameters":[]}]
    }}}).to_string());
    fs::create_dir_all(temp.path().join("com.poem")).unwrap();
    fs::write(temp.path().join("com.poem/plugin.wasm"), b"test fixture").unwrap();
    let plugin = PluginDiscovery::discover_plugin_dir(temp.path()).unwrap();
    assert_eq!(plugin.manifest.runtime, PluginRuntime::Wasm);
    assert_eq!(plugin.manifest.tools.len(), 1);
    poem_plugins::service::validate_package_assets(&plugin).unwrap();
}

#[test]
fn text_edits_invalidate_cache_without_restart() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("mutable");
    write(&root, "SKILL.md", "First prompt");
    let plugin = PluginDiscovery::discover_plugin_dir(&root).unwrap();
    assert!(
        load_plugin_skills(&context(&plugin)).unwrap()[0]
            .injection
            .contains("First")
    );
    write(&root, "SKILL.md", "Final prompt");
    assert!(
        load_plugin_skills(&context(&plugin)).unwrap()[0]
            .injection
            .contains("Final")
    );
}

#[test]
fn skill_inspection_does_not_run_adjacent_executables() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("text-only");
    write(&root, "SKILL.md", "Review the project");
    write(&root, "index.js", "throw new Error('must not execute')");
    let plugin = PluginDiscovery::discover_plugin_dir(&root).unwrap();
    let report = poem_plugins::service::inspect_plugin(&plugin, "1.5.0");
    assert_eq!(report.skills.len(), 1);
    assert!(report.diagnostics.is_empty());
    assert!(!report.executable_ready);
}

#[test]
fn malformed_package_and_staging_do_not_hide_healthy_plugins() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), "healthy/SKILL.md", "Help");
    write(temp.path(), "broken/plugin.json", "{ malformed");
    write(
        temp.path(),
        ".install-incomplete/plugin.json",
        "{ incomplete",
    );
    let report = PluginDiscovery::new(temp.path()).discover_report().unwrap();
    assert_eq!(report.plugins.len(), 1);
    assert_eq!(report.plugins[0].manifest.id, "healthy");
    assert_eq!(report.diagnostics.len(), 1);
}

#[cfg(feature = "wasmtime")]
#[test]
fn portable_wasm_executes_in_real_worker() {
    use poem_plugins::Plugin;
    let temp = tempfile::tempdir().unwrap();
    let module = temp.path().join("echo.wasm");
    fs::write(
        &module,
        wat::parse_str(
            r#"(module (memory (export "memory") 1)
        (func (export "echo") (param $ptr i32) (param $len i32) (result i32 i32)
        local.get $ptr local.get $len))"#,
        )
        .unwrap(),
    )
    .unwrap();
    let mut plugin = poem_plugins::WasmPluginBuilder::new("portable-echo")
        .module(module)
        .tool(poem_plugins::ToolDeclaration::new("echo", "Echo", vec![]))
        .build()
        .unwrap();
    plugin.on_load().unwrap();
    let result = plugin
        .execute_tool("echo", &BTreeMap::from([("text".into(), "hello".into())]))
        .unwrap();
    assert!(result.success);
    assert!(result.output.contains("hello"));
    plugin.on_unload().unwrap();
}

#[test]
fn unicode_skill_directory_has_stable_installable_identity() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("我的 技能");
    write(
        &root,
        "SKILL.md",
        "---\nname: 我的技能\ndescription: 中文技能\n---\n中文指令",
    );
    let first = PluginDiscovery::discover_plugin_dir(&root).unwrap();
    let second = PluginDiscovery::discover_plugin_dir(&root).unwrap();
    assert_eq!(first.manifest.id, second.manifest.id);
    assert!(first.manifest.id.starts_with("skill-"));
    assert_eq!(
        load_plugin_skills(&context(&first)).unwrap()[0].description,
        "中文技能"
    );
}

#[test]
fn duplicate_plugin_ids_are_both_quarantined() {
    let temp = tempfile::tempdir().unwrap();
    for folder in ["first", "second"] {
        write(
            temp.path(),
            &format!("{folder}/plugin.json"),
            &serde_json::json!({"$schema":AGENT_PLUGIN_SCHEMA,"name":"same-id"}).to_string(),
        );
    }
    let report = PluginDiscovery::new(temp.path()).discover_report().unwrap();
    assert!(report.plugins.is_empty());
    assert_eq!(report.diagnostics.len(), 2);
}

#[test]
fn command_directory_cannot_link_outside_package() {
    let temp = tempfile::tempdir().unwrap();
    let package = temp.path().join("package");
    let outside = temp.path().join("outside");
    write(
        &package,
        "plugin.json",
        &serde_json::json!({"$schema":AGENT_PLUGIN_SCHEMA,"name":"linked-commands"}).to_string(),
    );
    write(&outside, "secret.md", "Must not be loaded");
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_dir(&outside, package.join("commands"));
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&outside, package.join("commands"));
    if linked.is_err() {
        return;
    }
    let plugin = PluginDiscovery::discover_plugin_dir(&package).unwrap();
    let report = poem_plugins::service::inspect_plugin(&plugin, "1.5.0");
    assert!(report.commands.is_empty());
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.contains("escapes plugin package"))
    );
}

#[test]
fn process_packages_share_transport_and_remain_read_only_during_inspection() {
    for (kind, expected, entry) in [
        ("node", PluginRuntime::Node, "main.mjs"),
        ("python", PluginRuntime::Python, "main.py"),
        ("rust", PluginRuntime::Native, "host.exe"),
        ("java", PluginRuntime::Java, "host.jar"),
        ("dotnet", PluginRuntime::Dotnet, "host.dll"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        write(temp.path(), entry, "not executed during discovery");
        write(
            temp.path(),
            "plugin.json",
            &serde_json::json!({
                "$schema":AGENT_PLUGIN_SCHEMA,"name":"multi-host","version":"1.0.0",
                "extensions":{"com.poem":{"runtime":{"kind":kind,"protocol":"mcp","entry":entry}}}
            })
            .to_string(),
        );
        let plugin = PluginDiscovery::discover_plugin_dir(temp.path()).unwrap();
        assert_eq!(plugin.manifest.runtime, expected);
        poem_plugins::service::validate_package_assets(&plugin).unwrap();
        let inspection = poem_plugins::service::inspect_plugin(&plugin, "1.5.0");
        assert!(inspection.executable_ready, "{:?}", inspection.diagnostics);
        let config = plugin.manifest.mcp_servers.as_ref().unwrap();
        let import = poem_plugins::portable_mcp::normalize_portable_mcp(
            config,
            temp.path(),
            &temp.path().join("data"),
        )
        .unwrap();
        assert!(import.diagnostics.is_empty(), "{:?}", import.diagnostics);
        assert_eq!(import.servers.len(), 1);
        assert!(!temp.path().join("data").exists());
        assert!(!temp.path().join("node_modules").exists());
    }
}

#[test]
fn process_manifest_rejects_static_tools_and_conflicting_servers() {
    for extra in [
        serde_json::json!({"mcpServers":{}}),
        serde_json::json!({"tools":[{"name":"fake","description":"fake","parameters":[]}]}),
    ] {
        let mut poem =
            serde_json::json!({"runtime":{"kind":"python","protocol":"mcp","entry":"host.py"}});
        poem.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let package = serde_json::json!({"$schema":AGENT_PLUGIN_SCHEMA,"name":"conflict","extensions":{"com.poem":poem}});
        assert!(poem_plugins::PluginManifest::parse_manifest_text(&package.to_string()).is_err());
    }
}
