//! 由 `poem-config` 支持的 GUI MCP 适配器。
//!
//! GUI 不应使用独立 schema 解析 `.poemrc.json`。本模块
//! 复用 TUI/CLI 配置解析器并暴露 UI 友好的 MCP 服务器条目。

use poem_config::{McpServerConfig, ProjectConfig};
use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiMcpServer {
    pub id: String,
    pub name: String,
    pub status: String,
    #[serde(rename = "type")]
    pub server_type: String,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub tool_count: Option<usize>,
    #[serde(default)]
    pub resource_count: Option<usize>,
}

pub fn load_project_mcp_server_configs(
    working_directory: &Path,
) -> Result<BTreeMap<String, McpServerConfig>, String> {
    let path = working_directory.join(".poemrc.json");
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let content = std::fs::read_to_string(&path).map_err(|error| {
        t_with_params("guiCore.mcp.readFailed", &[("error", &error.to_string())])
    })?;
    let project = ProjectConfig::parse_legacy_json_sample(&content).map_err(|error| {
        t_with_params("guiCore.mcp.parseFailed", &[("error", &error.to_string())])
    })?;
    Ok(project.mcp_servers)
}

pub fn discover_project_mcp_servers(working_directory: &Path) -> Vec<GuiMcpServer> {
    let poemrc_path = working_directory.join(".poemrc.json");
    let configs = match load_project_mcp_server_configs(working_directory) {
        Ok(configs) => configs,
        Err(error) => {
            return vec![GuiMcpServer {
                id: "invalid".to_string(),
                name: ".poemrc.json".to_string(),
                status: "invalid".to_string(),
                server_type: "file".to_string(),
                source_path: Some(poemrc_path.display().to_string()),
                detail: Some(error),
                command: None,
                url: None,
                disabled: false,
                tool_count: None,
                resource_count: None,
            }];
        }
    };

    // MCP services are discovered from installed plugins/PVIX packages.
    let mut servers = configs
        .into_iter()
        .map(|(name, config)| gui_mcp_server_from_config(name, config, &poemrc_path))
        .collect::<Vec<_>>();
    if servers.is_empty() && !poemrc_path.exists() {
        servers.push(GuiMcpServer {
            id: "none".to_string(),
            name: t("guiCore.mcp.notConfigured"),
            status: "not_configured".to_string(),
            server_type: "none".to_string(),
            source_path: Some(poemrc_path.display().to_string()),
            detail: Some(t("guiCore.mcp.noPoemrc")),
            command: None,
            url: None,
            disabled: false,
            tool_count: None,
            resource_count: None,
        });
    }
    servers.sort_by(|a, b| a.name.cmp(&b.name));
    servers
}

fn gui_mcp_server_from_config(
    name: String,
    config: McpServerConfig,
    source_path: &Path,
) -> GuiMcpServer {
    let server_type = config
        .transport
        .clone()
        .unwrap_or_else(|| "stdio".to_string());
    let status = if config.disabled {
        "disabled"
    } else {
        "configured"
    };
    let detail = if config.disabled {
        t("guiCore.mcp.disabled")
    } else {
        t("guiCore.mcp.waitingConnection")
    };
    GuiMcpServer {
        id: name.clone(),
        name,
        status: status.to_string(),
        server_type,
        source_path: Some(source_path.display().to_string()),
        detail: Some(detail),
        command: config.command,
        url: config.url,
        disabled: config.disabled,
        tool_count: None,
        resource_count: None,
    }
}
