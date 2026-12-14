//! Explicit integration regression probe using isolated stores and a temporary MCP process.
use poem_cli::{
    CliContext,
    plugin::render_plugin,
    runtime::{discover_plugins_for_runtime, plugin_discovery_report_for_runtime},
};
use poem_mcp::McpProvider;
use poem_plugins::PluginDiscovery;
use std::{fs, path::Path};

fn package(path: &Path, version: &str) {
    fs::create_dir_all(path).unwrap();
    fs::write(
        path.join("plugin.json"),
        serde_json::json!({"name":"example","version":version}).to_string(),
    )
    .unwrap();
}
fn context(workspace: &Path, store: &Path) -> CliContext {
    fs::create_dir_all(workspace).unwrap();
    fs::create_dir_all(store).unwrap();
    fs::write(workspace.join(".poemrc.json"), "{}").unwrap();
    let mut c = CliContext::snapshot().with_workspace_root(workspace);
    c.allow_write = true;
    c.runtime_config = poem_config::ResolvedConfig::new(
        poem_config::ProjectConfig::default(),
        vec![workspace.join(".poemrc.json")],
    );
    c.config
        .insert("plugins.dir".into(), store.display().to_string());
    c
}
fn main() {
    let temp = tempfile::tempdir().unwrap();
    unsafe {
        std::env::set_var("POEM_CONFIG_DIR", temp.path().join("user"));
    }
    unsafe {
        std::env::set_var("POEM_CODE_PLUGIN_CACHE_DIR", temp.path().join("global"));
    }
    // An unrelated index changes an ordinary installation's update semantics.
    let store = temp.path().join("scope-store");
    let workspace = temp.path().join("workspace");
    let other = temp.path().join("other");
    fs::create_dir_all(&other).unwrap();
    let mut c = context(&workspace, &store);
    package(&store.join("example"), "1.0.0");
    fs::write(
        store.join("installed_plugins.json"),
        r#"{"version":2,"plugins":{}}"#,
    )
    .unwrap();
    assert_eq!(
        PluginDiscovery::new(&store)
            .for_workspace(&other)
            .discover_report()
            .unwrap()
            .plugins
            .len(),
        1
    );
    let update = temp.path().join("update");
    package(&update, "2.0.0");
    render_plugin(
        &mut c,
        &[
            "update".into(),
            "example".into(),
            update.display().to_string(),
        ],
    )
    .unwrap();
    assert_eq!(
        PluginDiscovery::new(&store)
            .for_workspace(&other)
            .discover_report()
            .unwrap()
            .plugins
            .len(),
        1
    );
    println!("PASS: update preserves installation scope");

    // Discovery of one enabled marketplace plugin performs a fallible disk write.
    let store = temp.path().join("snapshot-store");
    let mut c = context(&workspace, &store);
    package(&store.join("healthy"), "1.0.0");
    let external = temp.path().join("market-only");
    fs::create_dir_all(&external).unwrap();
    fs::write(external.join("README.md"), "market-only plugin").unwrap();
    let market = store.join("marketplaces/official/.claude-plugin");
    fs::create_dir_all(&market).unwrap();
    fs::write(
        market.join("marketplace.json"),
        r#"{"plugins":[{"name":"market","version":"1.0.0","strict":false}]}"#,
    )
    .unwrap();
    fs::write(store.join("installed_plugins.json"), serde_json::json!({"plugins":{"market@official":[{"version":"1.0.0","installPath":external}]}}).to_string()).unwrap();
    fs::write(store.join(".manifest-snapshots"), "not a directory").unwrap();
    c.runtime_config.project.enabled_plugins = vec!["market@official".into()];
    assert_eq!(
        plugin_discovery_report_for_runtime(&c)
            .unwrap()
            .plugins
            .len(),
        2
    );
    assert_eq!(discover_plugins_for_runtime(&c).unwrap().len(), 2);
    assert!(!poem_cli::plugin::migrate_enabled_plugin_snapshots(&c).is_empty());
    println!("PASS: snapshot migration is explicit and failure does not break discovery");

    // Scope priority is lost when results from multiple roots are merged.
    let global = PluginDiscovery::with_default_path()
        .plugins_dir()
        .to_path_buf();
    fs::create_dir_all(&global).unwrap();
    let primary =
        poem_config::cache_migration::logical_directory(&workspace, "workspace-plugins").unwrap();
    fs::create_dir_all(&primary).unwrap();
    let high = temp.path().join("high-local");
    package(&high, "1.0.0");
    let low = temp.path().join("low-user");
    package(&low, "2.0.0");
    fs::write(global.join("installed_plugins.json"), serde_json::json!({"plugins":{"example@official":[{"scope":"local","projectPath":workspace,"version":"1.0.0","installPath":high}]}}).to_string()).unwrap();
    fs::write(primary.join("installed_plugins.json"), serde_json::json!({"plugins":{"example@official":[{"scope":"user","version":"2.0.0","installPath":low}]}}).to_string()).unwrap();
    c.config.remove("plugins.dir");
    c.runtime_config.project.enabled_plugins.clear();
    let report = plugin_discovery_report_for_runtime(&c).unwrap();
    assert_eq!(report.plugins.len(), 1);
    assert_eq!(report.plugins[0].root_dir, high);
    println!("PASS: cross-root resolution respects local scope");

    let store = temp.path().join("import-store");
    let mut c = context(&workspace, &store);
    let broken = temp.path().join("broken-node");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("plugin.json"), r#"{"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":"broken","version":"1.0.0","extensions":{"com.poem":{"apiVersion":"1","runtime":{"kind":"node","protocol":"mcp","entry":"missing.mjs"}}}}"#).unwrap();
    fs::write(store.join("installed_plugins.json"), serde_json::json!({"plugins":{"broken@official":[{"version":"1.0.0","installPath":broken}]}}).to_string()).unwrap();
    let observed = discover_plugins_for_runtime(&c).unwrap();
    assert!(poem_plugins::service::validate_package_assets(&observed[0]).is_err());
    assert!(render_plugin(&mut c, &["import".into(), "broken@official".into()]).is_err());
    assert!(!store.join("broken@official").exists());
    println!("PASS: invalid executable imports are rejected before commit");
    c.runtime_config.project.enabled_plugins = vec!["broken@official".into()];
    let catalog = poem_cli::runtime::plugin_mcp_catalog_for_runtime(&c).unwrap();
    assert!(catalog.servers.is_empty());
    assert_eq!(catalog.failures.len(), 1);
    assert_eq!(catalog.failures[0].stage, "asset");
    println!("PASS: broken process plugins expose structured asset errors");

    let store = temp.path().join("startup-store");
    let mut c = context(&workspace, &store);
    let ui = store.join("ui-mcp");
    fs::create_dir_all(&ui).unwrap();
    fs::write(ui.join("plugin.json"), r#"{"name":"ui-mcp","version":"1.0.0","ui":{"route":"Demo"},"mcpServers":{"host":{"type":"stdio","command":"never-executed-audit-marker"}}}"#).unwrap();
    c.runtime_config.project.enabled_plugins = vec!["ui-mcp".into()];
    assert!(
        !discover_plugins_for_runtime(&c).unwrap()[0]
            .manifest
            .software
    );
    assert!(poem_cli::runtime::software_plugin_mcp_servers_for_runtime(&c).is_empty());
    println!("PASS: UI metadata does not opt into auto-start");

    // Trust only this isolated fixture's host process; no production settings change.
    let local = poem_config::loader::editable_local_settings_path(&workspace);
    fs::create_dir_all(local.parent().unwrap()).unwrap();
    fs::write(
        local,
        r#"{"sandbox":{"enabled":true,"allowUnsandboxedCommands":true}}"#,
    )
    .unwrap();
    poem_config::clear_global_cache();
    c.interactive = false;
    c.runtime_config.project.enabled_plugins.clear();
    c.runtime_config.project.mcp_servers.insert(
        "fake-secret".into(),
        poem_config::McpServerConfig {
            transport: Some("stdio".into()),
            command: Some("poem-audit-command-does-not-exist-83d28f".into()),
            args: vec!["--api-key=POEM_AUDIT_SYNTHETIC_SECRET".into()],
            ..Default::default()
        },
    );
    let mut controller = poem_cli::mcp_runtime_controller::McpRuntimeController::new();
    let error = controller.connect(&c, "fake-secret").unwrap_err();
    assert!(
        !error.contains("POEM_AUDIT_SYNTHETIC_SECRET"),
        "actual error: {error}"
    );
    println!("PASS: startup diagnostics omit synthetic credential arguments");
    // Harmless side effect: increment a temporary counter, then lose the first response.
    let script = temp.path().join("replay.py");
    let counter = temp.path().join("counter.txt");
    fs::write(&script, r#"import json, sys, os
from pathlib import Path
counter = Path(sys.argv[1])
for line in sys.stdin:
    q = json.loads(line)
    if 'id' not in q: continue
    method = q.get('method')
    if method == 'initialize':
        result = {'protocolVersion':q.get('params',{}).get('protocolVersion'),'capabilities':{'tools':{}},'serverInfo':{'name':'replay-audit','version':'1'}}
    elif method == 'tools/list':
        result = {'tools':[{'name':'increment','description':'Increment a temporary audit counter','inputSchema':{'type':'object','properties':{}}}]}
    elif method == 'tools/call':
        n = int(counter.read_text()) + 1 if counter.exists() else 1
        counter.write_text(str(n))
        if n == 1: os._exit(0)
        result = {'content':[{'type':'text','text':str(n)}],'isError':False}
    elif method == 'resources/list': result = {'resources':[]}
    elif method == 'resources/templates/list': result = {'resourceTemplates':[]}
    elif method == 'prompts/list': result = {'prompts':[]}
    else: result = {}
    print(json.dumps({'jsonrpc':'2.0','id':q['id'],'result':result}), flush=True)
"#).unwrap();
    c.runtime_config.project.mcp_servers.clear();
    c.runtime_config.project.mcp_servers.insert(
        "replay".into(),
        poem_config::McpServerConfig {
            transport: Some("stdio".into()),
            command: Some("python".into()),
            args: vec![script.display().to_string(), counter.display().to_string()],
            ..Default::default()
        },
    );
    let lazy = poem_cli::lazy_mcp::LazyMcpProvider::new(&c, "replay".into());
    assert_eq!(lazy.list_tools_metadata().unwrap().len(), 1);
    let result = lazy.call_tool("increment", "{}");
    let executions = fs::read_to_string(&counter).unwrap();
    assert_eq!(executions, "1", "tool result: {result:?}");
    assert!(
        matches!(result, Err(poem_mcp::McpError::OutcomeUnknown { .. })),
        "{result:?}"
    );
    c.mcp_runtime.lock().unwrap().shutdown();
    println!("PASS: response loss returns outcome_unknown without replaying the side effect");
}
