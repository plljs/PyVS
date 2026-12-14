//! TUI 对共享 Capability Manifest 的只读投影。

use poem_protocol::CapabilityManifest;

pub fn render_capability_summary(manifest: &CapabilityManifest) -> Result<Vec<String>, String> {
    manifest.validate()?;
    let mut lines = vec![format!(
        "capability_schema_version={}",
        manifest.schema_version
    )];
    lines.push(format!(
        "capability_tools={}",
        manifest.tool_names.join(",")
    ));
    lines.push(format!(
        "capability_skills={}",
        manifest.skill_names.join(",")
    ));
    lines.push(format!(
        "capability_agents={}",
        manifest.agent_types.join(",")
    ));
    lines.push(format!(
        "capability_mcp_servers={}",
        manifest.mcp_servers_with_tools.join(",")
    ));
    lines.push(format!(
        "mcp_configured={} mcp_connected={} mcp_failed={}",
        manifest.mcp_servers_configured.join(","),
        manifest.mcp_servers_connected.join(","),
        manifest.mcp_servers_failed.join(",")
    ));
    lines.push(format!(
        "sandbox_configured={} sandbox_enabled={} sandbox_backend_available={} sandbox_selected_backend={} sandbox_degraded={}",
        manifest.sandbox_configured, manifest.sandbox_enabled, manifest.sandbox_backend_available,
        manifest.sandbox_selected_backend.as_deref().unwrap_or("<none>"), manifest.sandbox_degraded
    ));
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::{CAPABILITY_MANIFEST_SCHEMA_VERSION, CapabilityManifest};

    #[test]
    fn renders_shared_manifest_without_rediscovery() {
        let manifest: CapabilityManifest = serde_json::from_value(serde_json::json!({
            "schemaVersion": CAPABILITY_MANIFEST_SCHEMA_VERSION, "toolNames": ["Read"], "skillNames": [],
            "mcpServersConfigured": [], "mcpServersConnected": [], "mcpServersFailed": [],
            "mcpServerDiagnostics": [], "mcpServersWithTools": [], "agentTypes": [],
            "todoWriteAvailable": false, "taskUpdateAvailable": false, "sandboxEnabled": false,
            "sandboxConfigured": false, "sandboxBackendAvailable": false, "sandboxSelectedBackend": null,
            "sandboxFailIfUnavailable": false, "sandboxAllowUnsandboxedCommands": false,
            "sandboxDegraded": false, "sandboxBackends": [], "capabilityPolicyActive": false, "isSubAgent": false,
            // Snapshots written before Computer Use became a plugin still carry this object; it
            // must be ignored rather than rejected.
            "computerUse": {"configured": false, "ready": false}
        })).unwrap();
        let lines = render_capability_summary(&manifest).unwrap();
        assert!(lines.iter().any(|line| line == "capability_tools=Read"));
        assert!(!lines.iter().any(|line| line.contains("computer_use")));
    }
}
