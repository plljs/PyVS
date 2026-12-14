use poem_plugins::PluginDiscovery;

fn main() {
    let discovery = PluginDiscovery::with_default_path();
    match discovery.discover_report() {
        Ok(report) => println!(
            "{}",
            serde_json::json!({
                "root":discovery.plugins_dir(),
                "plugins":report.plugins.iter().map(|p|serde_json::json!({"id":p.manifest.id,"root":p.root_dir})).collect::<Vec<_>>(),
                "diagnostics":report.diagnostics
            })
        ),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}
