//! Explicit developer probe: PVIX install, lazy invocation and live uninstall.
use poem_cli::{CliContext, lazy_mcp::LazyMcpProvider};
use poem_protocol::{ToolUse, ToolUseId};
use poem_tools::ToolRegistry;
use std::sync::Arc;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = std::env::args().nth(1).ok_or("expected plugin directory")?;
    let package =
        poem_plugins::PluginDiscovery::discover_plugin_dir(std::path::Path::new(&source))?;
    poem_plugins::service::validate_package_assets(&package)?;
    let temporary = tempfile::tempdir()?;
    let archive = temporary.path().join("plugin.pvix");
    let manifest = poem_plugins::pvix::PvixManifest::from_plugin_manifest(&package.manifest);
    poem_plugins::pvix::pack_directory(&package.root_dir, &archive, &manifest)?;
    let mut context = CliContext::snapshot().with_workspace_root(temporary.path());
    context.config.insert(
        "plugins.dir".into(),
        temporary.path().join("installed").display().to_string(),
    );
    poem_cli::plugin::render_plugin(
        &mut context,
        &["install".into(), archive.display().to_string()],
    )?;
    assert_eq!(
        context
            .mcp_runtime
            .lock()
            .unwrap()
            .snapshot()
            .connected_count,
        0,
        "install must not start a host"
    );
    let servers = poem_cli::runtime::plugin_mcp_servers_for_runtime(&context)?;
    if servers.is_empty() {
        return Err("installed package has no process host".into());
    }
    let mut registry = ToolRegistry::new();
    for name in servers.keys() {
        registry.register_on_demand_mcp_provider(
            name.clone(),
            Arc::new(LazyMcpProvider::new(&context, name.clone())),
            None,
        );
    }
    let _schema = registry
        .find("McpListTools")
        .ok_or("missing discovery route")?
        .input_schema();
    assert_eq!(
        context
            .mcp_runtime
            .lock()
            .unwrap()
            .snapshot()
            .connected_count,
        0,
        "registration must not start a host"
    );
    let request = |tool: &str, input: serde_json::Value| {
        ToolUse::new(
            ToolUseId::new(format!("probe-{tool}")).unwrap(),
            tool,
            input.to_string(),
        )
        .unwrap()
    };
    for name in servers.keys() {
        let tools =
            registry.execute(&request("McpListTools", serde_json::json!({"server":name})))?;
        if !tools.result.content.contains("echo") {
            return Err("missing echo".into());
        }
        let result = registry.execute(&request("McpCall", serde_json::json!({"server":name,"name":"echo","arguments":{"text":"插件完整路径 ✓"}})))?.result.content;
        if !result.contains("插件完整路径 ✓") {
            return Err("unexpected tool result".into());
        }
    }
    poem_cli::plugin::render_plugin(
        &mut context,
        &["remove".into(), package.manifest.id.clone()],
    )?;
    assert_eq!(
        context
            .mcp_runtime
            .lock()
            .unwrap()
            .snapshot()
            .connected_count,
        0,
        "uninstall must stop the live host"
    );
    for name in servers.keys() {
        assert!(
            registry
                .execute(&request(
                    "McpCall",
                    serde_json::json!({"server":name,"name":"echo","arguments":{"text":"stale"}})
                ))
                .is_err(),
            "uninstalled package must not be resurrected by an old route"
        );
    }
    println!(
        "PASS PVIX pack/install, dormant registration, selected-host discovery/call, live uninstall and stale-route revocation"
    );
    Ok(())
}
