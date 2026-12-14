use crate::{BridgeConfig, EngineKind, Error, Result};
use serde_json::json;
use std::path::Path;
/// Generate a new package without modifying the original agent installation.
pub fn generate(engine: EngineKind, destination: &Path, cwd: &Path) -> Result<()> {
    generate_with_launcher(engine, destination, cwd, &[])
}

/// Use the installed application as the bridge, without copying a second executable.
pub fn generate_with_launcher(
    engine: EngineKind,
    destination: &Path,
    cwd: &Path,
    prefix: &[String],
) -> Result<()> {
    if destination.exists() {
        return Err(Error::Config(
            "destination exists; refusing to overwrite a plugin".into(),
        ));
    }
    let name = match engine {
        EngineKind::Codex => "codex",
        EngineKind::Dsh => "dsh",
        EngineKind::Openclaw => "openclaw",
    };
    let mut config = json!({"engine":name,"cwd":cwd});
    if engine == EngineKind::Dsh {
        config["provider"] = json!("deepseek");
        config["model"] = json!("REPLACE_WITH_YOUR_MODEL");
    }
    if engine == EngineKind::Openclaw {
        config["endpoint"] = json!("ws://127.0.0.1:18789");
        config["tokenEnv"] = json!("OPENCLAW_GATEWAY_TOKEN");
        config["deviceKeyEnv"] = json!("POEM_OPENCLAW_DEVICE_SEED");
    }
    let _: BridgeConfig = serde_json::from_value(config.clone())?;
    std::fs::create_dir_all(destination)?;
    let host = std::env::current_exe()?;
    let mut arguments = prefix.to_vec();
    arguments.extend([
        "serve".into(),
        "--config".into(),
        "${PLUGIN_ROOT}/engine.json".into(),
    ]);
    let files = [
        (
            "plugin.json",
            json!({"name":format!("{name}-agent-bridge"),"version":"0.1.0","description":"Incremental migration using the original agent runtime","mcpServers":"./mcp.json"}),
        ),
        ("engine.json", config),
        (
            "mcp.json",
            json!({"$schema":"https://agent-plugins.org/schemas/1.0.0/mcp.schema.json","mcpServers":{"agent":{"type":"stdio","command":host,"args":arguments}}}),
        ),
    ];
    for (file, value) in files {
        std::fs::write(destination.join(file), serde_json::to_vec_pretty(&value)?)?;
    }
    std::fs::write(
        destination.join("README.md"),
        format!(
            "# {name} migration bridge\n\nEdit engine.json before installation. Use an absolute executable path, or node plus the original CLI entry. Keep your original profiles, skills and session store in the original runtime. No account credentials or databases are copied.\n\nInstall this directory using Poem's existing plugin installer. Both CLI and GUI consume the same MCP server. The package references the installed application executable. Regenerate after moving that application or on another operating system.\n\nUse agent_run to execute and agent_history to replay events. Approval is requested through MCP elicitation; clients without elicitation are denied. DSH has no native approval RPC. JAR is intentionally excluded.\n"
        ),
    )?;
    Ok(())
}
