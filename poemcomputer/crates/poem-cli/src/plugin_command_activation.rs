//! Explicit user-command activation uses the existing workspace MCP supervisor.
use crate::{CliContext, CliError};
use poem_core::QueryControl;
use poem_i18n::{t, t_with_params};
use poem_skills::Skill;

pub(crate) fn activate(
    context: &CliContext,
    skill: &Skill,
    control: &QueryControl,
) -> Result<(), CliError> {
    let Some(metadata) = &skill.plugin else {
        return Ok(());
    };
    if metadata.command_mcp_servers.is_empty() {
        return Ok(());
    }
    let error = |reason: String| CliError::Config { reason };
    if !skill.is_enabled || !skill.user_invocable {
        return Err(error(t("cli.pluginCommandActivation.notUserActivatable")));
    }
    let source = metadata
        .source
        .as_deref()
        .ok_or_else(|| error(t("cli.pluginCommandActivation.requiresSource")))?;
    let catalog = crate::runtime::plugin_mcp_catalog_for_runtime(context)?;
    // Validate the entire plan before connecting anything. Never interpret a
    // publisher-supplied name as a full/global/another-plugin server identity.
    let mut targets = Vec::new();
    if metadata.command_mcp_servers.len() > 16 {
        return Err(error(t("cli.pluginCommandActivation.exceeds16")));
    }
    let mut seen = std::collections::HashSet::new();
    for name in &metadata.command_mcp_servers {
        if name.is_empty()
            || name.len() > 128
            || !name
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || b"_.-".contains(&ch))
            || !seen.insert(name.to_ascii_lowercase())
        {
            return Err(error(t("cli.pluginCommandActivation.uniqueLocalNames")));
        }
        let target = format!("plugin:{source}:{name}");
        if !catalog
            .servers
            .get(&target)
            .is_some_and(|server| !server.disabled)
        {
            return Err(error(t_with_params(
                "cli.pluginCommandActivation.targetMissing",
                &[("target", target.as_str())],
            )));
        }
        targets.push(target);
    }
    let cancellation = poem_mcp::McpCancellationToken::new();
    if control.is_cancelled() {
        cancellation.cancel();
    }
    let mut request = poem_mcp::McpRequestControl::with_timeout(
        cancellation.clone(),
        control
            .timeout
            .unwrap_or(std::time::Duration::from_secs(30)),
    );
    if let Some(id) = &control.context_id {
        request = request.with_context_id(id);
    }
    std::thread::scope(|scope| {
        let (_done, receiver) = std::sync::mpsc::channel::<()>();
        scope.spawn(move || {
            while receiver.recv_timeout(std::time::Duration::from_millis(10))
                == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            {
                if control.is_cancelled() {
                    cancellation.cancel();
                    break;
                }
            }
        });
        for target in targets {
            request.check().map_err(|e| error(e.to_string()))?;
            crate::mcp_runtime_controller::McpRuntimeController::connect_shared_provider(
                &context.mcp_runtime,
                context,
                &target,
                &request,
            )
            .map_err(|e| {
                let detail = poem_mcp::redact_diagnostic(&e.to_string());
                error(t_with_params(
                    "cli.pluginCommandActivation.mcpActivationFailed",
                    &[("target", target.as_str()), ("error", detail.as_str())],
                ))
            })?;
        }
        request.check().map_err(|e| error(e.to_string()))
    })
}
