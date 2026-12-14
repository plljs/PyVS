//! GUI、TUI 与 CLI 共享的运行时能力清单协议。

use serde::{Deserialize, Serialize};

pub const CAPABILITY_MANIFEST_SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityManifest {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub tool_names: Vec<String>,
    pub skill_names: Vec<String>,
    pub mcp_servers_configured: Vec<String>,
    pub mcp_servers_connected: Vec<String>,
    pub mcp_servers_failed: Vec<String>,
    pub mcp_server_diagnostics: Vec<McpServerCapabilityDiagnostic>,
    pub mcp_servers_with_tools: Vec<String>,
    pub agent_types: Vec<String>,
    pub todo_write_available: bool,
    pub task_update_available: bool,
    pub sandbox_enabled: bool,
    pub sandbox_configured: bool,
    pub sandbox_backend_available: bool,
    pub sandbox_selected_backend: Option<String>,
    pub sandbox_fail_if_unavailable: bool,
    pub sandbox_allow_unsandboxed_commands: bool,
    pub sandbox_degraded: bool,
    pub sandbox_backends: Vec<SandboxBackendCapability>,
    pub capability_policy_active: bool,
    pub is_sub_agent: bool,
}

impl CapabilityManifest {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != CAPABILITY_MANIFEST_SCHEMA_VERSION {
            return Err(format!(
                "unsupported capability manifest schema {}",
                self.schema_version
            ));
        }
        validate_sorted_unique("tool_names", &self.tool_names)?;
        validate_sorted_unique("skill_names", &self.skill_names)?;
        validate_sorted_unique("agent_types", &self.agent_types)?;
        validate_sorted_unique("mcp_servers_configured", &self.mcp_servers_configured)?;
        validate_sorted_unique("mcp_servers_connected", &self.mcp_servers_connected)?;
        validate_sorted_unique("mcp_servers_failed", &self.mcp_servers_failed)?;
        validate_sorted_unique("mcp_servers_with_tools", &self.mcp_servers_with_tools)?;
        if self.sandbox_fail_if_unavailable && self.sandbox_allow_unsandboxed_commands {
            return Err(
                "sandbox cannot fail if unavailable and allow unsandboxed commands".to_string(),
            );
        }
        if self.sandbox_degraded
            && (!self.sandbox_enabled
                || self.sandbox_backend_available
                || self.sandbox_fail_if_unavailable
                || !self.sandbox_allow_unsandboxed_commands)
        {
            return Err(
                "sandbox_degraded requires enabled, unavailable backend and explicit unsandboxed fallback"
                    .to_string(),
            );
        }
        Ok(())
    }
}

fn validate_sorted_unique(name: &str, values: &[String]) -> Result<(), String> {
    if values.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(format!("{name} must be sorted and unique"));
    }
    Ok(())
}

const fn default_schema_version() -> u32 {
    CAPABILITY_MANIFEST_SCHEMA_VERSION
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpHostSupervisorDiagnostic {
    pub state: String,
    pub consecutive_failures: u32,
    pub failure_budget: u32,
    pub retry_after_ms: u64,
    pub manual_retry_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerCapabilityDiagnostic {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor: Option<McpHostSupervisorDiagnostic>,
    pub name: String,
    pub transport: String,
    pub state: String,
    pub tool_count: usize,
    pub resource_count: usize,
    pub prompt_count: usize,
    #[serde(default)]
    pub generation: u64,
    #[serde(default = "default_mcp_oauth_state")]
    pub oauth_state: String,
    pub error: Option<String>,
}

fn default_mcp_oauth_state() -> String {
    "not_started".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxBackendCapability {
    pub name: String,
    pub available: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsorted_capability_lists() {
        let manifest = CapabilityManifest {
            schema_version: CAPABILITY_MANIFEST_SCHEMA_VERSION,
            tool_names: vec!["Write".into(), "Read".into()],
            skill_names: vec![],
            mcp_servers_configured: vec![],
            mcp_servers_connected: vec![],
            mcp_servers_failed: vec![],
            mcp_server_diagnostics: vec![],
            mcp_servers_with_tools: vec![],
            agent_types: vec![],
            todo_write_available: false,
            task_update_available: false,
            sandbox_enabled: false,
            sandbox_configured: false,
            sandbox_backend_available: false,
            sandbox_selected_backend: None,
            sandbox_fail_if_unavailable: false,
            sandbox_allow_unsandboxed_commands: false,
            sandbox_degraded: false,
            sandbox_backends: vec![],
            capability_policy_active: false,
            is_sub_agent: false,
        };
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn rejects_contradictory_sandbox_capabilities() {
        let mut manifest: CapabilityManifest = serde_json::from_value(serde_json::json!({
            "schemaVersion": CAPABILITY_MANIFEST_SCHEMA_VERSION,
            "toolNames": [], "skillNames": [], "mcpServersConfigured": [],
            "mcpServersConnected": [], "mcpServersFailed": [], "mcpServerDiagnostics": [],
            "mcpServersWithTools": [], "agentTypes": [], "todoWriteAvailable": false,
            "taskUpdateAvailable": false, "sandboxEnabled": true, "sandboxConfigured": true,
            "sandboxBackendAvailable": false, "sandboxSelectedBackend": null,
            "sandboxFailIfUnavailable": true, "sandboxAllowUnsandboxedCommands": true,
            "sandboxDegraded": false, "sandboxBackends": [], "capabilityPolicyActive": false,
            "isSubAgent": false
        }))
        .unwrap();

        assert!(manifest.validate().is_err());
        manifest.sandbox_allow_unsandboxed_commands = false;
        assert!(manifest.validate().is_ok());
    }
}
