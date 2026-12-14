use poem_plugins::pvix::PvixManifest;
use poem_plugins::{PluginDiscovery, service};
use std::env;
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let source = args
        .next()
        .ok_or("usage: package_pvix <source-dir> <output.pvix> <host-version>")?;
    let output = args
        .next()
        .ok_or("usage: package_pvix <source-dir> <output.pvix> <host-version>")?;
    let host_version = args
        .next()
        .ok_or("usage: package_pvix <source-dir> <output.pvix> <host-version>")?;
    poem_plugins::manifest::parse_plugin_version(&host_version)?;
    if args.next().is_some() {
        return Err("usage: package_pvix <source-dir> <output.pvix> <host-version>".into());
    }

    let source_path = Path::new(&source);
    let plugin = PluginDiscovery::discover_plugin_dir(source_path)?;
    service::validate_package_assets(&plugin)?;
    let inspection = service::inspect_plugin(&plugin, &host_version);
    // The process-host notice is informational and present on every executable plugin.
    const INFO_PREFIX: &str = "Process host uses MCP stdio;";
    for note in inspection
        .diagnostics
        .iter()
        .filter(|d| d.starts_with(INFO_PREFIX))
    {
        eprintln!("note: {note}");
    }
    let problems: Vec<&String> = inspection
        .diagnostics
        .iter()
        .filter(|d| !d.starts_with(INFO_PREFIX))
        .collect();
    if !problems.is_empty() {
        let joined: Vec<&str> = problems.iter().map(|d| d.as_str()).collect();
        return Err(format!("plugin diagnostics: {}", joined.join("; ")).into());
    }
    let manifest = PvixManifest::from_plugin_manifest(&plugin.manifest);
    let package = poem_plugins::pvix::pack_directory(source_path, Path::new(&output), &manifest)?;
    println!("plugin: packaged");
    println!("id={}", manifest.id);
    println!("version={}", manifest.version);
    println!("path={}", output);
    println!("sha256={}", package.sha256);
    Ok(())
}
