//! 状态模块。
//!
//! 旧版 TS `/status` 是 local-jsx 命令，打开 `<Settings defaultTab="Status" />`。
//! Rust CLI 无 Ink Settings 时输出与 Status 标签相关的**只读**运行时摘要（配置、模型、
//! provider、MCP、插件、会话目录、权限模式等），来源与 `doctor` 检查一致，不伪造账户订阅 UI。

use crate::doctor::{DiagnosticStatus, diagnostic_checks};
use crate::{CliContext, CliError};
use poem_i18n::t;
use poem_protocol::SessionId;

/// 渲染状态命令输出。
pub fn render_status(context: &CliContext) -> Result<String, CliError> {
    let checks = diagnostic_checks(context);
    let pass = checks
        .iter()
        .filter(|c| c.status == DiagnosticStatus::Pass)
        .count();
    let warn = checks
        .iter()
        .filter(|c| c.status == DiagnosticStatus::Warn)
        .count();
    let fail = checks
        .iter()
        .filter(|c| c.status == DiagnosticStatus::Fail)
        .count();

    let mut lines = Vec::new();
    lines.push(t("cli.status.header"));
    lines.push("legacy_type=local-jsx".to_string());
    lines.push("legacy_settings_tab=Status".to_string());
    lines.push("settings_ui=not-rendered".to_string());
    lines
        .push("diagnostics_source=doctor_checks; account_subscription_ui=not-rendered".to_string());
    lines.push(
        "TS equivalent: Settings defaultTab=\"Status\"; full account/subscription UI is TUI/Settings only"
            .to_string(),
    );
    lines.push(String::new());
    lines.push(format!(
        "workspace={}",
        context.workspace_root.to_string_lossy()
    ));
    lines.push(format!(
        "permission_mode={}",
        context.runtime_config.permission_mode
    ));
    let model = context
        .config
        .get("model")
        .cloned()
        .or_else(|| context.runtime_config.project.api.model.clone())
        .unwrap_or_else(|| "<unset>".to_string());
    lines.push(format!("model={model}"));
    lines.push(format!(
        "provider_runtime={}",
        context.runtime_config.provider
    ));
    lines.push(format!(
        "mcp_servers_configured={}",
        context.mcp_servers.len()
    ));
    lines.push(format!(
        "mcp_manager_attached={}",
        context.mcp_server_manager.is_some()
    ));
    lines.push(format!("plugin_snapshot_count={}", context.plugins.len()));
    lines.push(format!("session_snapshot_count={}", context.sessions.len()));
    lines.push(format!(
        "interactive={} allow_write={}",
        context.interactive, context.allow_write
    ));
    if let Ok(session_id) = SessionId::new("status")
        && let Ok(snapshot) = crate::runtime::runtime_capability_snapshot(context, &session_id)
    {
        lines.extend(
            poem_tui::render_capability_summary(&snapshot)
                .map_err(|reason| CliError::Config { reason })?,
        );
        for diagnostic in &snapshot.mcp_server_diagnostics {
            lines.push(format!(
                "mcp_server name={} transport={} state={} tools={} resources={} prompts={} error={}",
                diagnostic.name,
                diagnostic.transport,
                diagnostic.state,
                diagnostic.tool_count,
                diagnostic.resource_count,
                diagnostic.prompt_count,
                diagnostic.error.as_deref().unwrap_or("<none>"),
            ));
        }
        lines.push(format!(
            "capability_agents={}",
            snapshot.agent_types.join(",")
        ));
        lines.push(format!(
            "todo_write_available={} task_update_available={} sandbox_configured={} sandbox_enabled={} sandbox_backend_available={} sandbox_selected_backend={} sandbox_fail_if_unavailable={} sandbox_allow_unsandboxed_commands={} sandbox_degraded={} capability_policy_active={} is_sub_agent={}",
            snapshot.todo_write_available,
            snapshot.task_update_available,
            snapshot.sandbox_configured,
            snapshot.sandbox_enabled,
            snapshot.sandbox_backend_available,
            snapshot.sandbox_selected_backend.as_deref().unwrap_or("<none>"),
            snapshot.sandbox_fail_if_unavailable,
            snapshot.sandbox_allow_unsandboxed_commands,
            snapshot.sandbox_degraded,
            snapshot.capability_policy_active,
            snapshot.is_sub_agent,
        ));
        lines.push(format!(
            "sandbox_backends={}",
            snapshot
                .sandbox_backends
                .iter()
                .map(|backend| format!("{}:{}", backend.name, backend.available))
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
    lines.push(String::new());
    lines.push(format!(
        "health: {} pass, {} warn, {} fail (see /doctor for detail)",
        pass, warn, fail
    ));
    for check in &checks {
        lines.push(format!(
            "  [{}] {} — {}",
            check.status.label(),
            check.name,
            check.detail
        ));
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_renders_read_only_summary_without_fail_closed() {
        let context = CliContext::snapshot();
        let output = render_status(&context).unwrap();
        assert!(output.contains("PoemAI status (CLI read-only)"));
        assert!(output.contains("legacy_type=local-jsx"));
        assert!(output.contains("legacy_settings_tab=Status"));
        assert!(output.contains("settings_ui=not-rendered"));
        assert!(output.contains("diagnostics_source=doctor_checks"));
        assert!(output.contains("Settings defaultTab=\"Status\""));
        assert!(output.contains("workspace="));
        assert!(output.contains("permission_mode="));
        assert!(output.contains("capability_tools="));
        assert!(output.contains("health:"));
        assert!(!output.contains("status: fail-closed"));
    }
}
