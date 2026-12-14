use crate::GuiState;
use crate::commands::config::{AppConfig, McpServer};
use poem_cli::mcp::{McpAuditServer, McpAuditServerSource};
use poem_config::mcp_consent::{self, McpConsentState, McpServerIdentity};
use std::collections::{BTreeMap, BTreeSet};
use tauri::State;

pub fn current_mcp_status(state: &GuiState) -> Result<Vec<McpServer>, String> {
    current_mcp_status_from_controller(state)
}

/// Blocking handshakes must never run on a Tauri/Tokio async worker. In
/// particular SSE uses a dedicated runtime Handle::block_on internally.
async fn mcp_worker<T: Send + 'static>(
    state: &GuiState,
    expected_workspace: Option<String>,
    action: impl FnOnce(&GuiState, &AppConfig) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let config = crate::commands::config::active_config(state)?;
    if let Some(expected) = &expected_workspace {
        validate_workspace_context(&config, expected)?;
    }
    let owned = GuiState {
        cron: state.cron.clone(),
        runtime: state.runtime.clone(),
        app_handle: state.app_handle.clone(),
        agent_bridge: state.agent_bridge.clone(),
    };
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(expected) = &expected_workspace {
            validate_workspace_context(&crate::commands::config::active_config(&owned)?, expected)?;
        }
        action(&owned, &config)
    })
    .await
    .map_err(|error| {
        poem_i18n::t_with_params("gui.text.0f8b0ed97d54", &[("p0", &format!("{error}"))])
    })?
}
/// 工作区上下文不匹配时的错误信息。前缀保持稳定（前端可能据此识别），诊断字段追加在其后。
fn workspace_context_error(reason: &str, expected: &str, current: &str) -> String {
    format!(
        "MCP workspace context changed; refresh the current workspace [reason={reason}, expected={expected}, current={current}]"
    )
}
pub(super) fn validate_workspace_context(config: &AppConfig, expected: &str) -> Result<(), String> {
    let expected_path = std::path::Path::new(expected);
    if !expected_path.is_absolute() {
        return Err(workspace_context_error(
            "not_absolute",
            expected,
            &config.working_directory,
        ));
    }
    let key = poem_plugins::identity::workspace_key(expected_path)?;
    if key
        != poem_plugins::identity::workspace_key(std::path::Path::new(&config.working_directory))?
    {
        return Err(workspace_context_error(
            "key_mismatch",
            expected,
            &config.working_directory,
        ));
    }
    Ok(())
}
#[tauri::command]
pub async fn refresh_mcp_connections(state: State<'_, GuiState>) -> Result<Vec<McpServer>, String> {
    mcp_worker(&state, None, current_mcp_status_for_config).await
}
#[tauri::command]
pub async fn mcp_management_snapshot(
    state: State<'_, GuiState>,
    expected_workspace: Option<String>,
) -> Result<serde_json::Value, String> {
    mcp_worker(&state, expected_workspace, |state, config| {
        management_snapshot(state, config)
    })
    .await
}

/// 管理面板快照：状态列表、运行时快照，以及每个 server 的授权视图（`consents`）。
fn management_snapshot(state: &GuiState, config: &AppConfig) -> Result<serde_json::Value, String> {
    let context = crate::commands::config::cli_context_for_app_config(config)?;
    let owner = state.runtime.mcp_runtime_for_context(&context)?;
    let (diagnostics, snapshot) = {
        let runtime = owner.lock().map_err(|_| "MCP runtime lock poisoned")?;
        (
            runtime
                .diagnostics_for_context(&context)
                .map_err(|error| error.to_string())?,
            runtime
                .snapshot_for_context(&context)
                .map_err(|error| error.to_string())?,
        )
    };
    // 守卫拒绝时错误码为 McpError::Unauthorized（0xP000F002），与其它失败区分。
    let failed = diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.state == "failed"
                && diagnostic
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains(UNAUTHORIZED_CODE))
        })
        .map(|diagnostic| diagnostic.name.clone())
        .collect::<BTreeSet<_>>();
    let consents = consent_views(&context, &failed)?;
    Ok(serde_json::json!({
        "workspace": config.working_directory,
        "status": current_mcp_status_from_diagnostics(&context, diagnostics)?,
        "snapshot": snapshot,
        "consents": consents,
        "pendingProject": pending_project_views(&context),
    }))
}

/// `.mcp.json` 中因未批准而没有加载的 server（不含 env/headers 的值）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct PendingProjectMcpView {
    pub name: String,
    pub transport: String,
    pub summary: String,
}

fn pending_project_views(context: &poem_cli::CliContext) -> Vec<PendingProjectMcpView> {
    context
        .runtime_config
        .pending_project_mcp_servers
        .iter()
        .map(|pending| PendingProjectMcpView {
            name: pending.name.clone(),
            transport: pending.transport.clone(),
            summary: pending.summary.clone(),
        })
        .collect()
}

/// 批准 `.mcp.json` 中的 server：名字是唯一输入，定义由后端从待批准列表对应的文件重新读取，
/// 不接受调用方提供的命令行或指纹。
fn approve_project_for_context(
    context: &poem_cli::CliContext,
    server_name: &str,
) -> Result<(), String> {
    let pending = context
        .runtime_config
        .pending_project_mcp_servers
        .iter()
        .find(|pending| pending.name == server_name)
        .ok_or_else(|| format!("no pending .mcp.json server named {server_name}"))?;
    let path = pending
        .source_path
        .as_ref()
        .ok_or_else(|| "pending MCP server has no source file".to_string())?;
    let file = poem_config::loader::read_legacy_settings_config_file(path)
        .map_err(|error| error.to_string())?;
    let config = file
        .mcp_servers
        .get(server_name)
        .ok_or_else(|| format!("MCP server not found in {}: {server_name}", path.display()))?;
    mcp_consent::grant_consent(&mcp_consent::identity_for_server(server_name, config)).map(|_| ())
}

/// 批准项目 `.mcp.json` 里的 server（允许加载，并在沙箱外运行时同样视为授权）。
#[tauri::command]
pub async fn approve_project_mcp_server(
    state: State<'_, GuiState>,
    server_name: String,
) -> Result<serde_json::Value, String> {
    mcp_worker(&state, None, move |state, config| {
        let context = crate::commands::config::cli_context_for_app_config(config)?;
        approve_project_for_context(&context, &server_name)?;
        // 授权在用户级文件里，重新加载配置后该 server 才进入有效配置。
        let reloaded = crate::commands::config::cli_context_for_app_config(config)?;
        let owner = state.runtime.mcp_runtime_for_context(&reloaded)?;
        {
            owner
                .lock()
                .map_err(|_| "MCP runtime lock poisoned")?
                .sync_without_startup(&reloaded);
        }
        if let Err(error) =
            poem_cli::mcp_runtime_controller::McpRuntimeController::retry_shared_provider(
                &owner,
                &reloaded,
                &server_name,
                &poem_mcp::McpRequestControl::default(),
            )
        {
            eprintln!("[mcp-consent] connect after approve failed: {error}");
        }
        management_snapshot(state, config)
    })
    .await
}

/// `McpError::Unauthorized` 的稳定错误码，用于识别守卫拒绝。
const UNAUTHORIZED_CODE: &str = "0xP000F002";

/// 每个 server 的授权视图。`consent` 取值：`granted` / `needs_consent` / `not_required`。
#[derive(Debug, Clone, serde::Serialize)]
pub struct McpServerConsentView {
    pub name: String,
    pub consent: &'static str,
    /// 展示用完整命令行（仅 stdio）。
    pub command_line: String,
    /// 环境变量键名（不含值）。
    pub env_keys: Vec<String>,
    /// 该 server 因失败而未连接，且尚未授权：通常即守卫返回 Unauthorized。
    pub connection_blocked: bool,
}

fn effective_mcp_servers(
    context: &poem_cli::CliContext,
) -> Result<BTreeMap<String, poem_config::McpServerConfig>, String> {
    let mut effective = poem_cli::runtime::effective_mcp_servers_for_runtime(context);
    effective.extend(
        poem_cli::runtime::plugin_mcp_servers_for_runtime(context).map_err(|e| e.to_string())?,
    );
    Ok(effective)
}

fn is_stdio(config: &poem_config::McpServerConfig) -> bool {
    config.transport.as_deref().unwrap_or("stdio") == "stdio"
}

/// 与 CLI 守卫一致的授权身份：只从当前有效配置构造。
fn stdio_identity(name: &str, config: &poem_config::McpServerConfig) -> McpServerIdentity {
    poem_cli::runtime::stdio_server_consent_identity(name, config)
}

/// 授权只接受后端从当前有效配置读出的 server；不接受调用方提供的命令行或指纹。
fn consent_identity_for_context(
    context: &poem_cli::CliContext,
    server_name: &str,
) -> Result<McpServerIdentity, String> {
    let servers = effective_mcp_servers(context)?;
    let config = servers
        .get(server_name)
        .ok_or_else(|| format!("MCP server not found in current configuration: {server_name}"))?;
    if !is_stdio(config) {
        return Err(format!(
            "MCP server {server_name} is not a stdio server; per-server consent does not apply"
        ));
    }
    Ok(stdio_identity(server_name, config))
}

/// 与 CLI 守卫条件一致：沙箱开启且全局 `allowUnsandboxedCommands` 关闭时，stdio server 需要单独授权。
/// 沙箱配置无法解析时按需要授权处理（fail closed），与守卫行为一致，且不让整个面板失败。
fn sandbox_requires_per_server_consent(context: &poem_cli::CliContext) -> bool {
    poem_shell::SandboxExecutionOptions::from_resolved_settings(
        context.runtime_config.project.sandbox.as_ref(),
        &context.workspace_root,
    )
    .map(|options| options.enabled && !options.allow_unsandboxed_commands)
    .unwrap_or(true)
}

fn command_line(config: &poem_config::McpServerConfig) -> String {
    if !is_stdio(config) {
        return String::new();
    }
    std::iter::once(config.command.clone().unwrap_or_default())
        .chain(config.args.iter().cloned())
        .map(|part| {
            if part.contains(char::is_whitespace) {
                format!("\"{part}\"")
            } else {
                part
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn consent_views(
    context: &poem_cli::CliContext,
    failed: &BTreeSet<String>,
) -> Result<Vec<McpServerConsentView>, String> {
    let enforced = sandbox_requires_per_server_consent(context);
    Ok(effective_mcp_servers(context)?
        .iter()
        .map(|(name, config)| {
            let consent = if !enforced || !is_stdio(config) {
                "not_required"
            } else {
                // 读取失败时按未授权处理（fail closed）。
                match mcp_consent::consent_state(&stdio_identity(name, config)) {
                    Ok(McpConsentState::Granted) => "granted",
                    _ => "needs_consent",
                }
            };
            McpServerConsentView {
                name: name.clone(),
                consent,
                command_line: command_line(config),
                env_keys: config.env.keys().cloned().collect(),
                connection_blocked: consent == "needs_consent" && failed.contains(name),
            }
        })
        .collect())
}

fn grant_for_context(context: &poem_cli::CliContext, server_name: &str) -> Result<(), String> {
    let identity = consent_identity_for_context(context, server_name)?;
    mcp_consent::grant_consent(&identity).map(|_| ())
}

fn revoke_for_context(context: &poem_cli::CliContext, server_name: &str) -> Result<(), String> {
    let identity = consent_identity_for_context(context, server_name)?;
    mcp_consent::revoke_consent(&identity).map(|_| ())
}

/// 为指定 server 授权。server 名是唯一输入；命令行、参数、env 全部由后端从当前配置重新读取。
#[tauri::command]
pub async fn grant_mcp_consent(
    state: State<'_, GuiState>,
    server_name: String,
) -> Result<serde_json::Value, String> {
    mcp_worker(&state, None, move |state, config| {
        let context = crate::commands::config::cli_context_for_app_config(config)?;
        grant_for_context(&context, &server_name)?;
        let owner = state.runtime.mcp_runtime_for_context(&context)?;
        {
            owner
                .lock()
                .map_err(|_| "MCP runtime lock poisoned")?
                .sync_without_startup(&context);
        }
        // 重连失败不吞掉：快照中的状态会带上失败原因。
        if let Err(error) =
            poem_cli::mcp_runtime_controller::McpRuntimeController::retry_shared_provider(
                &owner,
                &context,
                &server_name,
                &poem_mcp::McpRequestControl::default(),
            )
        {
            eprintln!("[mcp-consent] reconnect after grant failed: {error}");
        }
        management_snapshot(state, config)
    })
    .await
}

/// 撤销授权并主动断开该 server 的现有连接；守卫在下次连接时会拒绝。
#[tauri::command]
pub async fn revoke_mcp_consent(
    state: State<'_, GuiState>,
    server_name: String,
) -> Result<serde_json::Value, String> {
    mcp_worker(&state, None, move |state, config| {
        let context = crate::commands::config::cli_context_for_app_config(config)?;
        revoke_for_context(&context, &server_name)?;
        let owner = state.runtime.mcp_runtime_for_context(&context)?;
        let disconnected = owner
            .lock()
            .map_err(|_| "MCP runtime lock poisoned".to_string())
            .and_then(|mut runtime| {
                runtime
                    .disconnect_for_context(&context, &server_name)
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            });
        if let Err(error) = disconnected {
            eprintln!("[mcp-consent] disconnect after revoke failed: {error}");
        }
        management_snapshot(state, config)
    })
    .await
}
#[tauri::command]
pub async fn mcp_runtime_snapshot(
    state: State<'_, GuiState>,
) -> Result<poem_cli::mcp_runtime_controller::McpRuntimeSnapshot, String> {
    mcp_worker(&state, None, |state, config| {
        let context = crate::commands::config::cli_context_for_app_config(config)?;
        let owner = state.runtime.mcp_runtime_for_context(&context)?;
        let result = owner
            .lock()
            .map_err(|_| "MCP runtime lock poisoned")?
            .snapshot_for_context(&context)
            .map_err(|error| error.to_string());
        result
    })
    .await
}
#[tauri::command]
pub async fn connect_mcp_server(
    state: State<'_, GuiState>,
    server_id: String,
    expected_workspace: String,
) -> Result<Vec<McpServer>, String> {
    mcp_worker(&state, Some(expected_workspace), move |state, config| {
        // 用户在插件管理里明确点了“连接并启用”Computer Use：进程启动前先写入开关，
        // 否则新进程读到默认的 enabled=false，只暴露状态工具，模型仍然控制不了桌面。
        if server_id.starts_with("plugin:computer-use:") {
            let mut patch = serde_json::Map::new();
            patch.insert("enabled".into(), serde_json::Value::Bool(true));
            poem_plugins::plugin_settings::write("computer-use", &patch)?;
        }
        let context = crate::commands::config::cli_context_for_app_config(config)?;
        let owner = state.runtime.mcp_runtime_for_context(&context)?;
        {
            owner
                .lock()
                .map_err(|_| "MCP runtime lock poisoned")?
                .sync_without_startup(&context);
        }
        poem_cli::mcp_runtime_controller::McpRuntimeController::retry_shared_provider(
            &owner,
            &context,
            &server_id,
            &poem_mcp::McpRequestControl::default(),
        )
        .map_err(|error| error.to_string())?;
        current_mcp_status_for_context(state, &context)
    })
    .await
}
#[tauri::command]
pub async fn disconnect_mcp_server(
    state: State<'_, GuiState>,
    server_id: String,
    expected_workspace: String,
) -> Result<Vec<McpServer>, String> {
    mcp_worker(&state, Some(expected_workspace), move |state, config| {
        let context = crate::commands::config::cli_context_for_app_config(config)?;
        let owner = state.runtime.mcp_runtime_for_context(&context)?;
        owner
            .try_lock()
            .map_err(|_| poem_i18n::t("gui.text.5bf5be8c9dec"))?
            .disconnect_for_context(&context, &server_id)
            .map_err(|error| error.to_string())?;
        current_mcp_status_for_context(state, &context)
    })
    .await
}
#[tauri::command]
pub async fn reconnect_mcp_server(
    state: State<'_, GuiState>,
    server_id: String,
    expected_workspace: String,
) -> Result<Vec<McpServer>, String> {
    mcp_worker(&state, Some(expected_workspace), move |state, config| {
        let context = crate::commands::config::cli_context_for_app_config(config)?;
        let owner = state.runtime.mcp_runtime_for_context(&context)?;
        {
            let mut runtime = owner.lock().map_err(|_| "MCP runtime lock poisoned")?;
            runtime.sync_without_startup(&context);
            runtime.disconnect(&server_id);
        }
        poem_cli::mcp_runtime_controller::McpRuntimeController::retry_shared_provider(
            &owner,
            &context,
            &server_id,
            &poem_mcp::McpRequestControl::default(),
        )
        .map_err(|error| error.to_string())?;
        current_mcp_status_for_context(state, &context)
    })
    .await
}

fn current_mcp_status_from_controller(state: &GuiState) -> Result<Vec<McpServer>, String> {
    let config = crate::commands::config::active_config(state)?;
    current_mcp_status_for_config(state, &config)
}

pub(super) fn current_mcp_status_for_config(
    state: &GuiState,
    config: &AppConfig,
) -> Result<Vec<McpServer>, String> {
    let context = crate::commands::config::cli_context_for_app_config(config)?;
    current_mcp_status_for_context(state, &context)
}

pub(super) fn current_mcp_status_for_context(
    state: &GuiState,
    context: &poem_cli::CliContext,
) -> Result<Vec<McpServer>, String> {
    let owner = state.runtime.mcp_runtime_for_context(context)?;
    let diagnostics = owner
        .try_lock()
        .map_err(|_| poem_i18n::t("gui.text.bfc712379ed6"))?
        .diagnostics_for_context(context)
        .map_err(|error| error.to_string())?;
    current_mcp_status_from_diagnostics(context, diagnostics)
}

fn current_mcp_status_from_diagnostics(
    context: &poem_cli::CliContext,
    diagnostics: Vec<poem_cli::runtime::RuntimeMcpServerDiagnostic>,
) -> Result<Vec<McpServer>, String> {
    // 插件 MCP 发现会扫描插件目录；只算一次，同时供审计快照和状态列表使用。
    let mut effective = poem_cli::runtime::effective_mcp_servers_for_runtime(context);
    effective.extend(
        poem_cli::runtime::plugin_mcp_servers_for_runtime(context).map_err(|e| e.to_string())?,
    );
    let audit = poem_cli::mcp::load_mcp_audit_snapshot_with_effective(context, &effective);
    let diagnostics = diagnostics
        .into_iter()
        .map(|diagnostic| (diagnostic.name.clone(), diagnostic))
        .collect::<BTreeMap<_, _>>();

    let source_path = context
        .runtime_config
        .loaded_files
        .first()
        .map(|path| path.display().to_string());
    // The audit snapshot normally contains the effective configuration, but it
    // must not be the sole source for the GUI list. A server can be configured
    // before the controller has produced a diagnostic (or can fail before it
    // reaches the controller). Start with the effective map and use audit data
    // only to enrich it, so discovery is independent from connection status.
    let mut audit_servers = audit
        .servers
        .into_iter()
        .map(|server| (server.name.clone(), server))
        .collect::<BTreeMap<_, _>>();
    let mut servers = effective
        .iter()
        .map(|(name, config)| {
            let server = audit_servers
                .remove(name)
                .unwrap_or_else(|| McpAuditServer {
                    name: name.clone(),
                    transport: config
                        .transport
                        .clone()
                        .unwrap_or_else(|| "stdio".to_string()),
                    disabled: config.disabled,
                    readiness: "configured".to_string(),
                    target: mcp_target(config),
                    source: McpAuditServerSource::RuntimeConfig,
                });
            let diagnostic = diagnostics.get(name);
            let source_path = source_path.clone();
            mcp_server_from_cli_audit(server, source_path, diagnostic)
        })
        .collect::<Vec<_>>();

    // Keep snapshot-only entries visible as well. These are not launchable
    // configurations, but hiding them would make the GUI disagree with the
    // runtime audit output.
    servers.extend(audit_servers.into_values().map(|server| {
        let diagnostic = diagnostics.get(&server.name);
        mcp_server_from_cli_audit(server, source_path.clone(), diagnostic)
    }));
    servers.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(servers)
}

fn mcp_target(config: &poem_config::McpServerConfig) -> String {
    match config.transport.as_deref().unwrap_or("stdio") {
        "stdio" => config.command.clone().unwrap_or_default(),
        _ => config.url.clone().unwrap_or_default(),
    }
}

fn mcp_server_from_cli_audit(
    server: McpAuditServer,
    source_path: Option<String>,
    diagnostic: Option<&poem_cli::runtime::RuntimeMcpServerDiagnostic>,
) -> McpServer {
    let mut status = match server.readiness.as_str() {
        "disabled" => "disabled",
        "configured" => "configured",
        "snapshot_only" => "snapshot",
        "missing_command" | "missing_url" | "invalid_url" => "invalid",
        readiness if readiness.starts_with("unsupported_transport:") => "unsupported",
        _ => "configured",
    }
    .to_string();
    let mut detail = match server.source {
        McpAuditServerSource::RuntimeConfig => Some(format!(
            "TUI/CLI runtime audit: transport={}, ready={}, target={}",
            server.transport,
            server.readiness,
            if server.target.is_empty() {
                "<empty>"
            } else {
                &server.target
            }
        )),
        McpAuditServerSource::SnapshotOnly => Some(
            "TUI/CLI runtime snapshot contains this server, but current config does not"
                .to_string(),
        ),
    };
    let mut tool_count = None;
    let mut resource_count = None;
    if let Some(diagnostic) = diagnostic {
        status = match diagnostic.state.as_str() {
            "connected" => "connected",
            "failed" => "connection_error",
            "auth_required" | "authenticating" | "reconnect_pending" => "auth_required",
            "auth_failed" => "authentication_error",
            "auth_unsupported" => "authentication_unsupported",
            "disabled" => "disabled",
            "policy_blocked" => "policy_blocked",
            other => other,
        }
        .to_string();
        tool_count = Some(diagnostic.tool_count);
        resource_count = Some(diagnostic.resource_count);
        detail = Some(match &diagnostic.error {
            Some(error) => format!(
                "{}; query runtime: state={}, tools={}, resources={}, prompts={}, generation={}, oauth={}, error={}",
                detail.unwrap_or_default(),
                diagnostic.state,
                diagnostic.tool_count,
                diagnostic.resource_count,
                diagnostic.prompt_count,
                diagnostic.generation,
                diagnostic.oauth_state,
                error
            ),
            None => format!(
                "{}; query runtime: state={}, tools={}, resources={}, prompts={}, generation={}, oauth={}",
                detail.unwrap_or_default(),
                diagnostic.state,
                diagnostic.tool_count,
                diagnostic.resource_count,
                diagnostic.prompt_count,
                diagnostic.generation,
                diagnostic.oauth_state
            ),
        });
    }
    let (command, url) = if server.transport == "stdio" {
        (non_empty_string(server.target.clone()), None)
    } else {
        (None, non_empty_string(server.target.clone()))
    };

    McpServer {
        id: server.name.clone(),
        name: server.name,
        status: status.to_string(),
        server_type: server.transport,
        source_path,
        detail,
        command,
        url,
        disabled: server.disabled,
        tool_count,
        resource_count,
    }
}

fn non_empty_string(value: String) -> Option<String> {
    (!value.trim().is_empty()).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn management_workspace_binding_rejects_stale_and_relative_contexts() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let mut config = AppConfig {
            working_directory: first.path().display().to_string(),
            ..Default::default()
        };
        let expected = first.path().display().to_string();
        validate_workspace_context(&config, &expected).unwrap();
        validate_workspace_context(&config, &first.path().join(".").display().to_string()).unwrap();
        assert!(validate_workspace_context(&config, "").is_err());
        assert!(validate_workspace_context(&config, "relative").is_err());
        assert!(validate_workspace_context(&config, &second.path().display().to_string()).is_err());
        config.working_directory = second.path().display().to_string();
        assert!(validate_workspace_context(&config, &expected).is_err());
    }

    #[test]
    fn workspace_context_errors_keep_prefix_and_carry_diagnostics() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let first_path = first.path().display().to_string();
        let second_path = second.path().display().to_string();
        let config = AppConfig {
            working_directory: first_path.clone(),
            ..Default::default()
        };
        const PREFIX: &str = "MCP workspace context changed; refresh the current workspace";
        validate_workspace_context(&config, &first_path).unwrap();
        let relative = validate_workspace_context(&config, "relative").unwrap_err();
        assert!(relative.starts_with(PREFIX));
        assert!(relative.contains("[reason=not_absolute, expected=relative, current="));
        assert!(relative.contains(&format!("current={first_path}")));
        let mismatch = validate_workspace_context(&config, &second_path).unwrap_err();
        assert!(mismatch.starts_with(PREFIX));
        assert!(mismatch.contains("[reason=key_mismatch,"));
        assert!(mismatch.contains(&format!("expected={second_path}")));
        assert!(mismatch.contains(&format!("current={first_path}]")));
    }

    #[test]
    fn configured_disabled_service_is_discoverable_without_starting() {
        let mut context = poem_cli::CliContext::snapshot();
        context.runtime_config.project.mcp_servers.clear();
        context.runtime_config.loaded_files = vec![std::path::PathBuf::from("local-mcp.json")];
        context.runtime_config.project.mcp_servers.insert(
            "local-example".into(),
            poem_config::McpServerConfig {
                transport: Some("stdio".into()),
                command: Some("unused-host".into()),
                disabled: true,
                ..Default::default()
            },
        );
        let servers = current_mcp_status_from_diagnostics(&context, vec![]).unwrap();
        let server = servers.iter().find(|s| s.id == "local-example").unwrap();
        assert!(server.disabled);
        assert_eq!(server.status, "disabled");
        assert_eq!(server.command.as_deref(), Some("unused-host"));
        assert!(context.mcp_runtime.lock().unwrap().diagnostics().is_empty());
    }

    #[test]
    fn installed_plugin_mcp_is_visible_without_connecting() {
        let directory = tempfile::tempdir().unwrap();
        let package = directory.path().join("plugins/example");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("plugin.json"), serde_json::json!({"name":"example","version":"1.0.0","type":"mcp","mcpServers":{"host":{"command":"unlaunched-host","args":[]}}}).to_string()).unwrap();
        let mut context = poem_cli::CliContext::snapshot().with_workspace_root(directory.path());
        context.config.insert(
            "plugins.dir".into(),
            directory.path().join("plugins").display().to_string(),
        );
        context.runtime_config.project.enabled_plugins = vec!["example".into()];
        let servers = current_mcp_status_from_diagnostics(&context, vec![]).unwrap();
        let server = servers
            .iter()
            .find(|s| s.id == "plugin:example:host")
            .unwrap();
        assert!(!server.disabled);
        assert_ne!(server.status, "connected");
        assert_eq!(server.command.as_deref(), Some("unlaunched-host"));
        assert_eq!(
            servers
                .iter()
                .filter(|s| s.id == "plugin:example:host")
                .count(),
            1
        );
        assert!(
            context
                .mcp_runtime
                .lock()
                .unwrap()
                .active_provider_leases()
                .is_empty()
        );
    }

    fn server() -> McpAuditServer {
        McpAuditServer {
            name: "alpha".to_string(),
            transport: "stdio".to_string(),
            disabled: false,
            readiness: "configured".to_string(),
            target: "alpha-server".to_string(),
            source: McpAuditServerSource::RuntimeConfig,
        }
    }

    #[test]
    fn runtime_diagnostic_is_authoritative_for_mcp_gui_status() {
        let diagnostic = poem_cli::runtime::RuntimeMcpServerDiagnostic {
            supervisor: None,
            name: "alpha".to_string(),
            transport: "stdio".to_string(),
            state: "failed".to_string(),
            tool_count: 2,
            resource_count: 3,
            prompt_count: 1,
            generation: 1,
            oauth_state: "not_started".to_string(),
            error: Some("connection refused".to_string()),
        };
        let mapped = mcp_server_from_cli_audit(server(), None, Some(&diagnostic));

        assert_eq!(mapped.status, "connection_error");
        assert_eq!(mapped.tool_count, Some(2));
        assert_eq!(mapped.resource_count, Some(3));
        assert!(
            mapped
                .detail
                .expect("detail")
                .contains("connection refused")
        );
    }

    #[test]
    fn disabled_runtime_diagnostic_does_not_report_connected() {
        let diagnostic = poem_cli::runtime::RuntimeMcpServerDiagnostic {
            supervisor: None,
            name: "alpha".to_string(),
            transport: "stdio".to_string(),
            state: "disabled".to_string(),
            tool_count: 0,
            resource_count: 0,
            prompt_count: 0,
            generation: 1,
            oauth_state: "not_started".to_string(),
            error: None,
        };
        let mapped = mcp_server_from_cli_audit(server(), None, Some(&diagnostic));

        assert_eq!(mapped.status, "disabled");
        assert_eq!(mapped.tool_count, Some(0));
    }
}

#[cfg(test)]
mod consent_tests {
    use super::*;
    use crate::commands::config::tests::with_isolated_config_home;

    fn context_with_server(
        sandbox: Option<serde_json::Value>,
        command: &str,
    ) -> poem_cli::CliContext {
        let mut context = poem_cli::CliContext::snapshot();
        context.runtime_config.project.mcp_servers.clear();
        context.runtime_config.project.sandbox = sandbox;
        context.runtime_config.project.mcp_servers.insert(
            "docs".into(),
            poem_config::McpServerConfig {
                transport: Some("stdio".into()),
                command: Some(command.into()),
                args: vec!["-y".into(), "docs-server".into()],
                env: [("TOKEN".to_string(), "sk-secret-value-xyz".to_string())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            },
        );
        context
    }

    fn sandboxed() -> Option<serde_json::Value> {
        Some(serde_json::json!({"enabled": true}))
    }

    fn consent_of(context: &poem_cli::CliContext, name: &str) -> String {
        let views = consent_views(context, &BTreeSet::new()).unwrap();
        views
            .into_iter()
            .find(|v| v.name == name)
            .unwrap()
            .consent
            .to_string()
    }

    #[test]
    fn grant_uses_backend_identity_and_flips_state_back_on_revoke() {
        with_isolated_config_home(|_home, _workspace| {
            let context = context_with_server(sandboxed(), "npx");
            assert_eq!(consent_of(&context, "docs"), "needs_consent");

            grant_for_context(&context, "docs").unwrap();
            assert_eq!(consent_of(&context, "docs"), "granted");
            // 记录的命令来自后端当前配置，且不含 env 值。
            let records = mcp_consent::list_consents().unwrap();
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].command, "npx");
            assert_eq!(records[0].name, "docs");

            revoke_for_context(&context, "docs").unwrap();
            assert_eq!(consent_of(&context, "docs"), "needs_consent");
        });
    }

    #[test]
    fn changed_command_requires_new_consent() {
        with_isolated_config_home(|_home, _workspace| {
            let granted = context_with_server(sandboxed(), "npx");
            grant_for_context(&granted, "docs").unwrap();
            assert_eq!(consent_of(&granted, "docs"), "granted");

            let changed = context_with_server(sandboxed(), "node");
            assert_eq!(consent_of(&changed, "docs"), "needs_consent");
        });
    }

    #[test]
    fn unknown_or_non_stdio_server_is_rejected() {
        with_isolated_config_home(|_home, _workspace| {
            let mut context = context_with_server(sandboxed(), "npx");
            let error = grant_for_context(&context, "missing").unwrap_err();
            assert!(error.contains("not found"));

            context
                .runtime_config
                .project
                .mcp_servers
                .get_mut("docs")
                .unwrap()
                .transport = Some("http".into());
            assert!(grant_for_context(&context, "docs").is_err());
            assert!(mcp_consent::list_consents().unwrap().is_empty());
        });
    }

    #[test]
    fn not_required_when_sandbox_off_or_unsandboxed_globally_allowed() {
        with_isolated_config_home(|_home, _workspace| {
            let off = context_with_server(Some(serde_json::json!({"enabled": false})), "npx");
            assert_eq!(consent_of(&off, "docs"), "not_required");
            let allowed = context_with_server(
                Some(serde_json::json!({"enabled": true, "allowUnsandboxedCommands": true})),
                "npx",
            );
            assert_eq!(consent_of(&allowed, "docs"), "not_required");
        });
    }

    #[test]
    fn command_line_and_env_keys_are_shown_without_values() {
        with_isolated_config_home(|_home, _workspace| {
            let context = context_with_server(sandboxed(), "npx");
            let view = consent_views(&context, &BTreeSet::new())
                .unwrap()
                .into_iter()
                .find(|v| v.name == "docs")
                .unwrap();
            assert_eq!(view.command_line, "npx -y docs-server");
            assert_eq!(view.env_keys, vec!["TOKEN".to_string()]);
            let json = serde_json::to_string(&view).unwrap();
            assert!(!json.contains("sk-secret-value-xyz"));
        });
    }

    #[test]
    fn grant_for_unknown_server_writes_nothing_under_isolated_home() {
        with_isolated_config_home(|_home, _workspace| {
            let context = context_with_server(sandboxed(), "npx");
            assert!(grant_for_context(&context, "nope").is_err());
            assert!(mcp_consent::list_consents().unwrap().is_empty());
        });
    }
}

/// 注册 GUI 的 MCP 授权提示器：守卫发现 server 未授权时，直接弹出权限弹窗（不返回“需要授权”错误）。
/// 用户点击“允许”才会持久授权（写入用户级文件，重启后仍有效）；点击“拒绝”则本次调用被拒绝。
/// 弹窗没有超时：用户未处理前一直等待，不会被当作拒绝。
pub fn install_mcp_consent_prompter(app_handle: tauri::AppHandle) {
    poem_cli::runtime::set_mcp_consent_prompter(std::sync::Arc::new(move |identity| {
        let fingerprint = mcp_consent::fingerprint(identity);
        let request_id = format!(
            "{}{}:{}",
            crate::commands::permission::MCP_CONSENT_REQUEST_PREFIX,
            identity.name,
            &fingerprint[..12]
        );
        // env 只展示键名，不展示值（可能含密钥）。
        let mut env_keys: Vec<&str> = identity.env.iter().map(|(key, _)| key.as_str()).collect();
        env_keys.sort_unstable();
        let parameters = serde_json::json!({
            "server": identity.name,
            "command": identity.command,
            "args": identity.args,
            "envKeys": env_keys,
            "workingDirectory": identity.working_directory,
            "fingerprint": &fingerprint[..12],
        });
        // 工作目录取当前 GUI 配置；取不到时退回当前进程目录。
        let working_directory = crate::commands::config::try_load_config_internal()
            .map(|config| std::path::PathBuf::from(config.working_directory))
            .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default());
        let command_line = std::iter::once(identity.command.as_str())
            .chain(identity.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        let reason = poem_i18n::t_with_params(
            "mcp.consent.promptReason",
            &[
                ("name", identity.name.as_str()),
                ("command", command_line.as_str()),
            ],
        );
        let result = crate::commands::permission::request_user_consent_blocking(
            &app_handle,
            request_id,
            format!("mcp-consent:{}", identity.name),
            parameters,
            reason,
            &working_directory,
        );
        matches!(result, Ok(response) if response.decision == "allow")
    }));
}

/// Startup reconciles configured software packages only; ordinary MCP remains on demand.
pub fn start_software_plugins(state: &GuiState) {
    let config = match crate::commands::config::active_config(state) {
        Ok(c) => c,
        Err(error) => {
            eprintln!("plugin startup configuration unavailable: {error}");
            return;
        }
    };
    let runtime = state.runtime.clone();
    std::thread::spawn(move || {
        match crate::commands::config::cli_context_for_app_config(&config) {
            Ok(context) => match runtime.mcp_runtime_for_context(&context) {
                Ok(owner) => {
                    owner
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .sync(&context);
                }
                Err(error) => eprintln!("software plugin startup failed: {error}"),
            },
            Err(error) => eprintln!("software plugin startup failed: {error}"),
        }
    });
}

/// Trusted native maintenance. No corresponding plugin bridge method exists.
#[tauri::command]
pub async fn inspect_mcp_supervisor(
    state: State<'_, GuiState>,
) -> Result<serde_json::Value, String> {
    mcp_worker(&state, None, |state, config| {
        let context = crate::commands::config::cli_context_for_app_config(config)?;
        let owner = state.runtime.mcp_runtime_for_context(&context)?;
        let result = owner
            .lock()
            .map_err(|_| "MCP runtime lock poisoned")?
            .supervisor_maintenance_snapshot(&context);
        result
    })
    .await
}
#[tauri::command]
pub async fn maintain_mcp_supervisor(
    snapshot_token: String,
    selected: Vec<String>,
    reset_corrupt: bool,
    include_isolated: bool,
    state: State<'_, GuiState>,
) -> Result<serde_json::Value, String> {
    mcp_worker(&state, None, move |state, config| {
        let context = crate::commands::config::cli_context_for_app_config(config)?;
        let owner = state.runtime.mcp_runtime_for_context(&context)?;
        let result = owner
            .lock()
            .map_err(|_| "MCP runtime lock poisoned")?
            .maintain_supervisor(
                &context,
                &snapshot_token,
                &selected,
                reset_corrupt,
                include_isolated,
            );
        result
    })
    .await
}
