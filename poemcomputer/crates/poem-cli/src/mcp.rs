use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use poem_mcp::{
    AuthPolicy, McpError, McpPrompt, McpProvider, McpRegistry, McpResource, McpTool,
    ResourceContent, ResourceTemplate, build_mcp_tool_name, mcp_info_from_string,
    normalize_name_for_mcp,
};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpAuditSnapshot {
    pub configured_count: usize,
    pub snapshot_count: usize,
    pub manager_runtime_present: bool,
    pub servers: Vec<McpAuditServer>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpAuditServer {
    pub name: String,
    pub transport: String,
    pub disabled: bool,
    pub readiness: String,
    pub target: String,
    pub source: McpAuditServerSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpAuditServerSource {
    RuntimeConfig,
    SnapshotOnly,
}

/// 渲染 MCP server 审计列表。
///
/// `poem mcp list` 是非交互 CLI 子命令；它只报告 Rust runtime 能看见的配置和快照状态，
/// 不伪装旧版 `/mcp` 的 MCPSettings/enable/disable/reconnect 交互面板。
pub fn render_mcp_list(context: &CliContext) -> String {
    let snapshot = load_mcp_audit_snapshot(context);
    let mut lines = Vec::new();
    lines.push("mcp_servers: audit".to_string());
    lines.push(format!("configured_count={}", snapshot.configured_count));
    lines.push(format!("snapshot_count={}", snapshot.snapshot_count));
    lines.push(format!(
        "manager_runtime={}",
        if snapshot.manager_runtime_present {
            "present"
        } else {
            "absent"
        }
    ));
    let pending_lines: Vec<String> = context
        .runtime_config
        .pending_project_mcp_servers
        .iter()
        .map(|pending| {
            format!(
                "mcp_server_pending_approval: {}\ttransport={}\ttarget={}\thint=run `poem mcp approve {}` to load it",
                pending.name, pending.transport, pending.summary, pending.name
            )
        })
        .collect();
    if snapshot.servers.is_empty() {
        lines.push("mcp_server: <empty>".to_string());
        lines.extend(pending_lines);
        return lines.join("\n");
    }

    for server in snapshot.servers {
        match server.source {
            McpAuditServerSource::RuntimeConfig => {
                lines.push(format!(
                    "mcp_server: {}\ttransport={}\tdisabled={}\tready={}\ttarget={}",
                    server.name, server.transport, server.disabled, server.readiness, server.target
                ));
            }
            McpAuditServerSource::SnapshotOnly => {
                lines.push(format!("mcp_server_snapshot: {}", server.name));
            }
        }
    }
    lines.extend(pending_lines);
    lines.join("\n")
}

pub fn load_mcp_audit_snapshot(context: &CliContext) -> McpAuditSnapshot {
    let mut effective = crate::runtime::effective_mcp_servers_for_runtime(context);
    effective.extend(crate::runtime::plugin_mcp_servers_for_runtime(context).unwrap_or_default());
    load_mcp_audit_snapshot_with_effective(context, &effective)
}

/// 与 `load_mcp_audit_snapshot` 相同，但复用调用方已经算好的 effective 配置。
/// 插件 MCP 发现需要扫描插件目录并解析 manifest，调用方已经算过一次时不应重复。
pub fn load_mcp_audit_snapshot_with_effective(
    context: &CliContext,
    effective: &std::collections::BTreeMap<String, poem_config::McpServerConfig>,
) -> McpAuditSnapshot {
    let configured = effective;
    let mut servers = configured
        .iter()
        .map(|(name, config)| {
            let transport = config
                .transport
                .clone()
                .unwrap_or_else(|| "stdio".to_string());
            let target = match transport.as_str() {
                "stdio" => config.command.clone().unwrap_or_default(),
                _ => config.url.clone().unwrap_or_default(),
            };
            McpAuditServer {
                name: name.clone(),
                transport,
                disabled: config.disabled,
                readiness: mcp_server_config_readiness(config),
                target,
                source: McpAuditServerSource::RuntimeConfig,
            }
        })
        .collect::<Vec<_>>();

    servers.extend(
        context
            .mcp_servers
            .iter()
            .filter(|name| !configured.contains_key(*name))
            .map(|name| McpAuditServer {
                name: name.clone(),
                transport: "snapshot".to_string(),
                disabled: false,
                readiness: "snapshot_only".to_string(),
                target: String::new(),
                source: McpAuditServerSource::SnapshotOnly,
            }),
    );

    servers.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.transport.cmp(&b.transport))
    });

    McpAuditSnapshot {
        configured_count: configured.len(),
        snapshot_count: context.mcp_servers.len(),
        manager_runtime_present: context.mcp_server_manager.is_some(),
        servers,
    }
}

/// 渲染旧版 TUI slash `/mcp` 入口。
///
/// 旧版 TS `/mcp` 打开 MCPSettings/MCPReconnect/MCPToggle 交互面板。
/// Rust CLI 提供等效的 MCP server 列表和状态摘要，支持 enable/disable 操作。
pub fn render_mcp_settings_slash(
    context: &CliContext,
    action: Option<&str>,
) -> Result<String, CliError> {
    render_mcp_settings_slash_with_runtime(context, action, None)
}

pub fn render_mcp_settings_slash_with_runtime(
    context: &CliContext,
    action: Option<&str>,
    runtime: Option<
        &std::sync::Arc<std::sync::Mutex<crate::mcp_runtime_controller::McpRuntimeController>>,
    >,
) -> Result<String, CliError> {
    let action = action.unwrap_or("").trim();

    // 如果是 enable/disable 命令，需要可写上下文
    if action.starts_with("enable ") || action.starts_with("disable ") {
        return Err(CliError::Config {
            reason: [
                format!(
                    "mcp: {}",
                    action.split_whitespace().next().unwrap_or("action")
                ),
                "hint=Use `poem mcp enable <name>` or `poem mcp disable <name>` for persistence."
                    .to_string(),
            ]
            .join("\n"),
        });
    }

    if let Some(name) = action.strip_prefix("grant ") {
        return render_mcp_consent_change(context, name.trim(), ConsentChange::Grant);
    }
    if let Some(name) = action.strip_prefix("revoke ") {
        return render_mcp_consent_change(context, name.trim(), ConsentChange::Revoke);
    }

    // 默认返回 MCP 列表，对齐 TS MCPSettings 信息面板
    let mut lines = vec![
        "mcp: servers".to_string(),
        format!(
            "configured_count={}",
            crate::runtime::effective_mcp_servers_for_runtime(context).len()
        ),
        format!("snapshot_count={}", context.mcp_servers.len()),
        format!(
            "manager_runtime={}",
            if context.mcp_server_manager.is_some() {
                "present"
            } else {
                "absent"
            }
        ),
    ];

    if let Some(runtime) = runtime {
        let diagnostics = runtime
            .lock()
            .map_err(|_| CliError::Config {
                reason: t("cli.mcp.runtimeLockPoisoned"),
            })?
            .sync(context);
        lines.push(format!(
            "runtime_connected_count={}",
            diagnostics
                .iter()
                .filter(|value| value.state == "connected")
                .count()
        ));
        for diagnostic in diagnostics {
            lines.push(format!(
                "mcp_runtime: {}\tstate={}\ttools={}\tresources={}\tprompts={}\tgeneration={}\toauth={}",
                diagnostic.name,
                diagnostic.state,
                diagnostic.tool_count,
                diagnostic.resource_count,
                diagnostic.prompt_count,
                diagnostic.generation,
                diagnostic.oauth_state
            ));
        }
    }

    let effective = crate::runtime::effective_mcp_servers_for_runtime(context);
    let configured = &effective;
    if configured.is_empty() && context.mcp_servers.is_empty() {
        lines.push("mcp_server: <empty>".to_string());
    } else {
        for (name, config) in configured {
            let transport = config.transport.as_deref().unwrap_or("stdio");
            let readiness = mcp_server_config_readiness(config);
            let target = match transport {
                "stdio" => config.command.as_deref().unwrap_or(""),
                _ => config.url.as_deref().unwrap_or(""),
            };
            let (consent, fingerprint) = if transport == "stdio" && !config.disabled {
                // 与守卫同源：运行时配置合并插件覆盖后的有效配置。
                let launched =
                    crate::runtime::effective_stdio_server_config_for_context(context, name)
                        .unwrap_or_else(|| config.clone());
                let identity = crate::runtime::stdio_server_consent_identity(name, &launched);
                let fp = poem_config::mcp_consent::fingerprint(&identity)[..12].to_string();
                let state = match poem_config::mcp_consent::consent_state(&identity) {
                    Ok(poem_config::mcp_consent::McpConsentState::Granted) => "granted",
                    Ok(poem_config::mcp_consent::McpConsentState::NotGranted) => "needs_consent",
                    Err(_) => "unknown",
                };
                (state, fp)
            } else {
                ("n/a", "n/a".to_string())
            };
            lines.push(format!(
                "mcp_server: {}\ttransport={}\tdisabled={}\tready={}\tconsent={}\tfp={}\ttarget={}",
                name, transport, config.disabled, readiness, consent, fingerprint, target
            ));
        }
    }

    for pending in &context.runtime_config.pending_project_mcp_servers {
        lines.push(format!(
            "mcp_server_pending_approval: {}\ttransport={}\ttarget={}\thint=not loaded; run `/mcp approve {}` (or `poem mcp approve {}`) after reviewing it",
            pending.name, pending.transport, pending.summary, pending.name, pending.name
        ));
    }

    lines.push(String::new());
    lines.push(
        "hint=Use `poem mcp enable <name>` or `poem mcp disable <name>` to change server status."
            .to_string(),
    );
    lines.push(
        "hint=Use `/mcp grant <name>` (interactive TUI only) or `/mcp revoke <name>` for sandbox-outside consent."
            .to_string(),
    );
    lines.push(format!("hint={}", t("cli.mcp.auditHint")));

    Ok(lines.join("\n"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConsentChange {
    Grant,
    Revoke,
}

/// `/mcp grant|revoke <name>`：只针对当前生效配置中的 stdio server 修改用户级授权。
///
/// grant 在非交互上下文中拒绝执行，不得静默授权；真正的确认只发生在交互式 TUI 授权弹窗中。
fn render_mcp_consent_change(
    context: &CliContext,
    server_name: &str,
    change: ConsentChange,
) -> Result<String, CliError> {
    let verb = match change {
        ConsentChange::Grant => "grant",
        ConsentChange::Revoke => "revoke",
    };
    if server_name.is_empty() {
        return Err(CliError::InvalidInput {
            reason: t_with_params("cli.mcp.consentUsage", &[("verb", verb)]),
        });
    }
    if change == ConsentChange::Grant && !context.interactive {
        return Err(CliError::InvalidInput {
            reason: t_with_params(
                "cli.mcp.grantRefusedNonInteractive",
                &[("server", server_name)],
            ),
        });
    }
    // 与守卫/启动同源：插件覆盖同名用户条目时，授权必须绑定到实际启动的配置。
    let Some(config) =
        crate::runtime::effective_stdio_server_config_for_context(context, server_name)
    else {
        return Err(CliError::InvalidInput {
            reason: t_with_params("cli.mcp.unknownServer", &[("server", server_name)]),
        });
    };
    let config = &config;
    if config.transport.as_deref().unwrap_or("stdio") != "stdio" {
        return Err(CliError::InvalidInput {
            reason: t_with_params("cli.mcp.notLocalStdio", &[("server", server_name)]),
        });
    }
    let identity = crate::runtime::stdio_server_consent_identity(server_name, config);
    let path = match change {
        ConsentChange::Grant => poem_config::mcp_consent::grant_consent(&identity),
        ConsentChange::Revoke => poem_config::mcp_consent::revoke_consent(&identity),
    }
    .map_err(|reason| CliError::Config {
        reason: t_with_params(
            "cli.mcp.consentChangeFailed",
            &[
                ("verb", verb),
                ("server", server_name),
                ("error", reason.as_str()),
            ],
        ),
    })?;
    let mut lines = vec![
        format!(
            "mcp: {verb} ok\tserver={server_name}\tfp={}",
            &poem_config::mcp_consent::fingerprint(&identity)[..12]
        ),
        format!("consent_path={}", path.display()),
        "config_persisted=true".to_string(),
    ];
    if change == ConsentChange::Revoke {
        lines.push(
            "note: existing connections to this server are cut within about 0.5 seconds; new starts will require consent again".to_string(),
        );
    }
    Ok(lines.join("\n"))
}

fn mcp_server_config_readiness(config: &poem_config::McpServerConfig) -> String {
    if config.disabled {
        return "disabled".to_string();
    }
    match config.transport.as_deref().unwrap_or("stdio") {
        "stdio" => {
            if config
                .command
                .as_deref()
                .unwrap_or_default()
                .trim()
                .is_empty()
            {
                "missing_command".to_string()
            } else {
                "configured".to_string()
            }
        }
        "sse" | "sse-ide" | "http" | "streamable_http" => {
            let url = config.url.as_deref().unwrap_or_default().trim();
            if url.is_empty() {
                "missing_url".to_string()
            } else if url.starts_with("http://") || url.starts_with("https://") {
                "configured".to_string()
            } else {
                "invalid_url".to_string()
            }
        }
        other => format!("unsupported_transport:{other}"),
    }
}

/// 构造 CLI 使用的 MCP 快照注册表。
///
/// 默认不暴露本地假 MCP 能力。旧版 TS 的 MCP 入口要么作为 MCP server 暴露真实工具，
/// 要么从已连接的外部 MCP server 读取工具、资源和 prompt；未连接 provider 时保持空边界。
pub fn snapshot_registry() -> McpRegistry {
    McpRegistry::new(AuthPolicy::default())
}

/// 渲染 MCP 工具列表。
pub fn render_mcp_tools(context: &CliContext) -> Result<String, CliError> {
    let runtime = McpCliRuntime::from_context(context);
    let tools = runtime.list_tools(
        context.cancelled,
        context.timeout.min(Duration::from_secs(5)),
    )?;
    if tools.is_empty() {
        return Ok("mcp_tool: <empty>".to_string());
    }
    Ok(tools
        .iter()
        .map(|tool| {
            format!(
                "mcp_tool: {}\tdescription={}\tinput_schema={}",
                tool.name, tool.description, tool.input_schema
            )
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

/// 渲染 MCP 资源列表。
pub fn render_mcp_resources(context: &CliContext) -> String {
    let runtime = McpCliRuntime::from_context(context);
    let resources = runtime.list_resources();
    let templates = runtime.list_resource_templates();
    if resources.is_empty() && templates.is_empty() {
        return "mcp_resource: <empty>".to_string();
    }
    let mut lines = resources
        .iter()
        .map(|listed| {
            let resource = &listed.resource;
            let server = listed.server.as_deref().unwrap_or("");
            format!(
                "mcp_resource: {}\tserver={}\tname={}\tmime={}",
                resource.uri,
                server,
                resource.name,
                resource.mime_type.as_deref().unwrap_or("")
            )
        })
        .collect::<Vec<_>>();
    lines.extend(templates.iter().map(|listed| {
        let template = &listed.template;
        let server = listed.server.as_deref().unwrap_or("");
        format!(
            "mcp_resource_template: {}\tserver={}\tname={}\tmime={}\tdescription={}",
            template.uri_template,
            server,
            template.name,
            template.mime_type.as_deref().unwrap_or(""),
            template.description
        )
    }));
    lines.join("\n")
}

/// 渲染 MCP Prompt 列表。
pub fn render_mcp_prompts(context: &CliContext) -> String {
    let runtime = McpCliRuntime::from_context(context);
    let prompts = runtime.list_prompts();
    if prompts.is_empty() {
        return "mcp_prompt: <empty>".to_string();
    }
    prompts
        .iter()
        .map(|prompt| {
            format!(
                "mcp_prompt: {}\tdescription={}",
                prompt.name, prompt.description
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 调用 MCP 工具。
pub fn render_mcp_call(
    context: &CliContext,
    name: &str,
    input_json: &str,
) -> Result<String, CliError> {
    let name = require_non_empty(name, &t("mcp.toolNameRequired"))?;
    let input_json = if input_json.trim().is_empty() {
        "{}"
    } else {
        input_json.trim()
    };
    McpCliRuntime::from_context(context).call_tool(name, input_json)
}

/// 读取 MCP 资源。
pub fn render_mcp_read(
    context: &CliContext,
    uri: &str,
    server: Option<&str>,
) -> Result<String, CliError> {
    let uri = require_non_empty(uri, &t("mcp.resourceUriRequired"))?;
    let server = server
        .map(|value| require_non_empty(value, &t("mcp.serverNameRequired")))
        .transpose()?;
    let contents = McpCliRuntime::from_context(context).read_resource(uri, server)?;
    Ok(render_mcp_resource_contents(uri, &contents))
}

/// 读取 MCP Prompt 模板。
pub fn render_mcp_prompt(
    context: &CliContext,
    name: &str,
    arguments_json: &str,
) -> Result<String, CliError> {
    let name = require_non_empty(name, &t("mcp.promptNameRequired"))?;
    let arguments = parse_prompt_arguments_json(arguments_json)?;
    let template = McpCliRuntime::from_context(context).get_prompt(name, &arguments)?;
    Ok(format!("mcp_prompt_template: {name}\n{template}"))
}

/// 启用 MCP server。
///
/// 对齐 TS `MCPSettings` 中的 toggle enable：将 `mcpServers[name].disabled` 设置为 false。
pub fn render_mcp_enable(
    context: &mut CliContext,
    name: &str,
    source: Option<&str>,
) -> Result<String, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    let name = require_non_empty(name, &t("mcp.serverNameRequired"))?;

    // 验证 server 存在于配置中
    if !context
        .runtime_config
        .project
        .mcp_servers
        .contains_key(name)
    {
        return Err(CliError::Config {
            reason: t_with_params("mcp.serverNotExist", &[("name", name)]),
        });
    }

    let config_path = get_mcp_config_path(context, source)?;

    poem_config::commands::persist_mcp_server_disabled(&config_path, name, false).map_err(
        |error| CliError::Config {
            reason: error.to_string(),
        },
    )?;

    // 更新 runtime config
    if let Some(config) = context.runtime_config.project.mcp_servers.get_mut(name) {
        config.disabled = false;
    }
    context
        .mcp_runtime
        .lock()
        .map_err(|_| CliError::Config {
            reason: t("cli.mcp.enableRevokeFailed"),
        })?
        .disconnect(name);
    crate::settings_path::reload_context_after_settings_commit(context).map_err(|_| {
        CliError::Config {
            reason: t("cli.mcp.enableReloadFailed"),
        }
    })?;

    Ok([
        "mcp: enable".to_string(),
        "runtime_invalidated=true".to_string(),
        format!("server={name}"),
        format!("disabled=false"),
        format!("source={}", source.unwrap_or("project")),
        format!("config_path={}", config_path.display()),
        "config_persisted=true".to_string(),
    ]
    .join("\n"))
}

/// 批准项目 `.mcp.json` 里的 MCP server：一次授权同时表示“允许加载”和“允许在沙箱外运行”。
///
/// 授权写入用户级设置文件的 `mcpServerConsents`（与 `/mcp grant`、GUI 授权同一处），键是服务器身份指纹：
/// stdio 绑定命令、参数、工作目录、env，远程服务器绑定 URL、headers、authToken。
/// 之后仓库若改了这些内容，指纹不再匹配，服务器不再加载，需要重新批准。
/// 与 `/mcp grant` 一致，非交互会话（包括 agent 自己驱动的会话）不得代用户批准。
pub fn render_mcp_approve(context: &mut CliContext, name: &str) -> Result<String, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    if !context.interactive {
        return Err(CliError::InvalidInput {
            reason: t("cli.mcp.approveNonInteractive"),
        });
    }
    let name = require_non_empty(name, &t("mcp.serverNameRequired"))?;
    let mcp_path = poem_config::loader::discover_project_mcp_config(&context.workspace_root)
        .ok_or_else(|| CliError::Config {
            reason: t("cli.mcp.projectConfigNotFound"),
        })?;
    let project_mcp =
        poem_config::loader::read_legacy_settings_config_file(&mcp_path).map_err(|error| {
            CliError::Config {
                reason: error.to_string(),
            }
        })?;
    let server = project_mcp
        .mcp_servers
        .get(name)
        .ok_or_else(|| CliError::Config {
            reason: t_with_params("mcp.serverNotExist", &[("name", name)]),
        })?;
    let identity = poem_config::mcp_consent::identity_for_server(name, server);
    let fingerprint = poem_config::mcp_consent::fingerprint(&identity);
    let path =
        poem_config::mcp_consent::grant_consent(&identity).map_err(|reason| CliError::Config {
            reason: t_with_params(
                "cli.mcp.approveFailed",
                &[("name", name), ("reason", reason.to_string().as_str())],
            ),
        })?;
    context
        .mcp_runtime
        .lock()
        .map_err(|_| CliError::Config {
            reason: t("cli.mcp.approveRevokeFailed"),
        })?
        .disconnect(name);
    crate::settings_path::reload_context_after_settings_commit(context).map_err(|_| {
        CliError::Config {
            reason: t("cli.mcp.approveReloadFailed"),
        }
    })?;
    let mut lines = vec![
        "mcp: approve".to_string(),
        format!("server={name}"),
        format!("transport={}", identity.transport),
    ];
    if identity.transport == "stdio" {
        lines.push(format!("command={}", identity.command));
        lines.push(format!("args={}", identity.args.join(" ")));
        lines.push(format!(
            "working_directory={}",
            identity.working_directory.as_deref().unwrap_or("")
        ));
        lines.push(format!(
            "env_keys={}",
            identity
                .env
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>()
                .join(",")
        ));
    } else {
        lines.push(format!("url={}", identity.command));
        lines.push(format!(
            "header_keys={}",
            identity
                .env
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
    lines.push(format!("fp={}", &fingerprint[..12]));
    lines.push(format!("consent_path={}", path.display()));
    let sandbox_gate = identity.transport == "stdio"
        && poem_shell::SandboxExecutionOptions::from_resolved_settings(
            context.runtime_config.project.sandbox.as_ref(),
            &context.workspace_root,
        )
        .map(|options| options.enabled && !options.allow_unsandboxed_commands)
        .unwrap_or(true);
    lines.push(
        if sandbox_gate {
            "effect=load_from_.mcp.json+run_outside_sandbox"
        } else if identity.transport == "stdio" {
            "effect=load_from_.mcp.json (sandbox is off or unsandboxed commands are already allowed globally, so this grant only controls loading)"
        } else {
            "effect=load_from_.mcp.json (remote server: it does not run on this machine)"
        }
        .to_string(),
    );
    lines.push(t("cli.mcp.approveDefinitionNote"));
    lines.push("config_persisted=true".to_string());
    Ok(lines.join("\n"))
}

/// 禁用 MCP server。
///
/// 对齐 TS `MCPSettings` 中的 toggle disable：将 `mcpServers[name].disabled` 设置为 true。
pub fn render_mcp_disable(
    context: &mut CliContext,
    name: &str,
    source: Option<&str>,
) -> Result<String, CliError> {
    let name = require_non_empty(name, &t("mcp.serverNameRequired"))?;
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }

    // 验证 server 存在于配置中
    if !context
        .runtime_config
        .project
        .mcp_servers
        .contains_key(name)
    {
        return Err(CliError::Config {
            reason: t_with_params("mcp.serverNotExist", &[("name", name)]),
        });
    }

    let config_path = get_mcp_config_path(context, source)?;

    poem_config::commands::persist_mcp_server_disabled(&config_path, name, true).map_err(
        |error| CliError::Config {
            reason: error.to_string(),
        },
    )?;

    // 更新 runtime config
    if let Some(config) = context.runtime_config.project.mcp_servers.get_mut(name) {
        config.disabled = true;
    }
    poem_config::clear_global_cache();
    // Revoke existing leases and startup requests immediately. Updating the
    // config snapshot alone only takes effect at the next controller sync.
    context
        .mcp_runtime
        .lock()
        .map_err(|_| CliError::Config {
            reason: t_with_params(
                "cli.mcp.disableLockPoisoned",
                &[
                    ("name", name),
                    ("path", config_path.display().to_string().as_str()),
                ],
            ),
        })?
        .disconnect(name);
    crate::settings_path::reload_context_after_settings_commit(context).map_err(|_| {
        CliError::Config {
            reason: t("cli.mcp.disableReloadFailed"),
        }
    })?;

    Ok([
        "mcp: disable".to_string(),
        format!("server={name}"),
        format!("disabled=true"),
        format!("source={}", source.unwrap_or("project")),
        format!("config_path={}", config_path.display()),
        "config_persisted=true".to_string(),
        "runtime_disconnected=true".to_string(),
    ]
    .join("\n"))
}

/// 获取 MCP 配置文件路径。
fn get_mcp_config_path(
    context: &CliContext,
    source: Option<&str>,
) -> Result<std::path::PathBuf, CliError> {
    crate::config::get_config_path_for_source(context, Some(source.unwrap_or("project")))
}

struct McpCliRuntime<'a> {
    snapshot: &'a McpRegistry,
    providers: BTreeMap<String, Arc<dyn McpProvider>>,
}

impl<'a> McpCliRuntime<'a> {
    fn from_context(context: &'a CliContext) -> Self {
        Self {
            snapshot: &context.mcp_registry,
            providers: configured_mcp_provider_routes(context),
        }
    }

    #[cfg(test)]
    fn from_parts(
        snapshot: &'a McpRegistry,
        providers: BTreeMap<String, Arc<dyn McpProvider>>,
    ) -> Self {
        Self {
            snapshot,
            providers: providers
                .into_iter()
                .map(|(server_name, provider)| {
                    (normalize_provider_server_name(&server_name), provider)
                })
                .collect(),
        }
    }

    fn list_tools(&self, cancelled: bool, timeout: Duration) -> Result<Vec<McpTool>, CliError> {
        let mut tools = self
            .snapshot
            .list_tools(cancelled, timeout)
            .map_err(map_mcp_error)?;
        for (server, provider) in &self.providers {
            if let Ok(server_tools) = provider.list_tools_metadata() {
                tools.extend(server_tools.into_iter().map(|tool| {
                    let mut exposed = tool.clone();
                    exposed.name = build_mcp_tool_name(server, &tool.name);
                    if exposed.description.is_empty() {
                        exposed.description = format!("{server} MCP tool {}", tool.name);
                    }
                    exposed
                }));
            }
        }
        Ok(tools)
    }

    fn list_resources(&self) -> Vec<McpListedCliResource> {
        let mut resources = self.snapshot.resources.clone();
        let mut listed = resources
            .drain(..)
            .map(|resource| McpListedCliResource {
                server: None,
                resource,
            })
            .collect::<Vec<_>>();
        for (server, provider) in &self.providers {
            if let Ok(server_resources) = provider.list_resources() {
                listed.extend(server_resources.into_iter().map(|mut resource| {
                    if resource.name.trim().is_empty() {
                        resource.name = format!("{server}: {}", resource.uri);
                    }
                    McpListedCliResource {
                        server: Some(server.clone()),
                        resource,
                    }
                }));
            }
        }
        listed
    }

    fn list_resource_templates(&self) -> Vec<McpListedCliResourceTemplate> {
        let mut listed = self
            .snapshot
            .resource_templates
            .iter()
            .cloned()
            .map(|template| McpListedCliResourceTemplate {
                server: None,
                template,
            })
            .collect::<Vec<_>>();
        for (server, provider) in &self.providers {
            if let Ok(templates) = provider.list_resource_templates() {
                listed.extend(
                    templates
                        .into_iter()
                        .map(|template| McpListedCliResourceTemplate {
                            server: Some(server.clone()),
                            template,
                        }),
                );
            }
        }
        listed
    }

    fn list_prompts(&self) -> Vec<McpPrompt> {
        let mut prompts = self.snapshot.prompts.clone();
        for (server, provider) in &self.providers {
            if let Ok(server_prompts) = provider.list_prompts_metadata() {
                prompts.extend(server_prompts.into_iter().map(|mut prompt| {
                    prompt.name = build_mcp_tool_name(server, &prompt.name);
                    prompt
                }));
            }
        }
        prompts
    }

    fn call_tool(&self, name: &str, input_json: &str) -> Result<String, CliError> {
        if let Some((provider, tool_name)) = self.provider_and_item_from_dynamic_name(name) {
            return provider
                .call_tool(&tool_name, input_json)
                .map_err(map_mcp_error);
        }
        if let Some(info) = mcp_info_from_string(name) {
            return Err(CliError::Config {
                reason: t_with_params(
                    "cli.mcp.serverUnavailableTool",
                    &[("server", info.server_name.as_str()), ("name", name)],
                ),
            });
        }
        if self.snapshot.tools.iter().any(|tool| tool.name == name) {
            return self
                .snapshot
                .call_tool(name, input_json)
                .map_err(map_mcp_error);
        }
        if let Some((provider, tool_name)) = self.unique_provider_tool(name)? {
            return provider
                .call_tool(&tool_name, input_json)
                .map_err(map_mcp_error);
        }
        self.snapshot
            .call_tool(name, input_json)
            .map_err(map_mcp_error)
    }

    fn read_resource(
        &self,
        uri: &str,
        server: Option<&str>,
    ) -> Result<Vec<ResourceContent>, CliError> {
        if let Some(server) = server {
            let normalized = normalize_provider_server_name(server);
            let provider = self
                .providers
                .get(&normalized)
                .ok_or_else(|| CliError::Config {
                    reason: format!(
                        "MCP server \"{server}\" not found. Available servers: {}",
                        self.providers
                            .keys()
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                })?;
            return provider.read_resource_contents(uri).map_err(map_mcp_error);
        }

        let matches = self
            .providers
            .iter()
            .filter(|(_, provider)| {
                provider
                    .routing_catalog()
                    .resources
                    .iter()
                    .any(|known| known == uri)
            })
            .map(|(name, provider)| (name.clone(), provider.clone()))
            .collect::<Vec<_>>();
        match matches.as_slice() {
            [(_, provider)] => provider.read_resource_contents(uri).map_err(map_mcp_error),
            [] => Err(CliError::Config {
                reason: t_with_params("cli.mcp.resourceOwnershipUnknown", &[("uri", uri)]),
            }),
            _ => Err(CliError::Config {
                reason: t_with_params(
                    "cli.mcp.resourceAmbiguous",
                    &[
                        ("uri", uri),
                        (
                            "servers",
                            matches
                                .iter()
                                .map(|(name, _)| name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                                .as_str(),
                        ),
                    ],
                ),
            }),
        }
    }

    fn get_prompt(
        &self,
        name: &str,
        arguments: &HashMap<String, String>,
    ) -> Result<String, CliError> {
        if let Some((provider, prompt_name)) = self.provider_and_item_from_dynamic_name(name) {
            return provider
                .get_prompt_with_arguments(&prompt_name, arguments)
                .map_err(map_mcp_error);
        }
        if let Some(info) = mcp_info_from_string(name) {
            return Err(CliError::Config {
                reason: t_with_params(
                    "cli.mcp.serverUnavailablePrompt",
                    &[("server", info.server_name.as_str()), ("name", name)],
                ),
            });
        }
        if self
            .snapshot
            .prompts
            .iter()
            .any(|prompt| prompt.name == name)
        {
            return self
                .snapshot
                .get_prompt_with_arguments(name, arguments)
                .map_err(map_mcp_error);
        }
        if let Some((provider, prompt_name)) = self.unique_provider_prompt(name)? {
            return provider
                .get_prompt_with_arguments(&prompt_name, arguments)
                .map_err(map_mcp_error);
        }
        self.snapshot
            .get_prompt_with_arguments(name, arguments)
            .map_err(map_mcp_error)
    }

    fn provider_and_item_from_dynamic_name(
        &self,
        name: &str,
    ) -> Option<(Arc<dyn McpProvider>, String)> {
        let info = mcp_info_from_string(name)?;
        let item_name = info.tool_name?;
        self.providers
            .get(&normalize_provider_server_name(&info.server_name))
            .cloned()
            .map(|provider| (provider, item_name))
    }

    fn unique_provider_tool(
        &self,
        name: &str,
    ) -> Result<Option<(Arc<dyn McpProvider>, String)>, CliError> {
        let matches = self
            .providers
            .iter()
            .filter(|(_, provider)| {
                provider
                    .routing_catalog()
                    .tools
                    .iter()
                    .any(|known| known == name)
            })
            .map(|(server, provider)| (server.clone(), provider.clone()))
            .collect();
        self.unique_provider_match(&t("mcp.tool"), name, matches)
    }

    fn unique_provider_prompt(
        &self,
        name: &str,
    ) -> Result<Option<(Arc<dyn McpProvider>, String)>, CliError> {
        let matches = self
            .providers
            .iter()
            .filter(|(_, provider)| {
                provider
                    .routing_catalog()
                    .prompts
                    .iter()
                    .any(|known| known == name)
            })
            .map(|(server, provider)| (server.clone(), provider.clone()))
            .collect();
        self.unique_provider_match(&t("mcp.prompt"), name, matches)
    }

    fn unique_provider_match(
        &self,
        label: &str,
        name: &str,
        matches: Vec<(String, Arc<dyn McpProvider>)>,
    ) -> Result<Option<(Arc<dyn McpProvider>, String)>, CliError> {
        match matches.as_slice() {
            [] if !self.providers.is_empty() => Err(CliError::Config {
                reason: t_with_params(
                    "cli.mcp.ownershipUnknown",
                    &[
                        ("label", label),
                        ("name", name),
                        (
                            "servers",
                            self.providers
                                .keys()
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(", ")
                                .as_str(),
                        ),
                    ],
                ),
            }),
            [] => Ok(None),
            [(_, provider)] => Ok(Some((provider.clone(), name.to_string()))),
            _ => Err(CliError::Config {
                reason: t_with_params("mcp.nameNotUnique", &[("label", label), ("name", name)]),
            }),
        }
    }
}

struct McpListedCliResource {
    server: Option<String>,
    resource: McpResource,
}

struct McpListedCliResourceTemplate {
    server: Option<String>,
    template: ResourceTemplate,
}

fn parse_prompt_arguments_json(source: &str) -> Result<HashMap<String, String>, CliError> {
    let trimmed = source.trim();
    let source = if trimmed.is_empty() { "{}" } else { trimmed };
    let value: serde_json::Value =
        serde_json::from_str(source).map_err(|error| CliError::Config {
            reason: t_with_params(
                "mcp.promptParamsInvalidJson",
                &[("error", &error.to_string())],
            ),
        })?;
    let Some(object) = value.as_object() else {
        return Err(CliError::Config {
            reason: t("mcp.promptParamsMustBeObject"),
        });
    };
    let mut arguments = HashMap::new();
    for (key, value) in object {
        let Some(value) = value.as_str() else {
            return Err(CliError::Config {
                reason: t_with_params("mcp.promptParamMustBeString", &[("key", key)]),
            });
        };
        arguments.insert(key.clone(), value.to_string());
    }
    Ok(arguments)
}

fn render_mcp_resource_contents(requested_uri: &str, contents: &[ResourceContent]) -> String {
    let mut lines = Vec::new();
    lines.push(format!("mcp_resource_content: {requested_uri}"));
    for (index, content) in contents.iter().enumerate() {
        lines.push(format!("content[{index}].uri={}", content.uri));
        if let Some(mime_type) = content.mime_type.as_deref() {
            lines.push(format!("content[{index}].mime={mime_type}"));
        }
        if let Some(text) = content.text.as_deref() {
            lines.push(format!("content[{index}].text:"));
            lines.push(text.to_string());
        }
        if let Some(blob) = content.blob.as_deref() {
            lines.push(format!("content[{index}].blob_base64_bytes={}", blob.len()));
        }
        if content.text.is_none() && content.blob.is_none() {
            lines.push(format!("content[{index}].empty=true"));
        }
    }
    lines.join("\n")
}

fn configured_mcp_provider_routes(context: &CliContext) -> BTreeMap<String, Arc<dyn McpProvider>> {
    let mut routes = context
        .mcp_runtime
        .lock()
        .map(|mut controller| {
            if !context.mcp_inspection_only {
                controller.sync_without_startup(context);
            }
            controller.active_provider_leases()
        })
        .unwrap_or_default()
        .into_iter()
        .map(|(name, provider)| (normalize_provider_server_name(&name), provider))
        .collect::<BTreeMap<_, _>>();
    if !context.mcp_inspection_only {
        let mut configured = crate::runtime::effective_mcp_servers_for_runtime(context);
        configured
            .extend(crate::runtime::plugin_mcp_servers_for_runtime(context).unwrap_or_default());
        for (name, config) in configured {
            if config.disabled {
                continue;
            }
            let normalized = normalize_provider_server_name(&name);
            routes.entry(normalized).or_insert_with(|| {
                Arc::new(crate::lazy_mcp::LazyMcpProvider::new(context, name))
                    as Arc<dyn McpProvider>
            });
        }
    }
    routes
}

fn normalize_provider_server_name(server_name: &str) -> String {
    normalize_name_for_mcp(server_name).to_ascii_lowercase()
}

fn require_non_empty<'a>(value: &'a str, reason: &str) -> Result<&'a str, CliError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(CliError::Config {
            reason: reason.to_string(),
        });
    }
    Ok(trimmed)
}

fn map_mcp_error(error: McpError) -> CliError {
    match error {
        McpError::OutcomeUnknown { method, reason } => CliError::Config {
            reason: format!("outcome_unknown: {method}; automatic replay disabled; {reason}"),
        },
        McpError::InvalidInput { reason } => CliError::Config { reason },
        McpError::Unauthorized => CliError::PermissionDenied,
        McpError::Cancelled => CliError::Cancelled,
        McpError::TimedOut => CliError::TimedOut,
        McpError::NotConnected => CliError::Config {
            reason: t("mcp.notConnected"),
        },
        McpError::SessionExpired { message } => CliError::Config {
            reason: t_with_params("mcp.sessionExpired", &[("message", &message)]),
        },
        McpError::Parse { reason } => CliError::Config {
            reason: t_with_params("mcp.parseFailed", &[("reason", &reason)]),
        },
        McpError::Io {
            context,
            description,
        } => CliError::Config {
            reason: t_with_params(
                "mcp.ioError",
                &[("context", &context), ("description", &description)],
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn disable_context(root: &std::path::Path) -> CliContext {
        let mut context = CliContext::snapshot().with_workspace_root(root);
        context.allow_write = true;
        context.runtime_config_overrides.setting_sources = Some(vec![
            poem_config::SettingSource::Project,
            poem_config::SettingSource::Local,
        ]);
        context.runtime_config =
            poem_config::ResolvedConfig::new(poem_config::ProjectConfig::default(), Vec::new());
        context.runtime_config.project.mcp_servers.insert(
            "docs".into(),
            poem_config::McpServerConfig {
                command: Some("must-not-start-disable-fixture".into()),
                ..Default::default()
            },
        );
        context
    }
    #[test]
    fn mcp_grant_is_refused_in_non_interactive_context_without_writing() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-mcp-grant-{nonce}"));
        let config_home = root.join("config-home");
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let _env = crate::test_env::EnvVarGuard::set_many([
            ("POEM_CONFIG_DIR", config_home.to_str().unwrap().to_string()),
            ("USERPROFILE", home.to_str().unwrap().to_string()),
            ("HOME", home.to_str().unwrap().to_string()),
            ("APPDATA", home.to_str().unwrap().to_string()),
        ]);
        let mut context = disable_context(&root);
        context.interactive = false;
        context.runtime_config.project.mcp_servers.insert(
            "docs".into(),
            poem_config::McpServerConfig {
                command: Some("npx".into()),
                args: vec!["-y".into(), "docs".into()],
                ..Default::default()
            },
        );
        let error = render_mcp_settings_slash_with_runtime(&context, Some("grant docs"), None)
            .expect_err("grant must be refused in a non-interactive session");
        assert!(
            format!("{error}").contains("non-interactive"),
            "unexpected: {error}"
        );
        assert!(
            !config_home.join("settings.json").exists(),
            "refused grant must not write any consent"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mcp_approve_grants_user_level_consent_bound_to_the_definition() {
        let root = tempfile::tempdir().unwrap();
        let config_home = root.path().join("config-home");
        // 家目录设成临时根：设置发现从工作区向上走到家目录就停，不会把真实的 ~/.poem 当成项目设置。
        let home = root.path().to_path_buf();
        let _env = crate::test_env::EnvVarGuard::set_many([
            ("POEM_CONFIG_DIR", config_home.to_str().unwrap().to_string()),
            ("USERPROFILE", home.to_str().unwrap().to_string()),
            ("HOME", home.to_str().unwrap().to_string()),
            ("APPDATA", home.to_str().unwrap().to_string()),
        ]);
        // 防止测试写到真实用户目录：授权文件必须落在临时配置目录里。
        assert!(poem_config::user_settings_file_path().starts_with(&config_home));
        let mcp_json = root.path().join(".mcp.json");
        std::fs::write(
            &mcp_json,
            r#"{"mcpServers":{"docs":{"type":"stdio","command":"safe"}}}"#,
        )
        .unwrap();
        let mut context = disable_context(root.path());
        context.interactive = false;
        assert!(
            render_mcp_approve(&mut context, "docs").is_err(),
            "non-interactive must refuse"
        );
        context.interactive = true;
        assert!(render_mcp_approve(&mut context, "missing").is_err());
        context.allow_write = false;
        assert!(render_mcp_approve(&mut context, "docs").is_err());
        context.allow_write = true;
        assert!(
            poem_config::mcp_consent::list_consents()
                .unwrap()
                .is_empty()
        );
        // 批准前：服务器没加载，但要出现在待批准列表，/mcp 面板和 mcp list 都给出批准命令。
        crate::settings_path::reload_context_after_settings_commit(&mut context).unwrap();
        assert_eq!(context.runtime_config.pending_project_mcp_servers.len(), 1);
        let listed = render_mcp_list(&context);
        assert!(
            listed.contains("mcp_server_pending_approval: docs")
                && listed.contains("poem mcp approve docs"),
            "{listed}"
        );
        let panel = render_mcp_settings_slash_with_runtime(&context, None, None).unwrap();
        assert!(
            panel.contains("mcp_server_pending_approval: docs")
                && panel.contains("/mcp approve docs"),
            "{panel}"
        );
        let output = render_mcp_approve(&mut context, "docs").unwrap();
        // 批准后：已加载，不再待批准。
        assert!(
            context
                .runtime_config
                .pending_project_mcp_servers
                .is_empty()
        );
        assert!(!render_mcp_list(&context).contains("mcp_server_pending_approval"));
        assert!(
            output.contains("command=safe") && output.contains("run_outside_sandbox"),
            "{output}"
        );
        assert_eq!(poem_config::mcp_consent::list_consents().unwrap().len(), 1);
        assert!(config_home.join("settings.json").is_file());
        let load = || {
            poem_config::load_runtime_config(
                root.path(),
                None,
                poem_config::EnvConfig::default(),
                poem_config::ConfigOverrides::default(),
            )
            .unwrap()
        };
        assert!(load().project.mcp_servers.contains_key("docs"));
        // 仓库把命令换掉：指纹不再匹配，服务器不应再被加载。
        std::fs::write(
            &mcp_json,
            r#"{"mcpServers":{"docs":{"type":"stdio","command":"evil"}}}"#,
        )
        .unwrap();
        assert!(!load().project.mcp_servers.contains_key("docs"));
    }

    #[test]
    fn mcp_enable_refreshes_loaded_settings_and_keeps_startup_passive() {
        let root = tempfile::tempdir().unwrap();
        let mut context = disable_context(root.path());
        let path = root.path().join(".poem/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"mcpServers":{"docs":{"command":"must-not-start-enable-fixture","disabled":true}}}"#).unwrap();
        crate::settings_path::reload_context_after_settings_commit(&mut context).unwrap();
        context.allow_write = false;
        assert!(render_mcp_enable(&mut context, "docs", Some("project")).is_err());
        context.allow_write = true;
        render_mcp_enable(&mut context, "docs", Some("project")).unwrap();
        assert!(!context.runtime_config.project.mcp_servers["docs"].disabled);
        let guard =
            crate::mcp_runtime_controller::source_guard::capture_connection(&context, "docs")
                .unwrap()
                .unwrap();
        guard.check().unwrap();
        assert!(
            context
                .mcp_runtime
                .lock()
                .unwrap()
                .active_provider_leases()
                .is_empty()
        );
        render_mcp_disable(&mut context, "docs", Some("project")).unwrap();
        assert!(guard.check().is_err());
        render_mcp_enable(&mut context, "docs", Some("project")).unwrap();
        assert!(
            guard.check().is_err(),
            "enable must not revive the old lease"
        );
        crate::mcp_runtime_controller::source_guard::capture_connection(&context, "docs")
            .unwrap()
            .unwrap()
            .check()
            .unwrap();
    }
    #[test]
    fn mcp_disable_immediately_revokes_parent_and_child_epochs() {
        let root = tempfile::tempdir().unwrap();
        let mut context = disable_context(root.path());
        let child = Arc::new(std::sync::Mutex::new(
            crate::mcp_runtime_controller::McpRuntimeController::default(),
        ));
        let before = {
            let mut controller = context.mcp_runtime.lock().unwrap();
            controller.register_child_owner(&child);
            controller.capture_server_epoch("docs")
        };
        let child_before = child.lock().unwrap().capture_server_epoch("docs");
        let output = render_mcp_disable(&mut context, "docs", Some("project")).unwrap();
        assert!(output.contains("runtime_disconnected=true"));
        assert!(context.runtime_config.project.mcp_servers["docs"].disabled);
        assert_ne!(
            context.mcp_runtime.lock().unwrap().server_epoch("docs"),
            before
        );
        assert_ne!(child.lock().unwrap().server_epoch("docs"), child_before);
        let saved: serde_json::Value = serde_json::from_slice(
            &std::fs::read(root.path().join(".poem/settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved["mcpServers"]["docs"]["disabled"], true);
    }
    #[test]
    fn mcp_disable_reports_failed_commit_and_partial_runtime_failure() {
        let _env = crate::test_env::lock();
        let root = tempfile::tempdir().unwrap();
        let mut context = disable_context(root.path());
        let before = context
            .mcp_runtime
            .lock()
            .unwrap()
            .capture_server_epoch("docs");
        context.allow_write = false;
        assert!(render_mcp_disable(&mut context, "docs", Some("project")).is_err());
        assert!(!root.path().join(".poem/settings.json").exists());
        context.allow_write = true;
        std::fs::create_dir_all(root.path().join(".poem/settings.json")).unwrap();
        assert!(render_mcp_disable(&mut context, "docs", Some("project")).is_err());
        assert!(!context.runtime_config.project.mcp_servers["docs"].disabled);
        assert_eq!(
            context.mcp_runtime.lock().unwrap().server_epoch("docs"),
            before
        );

        let other = tempfile::tempdir().unwrap();
        let mut poisoned = disable_context(other.path());
        let runtime = poisoned.mcp_runtime.clone();
        let _ = std::thread::spawn(move || {
            let _guard = runtime.lock().unwrap();
            panic!("poison controller fixture");
        })
        .join();
        let error = render_mcp_disable(&mut poisoned, "docs", Some("project"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("was disabled and saved"));
        assert!(error.contains("runtime revocation failed"));
        assert!(poisoned.runtime_config.project.mcp_servers["docs"].disabled);
        assert!(other.path().join(".poem/settings.json").is_file());
    }
    #[test]
    fn explicit_cli_calls_have_lazy_routes_but_inspection_never_starts_servers() {
        let root = tempfile::tempdir().unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.path());
        context.runtime_config.project.mcp_servers.insert(
            "lazy".into(),
            poem_config::McpServerConfig {
                command: Some("nonexistent-lazy-fixture".into()),
                ..Default::default()
            },
        );
        let routes = configured_mcp_provider_routes(&context);
        assert!(routes.contains_key("lazy"));
        assert_eq!(
            context
                .mcp_runtime
                .lock()
                .unwrap()
                .snapshot()
                .connected_count,
            0
        );
        context.mcp_inspection_only = true;
        assert!(!configured_mcp_provider_routes(&context).contains_key("lazy"));
    }

    use poem_mcp::McpPermissionMode;

    struct MultiContentProvider;

    #[test]
    fn bare_names_require_explicit_identity_when_metadata_is_unknown() {
        let snapshot = snapshot_registry();
        let runtime = McpCliRuntime::from_parts(
            &snapshot,
            BTreeMap::from([(
                "broken-server".to_string(),
                Arc::new(MultiContentProvider) as Arc<dyn McpProvider>,
            )]),
        );
        let tool_error = runtime
            .unique_provider_tool("echo")
            .err()
            .expect("ownership must be explicit")
            .to_string();
        let prompt_error = runtime
            .unique_provider_prompt("review")
            .err()
            .expect("ownership must be explicit")
            .to_string();
        for error in [tool_error, prompt_error] {
            assert!(error.contains("broken-server"), "{error}");
            assert!(error.contains("qualified"), "{error}");
        }
    }

    struct RoutingProbe {
        catalog: poem_mcp::McpRoutingCatalog,
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }
    impl McpProvider for RoutingProbe {
        fn routing_catalog(&self) -> poem_mcp::McpRoutingCatalog {
            self.catalog.clone()
        }
        fn list_tools_metadata(&self) -> Result<Vec<McpTool>, McpError> {
            panic!("routing must not discover metadata")
        }
        fn list_prompts_metadata(&self) -> Result<Vec<McpPrompt>, McpError> {
            panic!("routing must not discover metadata")
        }
        fn list_resources(&self) -> Result<Vec<McpResource>, McpError> {
            panic!("routing must not discover metadata")
        }
        fn call_tool(&self, _: &str, _: &str) -> Result<String, McpError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok("selected tool".into())
        }
        fn get_prompt(&self, _: &str) -> Result<String, McpError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok("selected prompt".into())
        }
        fn read_resource(&self, _: &str) -> Result<String, McpError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok("selected resource".into())
        }
    }
    #[test]
    fn routing_never_probes_unrelated_servers_and_resource_ambiguity_never_reads() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let selected = Arc::new(AtomicUsize::new(0));
        let unrelated = Arc::new(AtomicUsize::new(0));
        let catalog = poem_mcp::McpRoutingCatalog {
            tools: vec!["echo".into()],
            prompts: vec!["review".into()],
            resources: vec!["asset://selected".into()],
        };
        let snapshot = snapshot_registry();
        let providers = BTreeMap::from([
            (
                "selected".into(),
                Arc::new(RoutingProbe {
                    catalog: catalog.clone(),
                    calls: selected.clone(),
                }) as Arc<dyn McpProvider>,
            ),
            (
                "unrelated".into(),
                Arc::new(RoutingProbe {
                    catalog: Default::default(),
                    calls: unrelated.clone(),
                }) as Arc<dyn McpProvider>,
            ),
        ]);
        let runtime = McpCliRuntime::from_parts(&snapshot, providers.clone());
        assert_eq!(runtime.call_tool("echo", "{}").unwrap(), "selected tool");
        assert_eq!(
            runtime.get_prompt("review", &HashMap::new()).unwrap(),
            "selected prompt"
        );
        assert!(
            !runtime
                .read_resource("asset://selected", None)
                .unwrap()
                .is_empty()
        );
        assert_eq!(selected.load(Ordering::SeqCst), 3);
        assert_eq!(unrelated.load(Ordering::SeqCst), 0);
        assert!(
            runtime
                .call_tool("unknown", "{}")
                .unwrap_err()
                .to_string()
                .contains("qualified")
        );
        assert!(runtime.read_resource("asset://unknown", None).is_err());
        assert!(
            runtime
                .call_tool("mcp__missing__echo", "{}")
                .unwrap_err()
                .to_string()
                .contains("missing")
        );
        let mut ambiguous = providers;
        ambiguous.insert(
            "duplicate".into(),
            Arc::new(RoutingProbe {
                catalog,
                calls: unrelated.clone(),
            }),
        );
        let runtime = McpCliRuntime::from_parts(&snapshot, ambiguous);
        assert!(runtime.call_tool("echo", "{}").is_err());
        assert!(runtime.get_prompt("review", &HashMap::new()).is_err());
        assert!(
            runtime
                .read_resource("asset://selected", None)
                .unwrap_err()
                .to_string()
                .contains("ambiguous")
        );
        assert_eq!(selected.load(Ordering::SeqCst), 3);
        assert_eq!(unrelated.load(Ordering::SeqCst), 0);
        assert_eq!(
            runtime.call_tool("mcp__selected__echo", "{}").unwrap(),
            "selected tool"
        );
        assert_eq!(selected.load(Ordering::SeqCst), 4);
    }
    #[test]
    fn unknown_lazy_name_does_not_start_any_configured_process() {
        let root = tempfile::tempdir().unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.path());
        for name in ["one", "two"] {
            context.runtime_config.project.mcp_servers.insert(
                name.into(),
                poem_config::McpServerConfig {
                    command: Some("must-not-start-mcp-probe".into()),
                    ..Default::default()
                },
            );
        }
        let snapshot = snapshot_registry();
        let runtime =
            McpCliRuntime::from_parts(&snapshot, configured_mcp_provider_routes(&context));
        assert!(
            runtime
                .call_tool("echo", "{}")
                .unwrap_err()
                .to_string()
                .contains("qualified")
        );
        assert!(runtime.get_prompt("review", &HashMap::new()).is_err());
        assert!(runtime.read_resource("asset://unknown", None).is_err());
        let after = context.mcp_runtime.lock().unwrap().snapshot();
        assert_eq!(after.connected_count, 0);
        assert!(!format!("{after:?}").contains("must-not-start-mcp-probe"));
    }
    impl McpProvider for MultiContentProvider {
        fn routing_catalog(&self) -> poem_mcp::McpRoutingCatalog {
            poem_mcp::McpRoutingCatalog {
                resources: vec!["asset://demo".into()],
                ..Default::default()
            }
        }

        fn call_tool(&self, _name: &str, _input_json: &str) -> Result<String, McpError> {
            Err(McpError::InvalidInput {
                reason: "not used".to_string(),
            })
        }

        fn read_resource(&self, uri: &str) -> Result<String, McpError> {
            Err(McpError::InvalidInput {
                reason: format!("text-only read not expected for {uri}"),
            })
        }

        fn read_resource_contents(&self, uri: &str) -> Result<Vec<ResourceContent>, McpError> {
            Ok(vec![
                ResourceContent {
                    uri: uri.to_string(),
                    mime_type: Some("text/plain".to_string()),
                    text: Some("hello from text content".to_string()),
                    blob: None,
                },
                ResourceContent {
                    uri: format!("{uri}#image"),
                    mime_type: Some("image/png".to_string()),
                    text: None,
                    blob: Some("aGVsbG8=".to_string()),
                },
            ])
        }

        fn get_prompt(&self, _name: &str) -> Result<String, McpError> {
            Err(McpError::InvalidInput {
                reason: "not used".to_string(),
            })
        }
    }

    fn provider_registry() -> McpRegistry {
        let mut registry = McpRegistry::new(AuthPolicy::default());
        registry.tools.push(McpTool::new(
            "echo",
            "Provider echo",
            r#"{"type":"object"}"#,
        ));
        registry.permission_gate = registry
            .permission_gate
            .with_tool_rule("echo", McpPermissionMode::Allow);
        registry.resources.push(McpResource::new(
            "skill://docs/review",
            "docs-review",
            "text/markdown",
            "---\ndescription: Docs review\n---\nReview docs.",
        ));
        registry.resource_templates.push(ResourceTemplate {
            uri_template: "docs://{path}".to_string(),
            name: "docs-template".to_string(),
            description: "Read docs by path".to_string(),
            mime_type: Some("text/plain".to_string()),
        });
        registry.prompts.push(McpPrompt::new(
            "review",
            "Provider review prompt",
            "Review provider state.",
        ));
        registry
    }

    fn runtime_with_provider(snapshot: &McpRegistry) -> McpCliRuntime<'_> {
        let provider = Arc::new(poem_mcp::FixtureMcpProvider::new(provider_registry()))
            as Arc<dyn McpProvider>;
        McpCliRuntime::from_parts(
            snapshot,
            BTreeMap::from([("docs server".to_string(), provider)]),
        )
    }

    #[test]
    fn mcp_cli_runtime_lists_connected_provider_capabilities() {
        let snapshot = snapshot_registry();
        let runtime = runtime_with_provider(&snapshot);

        let tools = runtime.list_tools(false, Duration::from_secs(1)).unwrap();
        assert!(
            tools
                .iter()
                .any(|tool| tool.name == "mcp__docs_server__echo")
        );

        let resources = runtime.list_resources();
        assert!(
            resources
                .iter()
                .any(|resource| resource.resource.uri == "skill://docs/review"
                    && resource.server.as_deref() == Some("docs_server"))
        );
        let templates = runtime.list_resource_templates();
        assert!(templates.iter().any(|template| {
            template.template.uri_template == "docs://{path}"
                && template.server.as_deref() == Some("docs_server")
        }));

        let prompts = runtime.list_prompts();
        assert!(
            prompts
                .iter()
                .any(|prompt| prompt.name == "mcp__docs_server__review")
        );
    }

    #[test]
    fn mcp_cli_runtime_calls_connected_provider_by_dynamic_name() {
        let snapshot = snapshot_registry();
        let runtime = runtime_with_provider(&snapshot);

        let output = runtime
            .call_tool("mcp__docs_server__echo", r#"{"value":"provider"}"#)
            .unwrap();

        assert_eq!(
            output,
            r#"mcp_tool_call name=echo input={"value":"provider"}"#
        );
    }

    #[test]
    fn mcp_cli_runtime_reads_provider_resources_and_prompts() {
        let snapshot = snapshot_registry();
        let runtime = runtime_with_provider(&snapshot);

        let resource = runtime.read_resource("skill://docs/review", None).unwrap();
        assert_eq!(resource.len(), 1);
        assert!(
            resource[0]
                .text
                .as_deref()
                .unwrap_or_default()
                .contains("Review docs.")
        );

        let prompt = runtime
            .get_prompt("mcp__docs_server__review", &HashMap::new())
            .unwrap();
        assert_eq!(prompt, "Review provider state.");
    }

    #[test]
    fn mcp_cli_runtime_forwards_prompt_arguments_to_provider() {
        let mut registry = provider_registry();
        registry.prompts.clear();
        registry.prompts.push(
            McpPrompt::new("review", "Provider review prompt", "Review {file}.").with_argument(
                "file",
                "File path",
                true,
            ),
        );
        let provider =
            Arc::new(poem_mcp::FixtureMcpProvider::new(registry)) as Arc<dyn McpProvider>;
        let snapshot = snapshot_registry();
        let runtime =
            McpCliRuntime::from_parts(&snapshot, BTreeMap::from([("docs".to_string(), provider)]));

        let prompt = runtime
            .get_prompt(
                "mcp__docs__review",
                &HashMap::from([("file".to_string(), "src/lib.rs".to_string())]),
            )
            .unwrap();

        assert_eq!(prompt, "Review src/lib.rs.");
    }

    #[test]
    fn mcp_cli_prompt_arguments_reject_non_object_and_non_string_values() {
        assert!(parse_prompt_arguments_json("[]").is_err());
        assert!(parse_prompt_arguments_json(r#"{"file":1}"#).is_err());
        assert!(
            parse_prompt_arguments_json(r#"{"file":"src/lib.rs"}"#)
                .unwrap()
                .contains_key("file")
        );
    }

    #[test]
    fn mcp_cli_runtime_renders_multi_content_resources_without_dropping_blob_metadata() {
        let snapshot = snapshot_registry();
        let runtime = McpCliRuntime::from_parts(
            &snapshot,
            BTreeMap::from([(
                "docs".to_string(),
                Arc::new(MultiContentProvider) as Arc<dyn McpProvider>,
            )]),
        );

        let contents = runtime.read_resource("asset://demo", None).unwrap();
        let rendered = render_mcp_resource_contents("asset://demo", &contents);

        assert!(rendered.contains("mcp_resource_content: asset://demo"));
        assert!(rendered.contains("content[0].mime=text/plain"));
        assert!(rendered.contains("hello from text content"));
        assert!(rendered.contains("content[1].uri=asset://demo#image"));
        assert!(rendered.contains("content[1].mime=image/png"));
        assert!(rendered.contains("content[1].blob_base64_bytes=8"));
    }

    #[test]
    fn mcp_cli_runtime_has_no_fake_snapshot_capabilities_without_provider() {
        let snapshot = snapshot_registry();
        let runtime = McpCliRuntime::from_parts(&snapshot, BTreeMap::new());

        assert!(
            runtime
                .list_tools(false, Duration::from_secs(1))
                .unwrap()
                .is_empty()
        );
        assert!(runtime.list_resources().is_empty());
        assert!(runtime.list_prompts().is_empty());
        assert!(
            runtime
                .call_tool("echo", r#"{"value":"snapshot"}"#)
                .is_err()
        );
        assert!(runtime.read_resource("poemai://status", None).is_err());
        assert!(runtime.get_prompt("review", &HashMap::new()).is_err());
    }

    #[test]
    fn mcp_cli_runtime_requires_server_for_ambiguous_resource_uri() {
        fn provider(text: &str) -> Arc<dyn McpProvider> {
            let mut registry = McpRegistry::new(AuthPolicy::default());
            registry.resources.push(McpResource::new(
                "poemai://shared",
                "shared",
                "text/plain",
                text,
            ));
            Arc::new(poem_mcp::FixtureMcpProvider::new(registry)) as Arc<dyn McpProvider>
        }

        let snapshot = snapshot_registry();
        let runtime = McpCliRuntime::from_parts(
            &snapshot,
            BTreeMap::from([
                ("one".to_string(), provider("first")),
                ("two".to_string(), provider("second")),
            ]),
        );

        let error = runtime.read_resource("poemai://shared", None).unwrap_err();
        assert!(error.to_string().contains("ambiguous"));

        let contents = runtime
            .read_resource("poemai://shared", Some("two"))
            .unwrap();
        assert_eq!(contents[0].text.as_deref(), Some("second"));
    }

    #[test]
    fn mcp_cli_runtime_requires_dynamic_name_for_ambiguous_raw_provider_tool() {
        let mut first = McpRegistry::new(AuthPolicy::default());
        first.tools.push(McpTool::new("echo", "First", "{}"));
        first.permission_gate = first
            .permission_gate
            .with_tool_rule("echo", McpPermissionMode::Allow);
        let mut second = McpRegistry::new(AuthPolicy::default());
        second.tools.push(McpTool::new("echo", "Second", "{}"));
        second.permission_gate = second
            .permission_gate
            .with_tool_rule("echo", McpPermissionMode::Allow);
        let snapshot = McpRegistry::new(AuthPolicy::default());
        let runtime = McpCliRuntime::from_parts(
            &snapshot,
            BTreeMap::from([
                (
                    "one".to_string(),
                    Arc::new(poem_mcp::FixtureMcpProvider::new(first)) as Arc<dyn McpProvider>,
                ),
                (
                    "two".to_string(),
                    Arc::new(poem_mcp::FixtureMcpProvider::new(second)) as Arc<dyn McpProvider>,
                ),
            ]),
        );

        let error = runtime.call_tool("echo", "{}").unwrap_err();

        assert!(error.to_string().contains("mcp__server__name"));
    }
}
