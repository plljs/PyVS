//! End-to-end probe through the host's own MCP controller (the path the GUI uses):
//! load the workspace context, connect the plugin's MCP server and list its tools.
//! Read-only apart from starting the plugin's own MCP process. Usage: plugin_mcp_e2e <workspace> [server]
use poem_mcp::{McpCancellationToken, McpRequestControl};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

fn main() {
    let workspace = PathBuf::from(
        std::env::args()
            .nth(1)
            .expect("usage: plugin_mcp_e2e <workspace> [server]"),
    );
    let server = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "plugin:computer-use:computer-use-host".to_string());
    let context =
        poem_gui_core::query::load_cli_context_for_gui_workspace(&workspace).expect("context");
    println!("workspace          = {}", context.workspace_root.display());
    println!(
        "enabled_plugins    = {:?}",
        context.runtime_config.project.enabled_plugins
    );

    // The host refuses to start a plugin's MCP server until the user has approved it. This probe
    // approves it through the host's own consent API, which writes the *user settings file*; only
    // do that when it was explicitly asked for (the sandbox sets POEM_CONFIG_DIR).
    if std::env::var_os("E2E_GRANT").is_some() && std::env::var_os("POEM_CONFIG_DIR").is_some() {
        let configured =
            poem_cli::runtime::plugin_mcp_servers_for_runtime(&context).expect("plugin servers");
        if let Some(config) = configured.get(&server) {
            let identity = poem_config::mcp_consent::identity_for_server(&server, config);
            let path = poem_config::mcp_consent::grant_consent(&identity).expect("grant");
            println!("granted consent in = {}", path.display());
        }
    }
    let controller = Arc::new(Mutex::new(
        poem_cli::mcp_runtime_controller::McpRuntimeController::new(),
    ));
    let control =
        McpRequestControl::with_timeout(McpCancellationToken::new(), Duration::from_secs(60));
    let started = std::time::Instant::now();
    match poem_cli::mcp_runtime_controller::McpRuntimeController::connect_shared_provider(
        &controller,
        &context,
        &server,
        &control,
    ) {
        Ok(provider) => {
            println!(
                "connected          = yes ({} ms)",
                started.elapsed().as_millis()
            );
            match provider.list_tools_metadata_with_control(&control) {
                Ok(tools) => {
                    let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
                    println!("tools ({})          = {:?}", names.len(), names);
                }
                Err(error) => println!("list tools FAILED  = {error}"),
            }
        }
        Err(error) => println!("connected          = NO: {error}"),
    }
    if let Ok(diagnostics) = controller.lock().unwrap().diagnostics_for_context(&context) {
        for diagnostic in diagnostics {
            println!(
                "diagnostic         : {} state={} tools={} err={:?}",
                diagnostic.name, diagnostic.state, diagnostic.tool_count, diagnostic.error
            );
        }
    }
}
