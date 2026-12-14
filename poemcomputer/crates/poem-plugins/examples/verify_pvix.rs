//! Unpacks a .pvix into a temp directory and shows how the host discovers it (no install, no
//! execution). Usage: verify_pvix <package.pvix>
use poem_plugins::{PluginDiscovery, pvix};
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let package = std::env::args()
        .nth(1)
        .ok_or("usage: verify_pvix <package.pvix>")?;
    let dir = std::env::temp_dir().join(format!("verify-pvix-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let manifest = pvix::extract_archive(Path::new(&package), &dir)?;
    println!("pvix id={} version={}", manifest.id, manifest.version);
    let plugin = PluginDiscovery::discover_plugin_dir(&dir)?;
    let m = &plugin.manifest;
    println!("runtime={:?} entry={}", m.runtime, m.entry);
    println!("capabilities={:?}", m.capabilities);
    println!("ui={}", serde_json::to_string_pretty(&m.ui)?);
    println!(
        "mcpServers={}",
        serde_json::to_string_pretty(&m.mcp_servers)?
    );
    for file in ["bin/poem-computer-use.exe", "web/index.html", "plugin.json"] {
        println!("{file}: {}", dir.join(file).is_file());
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
