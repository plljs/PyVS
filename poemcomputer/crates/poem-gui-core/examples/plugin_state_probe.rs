//! Read-only probe: what does a session in <workspace> see for plugins and plugin MCP servers?
//! Usage: plugin_state_probe <workspace-dir>
use std::path::PathBuf;

fn main() {
    let workspace = PathBuf::from(
        std::env::args()
            .nth(1)
            .expect("usage: plugin_state_probe <workspace-dir>"),
    );
    let context = match poem_gui_core::query::load_cli_context_for_gui_workspace(&workspace) {
        Ok(context) => context,
        Err(error) => {
            println!("context load FAILED: {error}");
            return;
        }
    };
    println!("workspace_root      = {}", context.workspace_root.display());
    println!(
        "enabled_plugins     = {:?}",
        context.runtime_config.project.enabled_plugins
    );
    println!(
        "plugin directory    = {}",
        poem_cli::runtime::plugin_directory_for_runtime(&context).display()
    );

    match poem_cli::runtime::plugin_discovery_report_for_runtime(&context) {
        Ok(report) => {
            println!("discovered plugins  = {}", report.plugins.len());
            for plugin in &report.plugins {
                // Same rule as the runtime's `is_plugin_enabled_for_runtime`.
                let enabled = context
                    .runtime_config
                    .project
                    .enabled_plugins
                    .iter()
                    .any(|name| name == &plugin.manifest.id);
                println!(
                    "  - id={} enabled={} root={}",
                    plugin.manifest.id,
                    enabled,
                    plugin.root_dir.display()
                );
            }
            for diagnostic in &report.diagnostics {
                println!(
                    "  ! diagnostic {}: {}",
                    diagnostic.path.display(),
                    diagnostic.message
                );
            }
        }
        Err(error) => println!("discovery FAILED: {error}"),
    }

    match poem_cli::runtime::plugin_mcp_catalog_for_runtime(&context) {
        Ok(catalog) => {
            println!(
                "plugin MCP servers  = {:?}",
                catalog.servers.keys().collect::<Vec<_>>()
            );
            for failure in &catalog.failures {
                println!(
                    "  ! failure plugin={} stage={} path={} error={}",
                    failure.plugin_id, failure.stage, failure.path, failure.error
                );
            }
        }
        Err(error) => println!("mcp catalog FAILED: {error}"),
    }
}
