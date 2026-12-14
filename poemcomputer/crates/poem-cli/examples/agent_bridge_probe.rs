//! Explicit probe using the shared GUI/CLI provider; never starts during installation.
use poem_cli::{CliContext, runtime::configured_mcp_provider_for_context};
use poem_mcp::McpProvider;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::args().nth(1).ok_or("plugin directory required")?;
    let package = poem_plugins::PluginDiscovery::discover_plugin_dir(std::path::Path::new(&root))?;
    poem_plugins::service::validate_package_assets(&package)?;
    let declaration = package.manifest.mcp_servers.as_ref().ok_or("missing MCP")?;
    let loaded = if let Some(relative) = declaration.as_str() {
        serde_json::from_slice(&std::fs::read(
            poem_plugins::package::resolve_package_asset(&package.root_dir, relative)?,
        )?)?
    } else {
        declaration.clone()
    };
    let import = poem_plugins::portable_mcp::normalize_portable_mcp(
        &loaded,
        &package.root_dir,
        &std::env::temp_dir().join("poem-bridge-probe"),
    )?;
    if !import.diagnostics.is_empty() {
        return Err(format!("{:?}", import.diagnostics).into());
    }
    let context = CliContext::snapshot().with_workspace_root(package.root_dir.clone());
    for (name, value) in import.servers {
        let config = serde_json::from_value::<poem_config::McpServerConfig>(value)?;
        let mut provider = configured_mcp_provider_for_context(&context, &name, &config)
            .ok_or("provider unavailable")?;
        provider.connect()?;
        assert!(
            provider
                .list_tools_metadata()?
                .iter()
                .any(|t| t.name == "agent_run")
        );
        let result = provider.call_tool("agent_run", r#"{"prompt":"integration probe"}"#)?;
        provider.disconnect();
        for required in ["DSH done", "tool_started", "tool_finished", "completed"] {
            if !result.contains(required) {
                return Err(format!("missing {required}: {result}").into());
            }
        }
    }
    println!(
        "PASS package discovery, shared GUI/CLI provider, external run, tools and durable history"
    );
    Ok(())
}
