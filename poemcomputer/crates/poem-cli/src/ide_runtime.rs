//! IDE discovery runtime integration.
//!
//! 本模块把 `poem-mcp` 中已经迁移的 IDE lockfile 纯逻辑接到真实 CLI 运行时：
//! 读取进程环境、清理 stale lockfile、探测 endpoint、生成 MCP `ide` server，并在可用时
//! 真实连接 initialize/tools-list。不能连接时只保留 disconnected 配置，不伪造 IDE 能力。

use crate::{CliContext, CliError};
use poem_i18n::t_with_params;
use poem_mcp::ide::DetectedIdeScanOptions;
use poem_mcp::{
    DetectedIdeInfo, IDE_CLOSE_TAB_TOOL_NAME, IDE_MCP_SERVER_NAME, IDE_OPEN_DIFF_TOOL_NAME,
    IdeLockfileInfo, IdeWorkspacePlatform, McpElicitationHandler, McpError, McpJsonRpcWireRequest,
    McpJsonRpcWireResponse, McpServerManager, NoopElicitationHookRuntime, ServerState,
    cleanup_stale_ide_lockfiles_from_dirs, connected_ide_display_name, detected_ide_to_mcp_config,
    detected_ides_from_lockfile_infos, ide_config_home_dir_from_env,
    ide_lockfile_candidate_dirs_from_fs, mcp_config_to_server_config,
    read_sorted_ide_lockfile_infos_from_dirs, resolve_ide_host_from_route,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// IDE 后台搜索代际。
///
/// 每次启动新的搜索都会递增；旧搜索在线程中看到代际不匹配后自行退出，对齐旧 TS
/// `currentIDESearch.abort()` 的“新搜索取消旧搜索”语义。
static IDE_SEARCH_GENERATION: AtomicU64 = AtomicU64::new(0);

/// IDE discovery 后的运行时摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdeRuntimeDiscoverySummary {
    /// 扫描过的 lockfile 目录。
    pub candidate_dirs: Vec<PathBuf>,
    /// stale cleanup 实际删除的 lockfile 数。
    pub removed_stale_lockfiles: usize,
    /// workspace/端口过滤后检测到的 IDE 数量。
    pub detected_ides: usize,
    /// 是否向 context 注入了 MCP server manager。
    pub manager_injected: bool,
    /// 注入的 IDE server 是否完成真实连接和 tools/list。
    pub connected: bool,
}

/// IDE lockfile 检测结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdeRuntimeDetection {
    /// 扫描过的 lockfile 目录。
    pub candidate_dirs: Vec<PathBuf>,
    /// stale cleanup 实际删除的 lockfile 数。
    pub removed_stale_lockfiles: usize,
    /// 已检测到的 IDE；`is_valid` 表示是否匹配当前工作区。
    pub detected_ides: Vec<DetectedIdeInfo>,
}

/// 手动选择 IDE 后的运行时摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdeRuntimeSelectionSummary {
    /// 被选择的 IDE 名称。
    pub ide_name: String,
    /// 被选择的 IDE 端口。
    pub port: u16,
    /// 被选择的 IDE endpoint。
    pub url: String,
    /// 是否完成真实 MCP connect/initialize/tools-list。
    pub connected: bool,
}

/// 断开 IDE 后的摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdeRuntimeDisconnectSummary {
    /// 原 IDE 名称。
    pub ide_name: Option<String>,
    /// 之前是否存在 IDE server。
    pub had_server: bool,
}

/// IDE 搜索轮询参数。
#[derive(Debug, Clone, Copy)]
pub(crate) struct IdeRuntimeSearchOptions {
    /// 最长搜索时长。
    pub max_duration: Duration,
    /// 两轮检测之间的等待时间。
    pub poll_interval: Duration,
    /// 测试用最大尝试次数；生产环境使用时长控制。
    pub max_attempts: Option<usize>,
}

impl IdeRuntimeSearchOptions {
    /// 创建旧 `findAvailableIDE` 等价的默认搜索参数。
    pub fn legacy_default() -> Self {
        Self {
            max_duration: Duration::from_secs(30),
            poll_interval: Duration::from_secs(1),
            max_attempts: None,
        }
    }
}

/// 从真实进程环境发现 IDE，并把可用的 MCP manager 接入 CLI context。
pub fn attach_discovered_ide_runtime(
    context: &mut CliContext,
) -> Result<IdeRuntimeDiscoverySummary, CliError> {
    let env_values: BTreeMap<String, String> = std::env::vars().collect();
    attach_discovered_ide_runtime_with_env(context, &env_values, &RealIdeRuntimeProbe)
}

/// 从真实环境检测 IDE lockfile。
pub fn detect_ide_runtime_candidates(
    context: &CliContext,
    include_invalid: bool,
) -> Result<IdeRuntimeDetection, CliError> {
    let env_values: BTreeMap<String, String> = std::env::vars().collect();
    detect_ide_runtime_candidates_with_env(
        context,
        &env_values,
        &RealIdeRuntimeProbe,
        include_invalid,
    )
}

/// 按端口手动选择 IDE，并把 `ide` server 写入当前 MCP manager。
pub fn select_ide_runtime_by_port(
    context: &mut CliContext,
    port: u16,
) -> Result<IdeRuntimeSelectionSummary, CliError> {
    let env_values: BTreeMap<String, String> = std::env::vars().collect();
    select_ide_runtime_by_port_with_env(context, &env_values, &RealIdeRuntimeProbe, port)
}

/// 断开当前 IDE MCP server。
pub fn disconnect_ide_runtime(
    context: &mut CliContext,
) -> Result<IdeRuntimeDisconnectSummary, CliError> {
    let Some(manager) = context.mcp_server_manager.clone() else {
        return Ok(IdeRuntimeDisconnectSummary {
            ide_name: None,
            had_server: false,
        });
    };
    let mut manager = manager
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(mut server) = manager.servers.remove(IDE_MCP_SERVER_NAME) else {
        return Ok(IdeRuntimeDisconnectSummary {
            ide_name: None,
            had_server: false,
        });
    };
    let ide_name = Some(connected_ide_display_name(&server, None));
    let _ = server.disconnect();
    Ok(IdeRuntimeDisconnectSummary {
        ide_name,
        had_server: true,
    })
}

/// 启动后台 IDE 搜索。
///
/// 该函数不阻塞 TUI 启动：它先确保 `context` 持有一个共享 MCP manager，然后在线程中
/// 执行旧 `findAvailableIDE` 的 30 秒轮询。发现唯一 IDE 后会把真实连接过的 `ide`
/// server 注入同一个 manager，TUI 中的 `McpIdeDiffRuntime` 会在后续权限请求时读取到它。
pub fn start_background_ide_runtime_search(
    context: &mut CliContext,
) -> Arc<Mutex<McpServerManager>> {
    let manager = context
        .mcp_server_manager
        .get_or_insert_with(|| Arc::new(Mutex::new(McpServerManager::new())))
        .clone();
    let search_generation = IDE_SEARCH_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let env_values: BTreeMap<String, String> = std::env::vars().collect();
    if !should_auto_connect_ide_on_startup(context, &env_values) {
        return manager;
    }
    let mut search_context = context.clone();
    search_context.mcp_server_manager = None;
    let manager_for_thread = manager.clone();

    thread::spawn(move || {
        let _ = run_ide_search_loop_with_env(
            &mut search_context,
            &env_values,
            &RealIdeRuntimeProbe,
            manager_for_thread,
            search_generation,
            || false,
            IdeRuntimeSearchOptions::legacy_default(),
        );
    });

    manager
}

/// 判断启动期是否应自动连接 IDE。
///
/// 对齐旧 `useIDEIntegration.addIde` 的 auto-connect gate：发现 IDE 后仍必须满足
/// `autoConnectIde`、旧版 `--ide` flag、支持 IDE 的终端、IDE extension 端口环境变量或显式环境启用之一；
/// `POEM_CODE_AUTO_CONNECT_IDE=0/false/no/off` 会显式关闭自动连接。
pub(crate) fn should_auto_connect_ide_on_startup(
    context: &CliContext,
    env_values: &BTreeMap<String, String>,
) -> bool {
    if env_values
        .get("POEM_CODE_AUTO_CONNECT_IDE")
        .is_some_and(|value| is_defined_falsy_env_value(value))
    {
        return false;
    }

    context.runtime_config.project.auto_connect_ide == Some(true)
        || context.auto_connect_ide_flag
        || context
            .config
            .get("autoConnectIde")
            .is_some_and(|value| is_truthy_env_value(value))
        || is_supported_ide_terminal(env_values)
        || env_values
            .get("POEM_CODE_SSE_PORT")
            .is_some_and(|value| !value.trim().is_empty())
        || env_values
            .get("POEM_CODE_AUTO_CONNECT_IDE")
            .is_some_and(|value| is_truthy_env_value(value))
}

/// 使用可注入环境和探针发现 IDE；测试入口不读取真实用户目录以外的信息。
pub(crate) fn attach_discovered_ide_runtime_with_env<P>(
    context: &mut CliContext,
    env_values: &BTreeMap<String, String>,
    probe: &P,
) -> Result<IdeRuntimeDiscoverySummary, CliError>
where
    P: IdeRuntimeProbe,
{
    let detection = detect_ide_runtime_candidates_with_env(context, env_values, probe, false)?;

    let mut summary = IdeRuntimeDiscoverySummary {
        candidate_dirs: detection.candidate_dirs,
        removed_stale_lockfiles: detection.removed_stale_lockfiles,
        detected_ides: detection.detected_ides.len(),
        manager_injected: false,
        connected: false,
    };

    let Some(selected) = detection
        .detected_ides
        .first()
        .filter(|_| detection.detected_ides.len() == 1)
    else {
        return Ok(summary);
    };
    let config = detected_ide_to_mcp_config(selected);
    let server_config = match mcp_config_to_server_config(IDE_MCP_SERVER_NAME, &config) {
        Ok(config) => config,
        Err(_) => return Ok(summary),
    };
    let mut manager = McpServerManager::new();
    manager.add_server(server_config);
    if let Some(server) = manager.get_server_mut(IDE_MCP_SERVER_NAME) {
        summary.connected = connect_and_cache_ide_tools(server).is_ok();
    }
    context.mcp_server_manager = Some(Arc::new(Mutex::new(manager)));
    summary.manager_injected = true;
    Ok(summary)
}

pub(crate) fn detect_ide_runtime_candidates_with_env<P>(
    context: &CliContext,
    env_values: &BTreeMap<String, String>,
    probe: &P,
    include_invalid: bool,
) -> Result<IdeRuntimeDetection, CliError>
where
    P: IdeRuntimeProbe,
{
    let platform = workspace_platform(env_values);
    let config_home = ide_config_home_dir_from_env(
        env_values.get("POEM_CONFIG_DIR").map(String::as_str),
        env_values.get("CLAUDE_CONFIG_DIR").map(String::as_str),
        env_values.get("USERPROFILE").map(String::as_str),
        env_values.get("HOME").map(String::as_str),
    );
    let windows_users_root = env_values
        .get("POEM_CODE_WINDOWS_USERS_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/mnt/c/Users"));
    let candidate_dirs = ide_lockfile_candidate_dirs_from_fs(
        &config_home,
        platform,
        env_values.get("USERPROFILE").map(String::as_str),
        &windows_users_root,
    );
    let host_override = env_values
        .get("POEM_CODE_IDE_HOST_OVERRIDE")
        .map(String::as_str);
    let route_output = if platform == IdeWorkspacePlatform::Wsl {
        probe.ip_route_output()
    } else {
        None
    };
    let removed = cleanup_stale_ide_lockfiles_from_dirs(
        &candidate_dirs,
        platform,
        |info| {
            resolve_host(
                platform,
                info,
                host_override,
                route_output.as_deref(),
                probe,
            )
        },
        |pid| probe.is_process_running(pid),
        |host, port| probe.can_connect(host, port),
    );
    let infos = read_sorted_ide_lockfile_infos_from_dirs(&candidate_dirs);
    let env_port = env_values
        .get("POEM_CODE_SSE_PORT")
        .and_then(|value| value.trim().parse::<u16>().ok());
    let skip_valid_check = env_values
        .get("POEM_CODE_IDE_SKIP_VALID_CHECK")
        .is_some_and(|value| is_truthy_env_value(value));
    let filtered_infos = filter_ide_lockfile_infos_for_pid_ancestry(
        &infos,
        &context.workspace_root,
        platform,
        env_values,
        skip_valid_check,
        env_port,
        probe,
    );
    let detected_ides = detected_ides_from_lockfile_infos(
        &filtered_infos,
        DetectedIdeScanOptions {
            cwd: &context.workspace_root,
            platform,
            wsl_distro_name: env_values.get("WSL_DISTRO_NAME").map(String::as_str),
            skip_valid_check,
            env_port,
            include_invalid,
            terminal_command: env_values.get("TERM_PROGRAM").map(String::as_str),
        },
        |info| {
            resolve_host(
                platform,
                info,
                host_override,
                route_output.as_deref(),
                probe,
            )
        },
    );

    Ok(IdeRuntimeDetection {
        candidate_dirs,
        removed_stale_lockfiles: removed.len(),
        detected_ides,
    })
}

pub(crate) fn select_ide_runtime_by_port_with_env<P>(
    context: &mut CliContext,
    env_values: &BTreeMap<String, String>,
    probe: &P,
    port: u16,
) -> Result<IdeRuntimeSelectionSummary, CliError>
where
    P: IdeRuntimeProbe,
{
    let detection = detect_ide_runtime_candidates_with_env(context, env_values, probe, true)?;
    let Some(selected) = detection
        .detected_ides
        .iter()
        .find(|ide| ide.port == port && ide.is_valid)
    else {
        return Err(CliError::Config {
            reason: t_with_params("cli.idePortNotFound", &[("port", &port.to_string())]),
        });
    };
    let config = detected_ide_to_mcp_config(selected);
    let server_config =
        mcp_config_to_server_config(IDE_MCP_SERVER_NAME, &config).map_err(|err| {
            CliError::Config {
                reason: err.to_string(),
            }
        })?;
    let manager = context
        .mcp_server_manager
        .get_or_insert_with(|| Arc::new(Mutex::new(McpServerManager::new())))
        .clone();
    let mut manager = manager
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(mut old_server) = manager.servers.remove(IDE_MCP_SERVER_NAME) {
        let _ = old_server.disconnect();
    }
    manager.add_server(server_config);
    let connected = manager
        .get_server_mut(IDE_MCP_SERVER_NAME)
        .map(|server| connect_and_cache_ide_tools(server).is_ok() && server.is_connected())
        .unwrap_or(false);
    Ok(IdeRuntimeSelectionSummary {
        ide_name: selected.name.clone(),
        port: selected.port,
        url: selected.url.clone(),
        connected,
    })
}

fn filter_ide_lockfile_infos_for_pid_ancestry<P>(
    infos: &[IdeLockfileInfo],
    cwd: &std::path::Path,
    platform: IdeWorkspacePlatform,
    env_values: &BTreeMap<String, String>,
    skip_valid_check: bool,
    env_port: Option<u16>,
    probe: &P,
) -> Vec<IdeLockfileInfo>
where
    P: IdeRuntimeProbe,
{
    if platform == IdeWorkspacePlatform::Wsl || !is_supported_ide_terminal(env_values) {
        return infos.to_vec();
    }

    let mut ancestors: Option<BTreeSet<u32>> = None;
    infos
        .iter()
        .filter(|info| {
            let is_valid = poem_mcp::ide_lockfile_matches_workspace(
                info,
                cwd,
                platform,
                env_values.get("WSL_DISTRO_NAME").map(String::as_str),
                skip_valid_check,
                env_port,
            );
            if !is_valid {
                return true;
            }
            if env_port == Some(info.port) {
                return true;
            }
            let Some(pid) = info.pid else {
                return false;
            };
            if !probe.is_process_running(pid) {
                return false;
            }
            if probe.parent_process_id() == Some(pid) {
                return true;
            }
            let ancestor_set = ancestors.get_or_insert_with(|| {
                probe
                    .ancestor_process_ids(10)
                    .into_iter()
                    .collect::<BTreeSet<_>>()
            });
            ancestor_set.contains(&pid)
        })
        .cloned()
        .collect()
}

fn is_supported_ide_terminal(env_values: &BTreeMap<String, String>) -> bool {
    if env_values
        .get("FORCE_CODE_TERMINAL")
        .is_some_and(|value| is_truthy_env_value(value))
    {
        return true;
    }
    env_values
        .get("TERM_PROGRAM")
        .or_else(|| env_values.get("POEM_TERMINAL"))
        .map(String::as_str)
        .is_some_and(is_supported_ide_terminal_value)
}

fn is_supported_ide_terminal_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "cursor"
            | "windsurf"
            | "vscode"
            | "pycharm"
            | "intellij"
            | "webstorm"
            | "phpstorm"
            | "rubymine"
            | "clion"
            | "goland"
            | "rider"
            | "datagrip"
            | "appcode"
            | "dataspell"
            | "aqua"
            | "gateway"
            | "fleet"
            | "androidstudio"
    )
}

/// 执行旧 `findAvailableIDE` 等价的搜索循环。
///
/// `is_scroll_draining` 对应旧版 `getIsScrollDraining()`；当其返回 true 时，本轮只等待
/// 不读取 lockfile。`search_generation` 用于取消旧搜索。
pub(crate) fn run_ide_search_loop_with_env<P, S>(
    context: &mut CliContext,
    env_values: &BTreeMap<String, String>,
    probe: &P,
    target_manager: Arc<Mutex<McpServerManager>>,
    search_generation: u64,
    mut is_scroll_draining: S,
    options: IdeRuntimeSearchOptions,
) -> Option<IdeRuntimeDiscoverySummary>
where
    P: IdeRuntimeProbe,
    S: FnMut() -> bool,
{
    let started_at = Instant::now();
    let mut attempts = 0usize;

    while started_at.elapsed() < options.max_duration
        && options
            .max_attempts
            .is_none_or(|max_attempts| attempts < max_attempts)
    {
        if search_generation != 0
            && IDE_SEARCH_GENERATION.load(Ordering::SeqCst) != search_generation
        {
            return None;
        }
        attempts += 1;

        if is_scroll_draining() {
            sleep_poll_interval(options.poll_interval);
            continue;
        }

        let mut local_context = context.clone();
        local_context.mcp_server_manager = None;
        let Ok(summary) =
            attach_discovered_ide_runtime_with_env(&mut local_context, env_values, probe)
        else {
            sleep_poll_interval(options.poll_interval);
            continue;
        };
        if search_generation != 0
            && IDE_SEARCH_GENERATION.load(Ordering::SeqCst) != search_generation
        {
            return None;
        }
        if summary.manager_injected {
            if let Some(source_manager) = local_context.mcp_server_manager {
                move_ide_server_into_shared_manager(source_manager, &target_manager);
            }
            return Some(summary);
        }

        sleep_poll_interval(options.poll_interval);
    }

    None
}

fn sleep_poll_interval(poll_interval: Duration) {
    if !poll_interval.is_zero() {
        thread::sleep(poll_interval);
    }
}

fn move_ide_server_into_shared_manager(
    source_manager: Arc<Mutex<McpServerManager>>,
    target_manager: &Arc<Mutex<McpServerManager>>,
) {
    let mut source = source_manager
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(server) = source.servers.remove(IDE_MCP_SERVER_NAME) else {
        return;
    };
    drop(source);
    let mut target = target_manager
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    target
        .servers
        .insert(IDE_MCP_SERVER_NAME.to_string(), server);
}

fn resolve_host<P>(
    platform: IdeWorkspacePlatform,
    info: &IdeLockfileInfo,
    host_override: Option<&str>,
    route_output: Option<&str>,
    probe: &P,
) -> String
where
    P: IdeRuntimeProbe,
{
    resolve_ide_host_from_route(
        platform,
        info.running_in_windows,
        host_override,
        route_output,
        |host| probe.can_connect(host, info.port),
    )
}

fn connect_and_cache_ide_tools(server: &mut poem_mcp::McpServerInstance) -> Result<(), McpError> {
    server.connect().map_err(|description| McpError::Io {
        context: t_with_params("ideRuntime.connectIdeMcpServer", &[]),
        description,
    })?;
    server.set_state(ServerState::Initializing);
    let mut handler = McpElicitationHandler::new(
        poem_mcp::FnElicitationResponder::new(|_| Ok(poem_mcp::ElicitationResult::cancel())),
        NoopElicitationHookRuntime,
    );
    let initialize = McpJsonRpcWireRequest::new(
        "ide-runtime-initialize",
        "initialize",
        Some(json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {
                "name": "PoemAI Rust",
                "version": env!("CARGO_PKG_VERSION")
            }
        })),
    );
    let initialize_response =
        server.send_jsonrpc_request_with_elicitation_dispatch(initialize, &mut handler)?;
    let initialize_result = response_result(initialize_response, "IDE MCP initialize")?;
    if capability_present(
        initialize_result
            .get("capabilities")
            .and_then(Value::as_object),
        "tools",
    ) {
        let tools =
            McpJsonRpcWireRequest::new("ide-runtime-tools-list", "tools/list", Some(json!({})));
        let tools_response =
            server.send_jsonrpc_request_with_elicitation_dispatch(tools, &mut handler)?;
        let tools_result = response_result(tools_response, "IDE MCP tools/list")?;
        server.tools = parse_tool_names(&tools_result)?;
    }
    if server
        .tools
        .iter()
        .any(|tool| tool == IDE_OPEN_DIFF_TOOL_NAME)
        && server
            .tools
            .iter()
            .any(|tool| tool == IDE_CLOSE_TAB_TOOL_NAME)
    {
        server.set_state(ServerState::Ready);
    } else {
        server.set_state(ServerState::Connected);
    }
    Ok(())
}

fn response_result(response: McpJsonRpcWireResponse, context: &str) -> Result<Value, McpError> {
    if let Some(error) = response.error {
        return Err(McpError::InvalidInput {
            reason: t_with_params(
                "ideRuntime.contextReturnedError",
                &[("context", context), ("message", &error.message)],
            ),
        });
    }
    response.result.ok_or_else(|| McpError::InvalidInput {
        reason: t_with_params(
            "ideRuntime.contextNotReturnedResult",
            &[("context", context)],
        ),
    })
}

fn capability_present(
    capabilities: Option<&serde_json::Map<String, Value>>,
    capability: &str,
) -> bool {
    capabilities
        .and_then(|capabilities| capabilities.get(capability))
        .is_some_and(|value| {
            value.as_bool().unwrap_or(false)
                || value.as_object().is_some()
                || value.as_array().is_some()
        })
}

fn parse_tool_names(result: &Value) -> Result<Vec<String>, McpError> {
    let tools = result
        .get("tools")
        .and_then(Value::as_array)
        .ok_or_else(|| McpError::InvalidInput {
            reason: t_with_params("ideRuntime.toolsListNotReturnedTools", &[]),
        })?;
    Ok(tools
        .iter()
        .filter_map(|tool| tool.get("name").and_then(Value::as_str))
        .map(ToString::to_string)
        .collect())
}

fn workspace_platform(env_values: &BTreeMap<String, String>) -> IdeWorkspacePlatform {
    if cfg!(target_os = "windows") {
        IdeWorkspacePlatform::Windows
    } else if env_values
        .get("WSL_DISTRO_NAME")
        .is_some_and(|value| !value.trim().is_empty())
    {
        IdeWorkspacePlatform::Wsl
    } else {
        IdeWorkspacePlatform::Other
    }
}

fn is_truthy_env_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn is_defined_falsy_env_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "off"
    )
}

/// IDE 运行时探针。
pub(crate) trait IdeRuntimeProbe {
    /// 当前 PID 是否仍在运行。
    fn is_process_running(&self, pid: u32) -> bool;
    /// TCP endpoint 是否可连接。
    fn can_connect(&self, host: &str, port: u16) -> bool;
    /// `ip route` 输出；仅 WSL 场景使用。
    fn ip_route_output(&self) -> Option<String>;
    /// 当前进程的父 PID。
    fn parent_process_id(&self) -> Option<u32>;
    /// 当前进程的祖先 PID 链。
    fn ancestor_process_ids(&self, limit: usize) -> Vec<u32>;
}

struct RealIdeRuntimeProbe;

impl IdeRuntimeProbe for RealIdeRuntimeProbe {
    fn is_process_running(&self, pid: u32) -> bool {
        process_running(pid)
    }

    fn can_connect(&self, host: &str, port: u16) -> bool {
        tcp_can_connect(host, port, Duration::from_millis(300))
    }

    fn ip_route_output(&self) -> Option<String> {
        Command::new("ip")
            .arg("route")
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).to_string())
    }

    fn parent_process_id(&self) -> Option<u32> {
        parent_process_id()
    }

    fn ancestor_process_ids(&self, limit: usize) -> Vec<u32> {
        ancestor_process_ids(limit)
    }
}

fn tcp_can_connect(host: &str, port: u16, timeout: Duration) -> bool {
    resolve_socket_addrs(host, port)
        .into_iter()
        .any(|addr| TcpStream::connect_timeout(&addr, timeout).is_ok())
}

fn resolve_socket_addrs(host: &str, port: u16) -> Vec<SocketAddr> {
    (host, port)
        .to_socket_addrs()
        .map(|addrs| addrs.collect())
        .unwrap_or_default()
}

fn process_running(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\"")))
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .output()
            .ok()
            .is_some_and(|output| output.status.success())
    }
}

fn parent_process_id() -> Option<u32> {
    #[cfg(target_os = "windows")]
    {
        let output = Command::new("wmic")
            .args([
                "process",
                "where",
                &format!("processid={}", std::process::id()),
                "get",
                "parentprocessid",
                "/value",
            ])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| line.strip_prefix("ParentProcessId="))
            .and_then(|value| value.trim().parse::<u32>().ok())
    }
    #[cfg(not(target_os = "windows"))]
    {
        process_parent_id(std::process::id())
    }
}

fn ancestor_process_ids(limit: usize) -> Vec<u32> {
    let mut result = Vec::new();
    let mut current = parent_process_id();
    for _ in 0..limit {
        let Some(pid) = current else {
            break;
        };
        if pid == 0 || pid == 1 {
            break;
        }
        result.push(pid);
        current = process_parent_id(pid);
    }
    result
}

fn process_parent_id(pid: u32) -> Option<u32> {
    #[cfg(target_os = "windows")]
    {
        let output = Command::new("wmic")
            .args([
                "process",
                "where",
                &format!("processid={pid}"),
                "get",
                "parentprocessid",
                "/value",
            ])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| line.strip_prefix("ParentProcessId="))
            .and_then(|value| value.trim().parse::<u32>().ok())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let output = Command::new("ps")
            .args(["-o", "ppid=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse::<u32>()
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliContext;
    use poem_mcp::IDE_OPEN_DIFF_TOOL_NAME;
    use std::fs;
    use std::process::{Command, Stdio};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[derive(Default)]
    struct TestProbe {
        connection_open: bool,
        running_pids: BTreeSet<u32>,
        parent_pid: Option<u32>,
        ancestor_pids: Vec<u32>,
    }

    impl IdeRuntimeProbe for TestProbe {
        fn is_process_running(&self, pid: u32) -> bool {
            self.running_pids.contains(&pid)
        }

        fn can_connect(&self, _host: &str, _port: u16) -> bool {
            self.connection_open
        }

        fn ip_route_output(&self) -> Option<String> {
            Some("default via 172.20.1.1 dev eth0".to_string())
        }

        fn parent_process_id(&self) -> Option<u32> {
            self.parent_pid
        }

        fn ancestor_process_ids(&self, _limit: usize) -> Vec<u32> {
            self.ancestor_pids.clone()
        }
    }

    #[test]
    fn ide_startup_auto_connect_gate_matches_legacy_sources() {
        let context = CliContext::snapshot();
        let env = BTreeMap::new();
        assert!(!should_auto_connect_ide_on_startup(&context, &env));

        let mut configured = CliContext::snapshot();
        configured.runtime_config.project.auto_connect_ide = Some(true);
        assert!(should_auto_connect_ide_on_startup(&configured, &env));

        let cli_flag_context = CliContext::snapshot().with_auto_connect_ide_flag(true);
        assert!(should_auto_connect_ide_on_startup(&cli_flag_context, &env));

        let mut supported_terminal_env = BTreeMap::new();
        supported_terminal_env.insert("TERM_PROGRAM".to_string(), "vscode".to_string());
        assert!(should_auto_connect_ide_on_startup(
            &context,
            &supported_terminal_env
        ));

        let mut sse_env = BTreeMap::new();
        sse_env.insert("POEM_CODE_SSE_PORT".to_string(), "48123".to_string());
        assert!(should_auto_connect_ide_on_startup(&context, &sse_env));

        let mut explicit_env = BTreeMap::new();
        explicit_env.insert("POEM_CODE_AUTO_CONNECT_IDE".to_string(), "true".to_string());
        assert!(should_auto_connect_ide_on_startup(&context, &explicit_env));

        explicit_env.insert(
            "POEM_CODE_AUTO_CONNECT_IDE".to_string(),
            "false".to_string(),
        );
        assert!(!should_auto_connect_ide_on_startup(
            &configured,
            &explicit_env
        ));
    }

    #[test]
    fn attach_discovered_ide_runtime_injects_disconnected_manager_from_lockfile() {
        let root = temp_root("poem-cli-ide-runtime");
        let config_home = root.join("config");
        let ide_dir = config_home.join("ide");
        fs::create_dir_all(&ide_dir).unwrap();
        fs::write(
            ide_dir.join("48123.lock"),
            r#"{"workspaceFolders":["D:\\repo"],"ideName":"VS Code","runningInWindows":false}"#,
        )
        .unwrap();
        let mut env = BTreeMap::new();
        env.insert(
            "POEM_CONFIG_DIR".to_string(),
            config_home.to_string_lossy().to_string(),
        );
        env.insert(
            "POEM_CODE_IDE_SKIP_VALID_CHECK".to_string(),
            "1".to_string(),
        );
        let mut context = CliContext::snapshot().with_workspace_root(root.join("repo"));

        let summary = attach_discovered_ide_runtime_with_env(
            &mut context,
            &env,
            &TestProbe {
                connection_open: true,
                ..TestProbe::default()
            },
        )
        .unwrap();

        assert_eq!(summary.detected_ides, 1);
        assert!(summary.manager_injected);
        assert!(!summary.connected);
        let manager = context.mcp_server_manager.unwrap();
        let manager = manager.lock().unwrap();
        let server = manager.get_server(IDE_MCP_SERVER_NAME).unwrap();
        assert_eq!(server.config.name, IDE_MCP_SERVER_NAME);
        assert!(!server.is_connected());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn parse_tool_names_reads_open_diff_tool() {
        let result = json!({
            "tools": [
                {"name": IDE_OPEN_DIFF_TOOL_NAME, "description": ""},
                {"name": IDE_CLOSE_TAB_TOOL_NAME, "description": ""}
            ]
        });
        assert_eq!(
            parse_tool_names(&result).unwrap(),
            vec![IDE_OPEN_DIFF_TOOL_NAME, IDE_CLOSE_TAB_TOOL_NAME]
        );
    }

    #[test]
    fn connect_and_cache_ide_tools_marks_ready_only_after_real_tools_list() {
        let Some(python) = find_python_command() else {
            eprintln!("skip: python executable not found");
            return;
        };
        let script_path = write_temp_ide_mcp_server();
        let config = poem_mcp::McpServerConfig::stdio(IDE_MCP_SERVER_NAME, python)
            .with_args(vec![script_path.to_string_lossy().to_string()]);
        let mut server = poem_mcp::McpServerInstance::new(config);

        connect_and_cache_ide_tools(&mut server).unwrap();

        assert_eq!(server.state, ServerState::Ready);
        assert!(
            server
                .tools
                .iter()
                .any(|tool| tool == IDE_OPEN_DIFF_TOOL_NAME)
        );
        assert!(
            server
                .tools
                .iter()
                .any(|tool| tool == IDE_CLOSE_TAB_TOOL_NAME)
        );
        let _ = server.disconnect();
        let _ = fs::remove_file(script_path);
    }

    #[test]
    fn attach_discovered_ide_runtime_does_not_select_ambiguous_ides() {
        let root = temp_root("poem-cli-ide-runtime-ambiguous");
        let config_home = root.join("config");
        let ide_dir = config_home.join("ide");
        fs::create_dir_all(&ide_dir).unwrap();
        fs::write(
            ide_dir.join("48123.lock"),
            r#"{"workspaceFolders":["D:\\repo"],"ideName":"VS Code","runningInWindows":false}"#,
        )
        .unwrap();
        fs::write(
            ide_dir.join("48124.lock"),
            r#"{"workspaceFolders":["D:\\repo"],"ideName":"Cursor","runningInWindows":false}"#,
        )
        .unwrap();
        let mut env = BTreeMap::new();
        env.insert(
            "POEM_CONFIG_DIR".to_string(),
            config_home.to_string_lossy().to_string(),
        );
        env.insert(
            "POEM_CODE_IDE_SKIP_VALID_CHECK".to_string(),
            "1".to_string(),
        );
        let mut context = CliContext::snapshot().with_workspace_root(root.join("repo"));

        let summary = attach_discovered_ide_runtime_with_env(
            &mut context,
            &env,
            &TestProbe {
                connection_open: true,
                ..TestProbe::default()
            },
        )
        .unwrap();

        assert_eq!(summary.detected_ides, 2);
        assert!(!summary.manager_injected);
        assert!(context.mcp_server_manager.is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ide_search_loop_skips_scroll_drain_then_injects_shared_manager() {
        let root = temp_root("poem-cli-ide-runtime-loop");
        let config_home = root.join("config");
        let ide_dir = config_home.join("ide");
        fs::create_dir_all(&ide_dir).unwrap();
        let mut env = BTreeMap::new();
        env.insert(
            "POEM_CONFIG_DIR".to_string(),
            config_home.to_string_lossy().to_string(),
        );
        env.insert(
            "POEM_CODE_IDE_SKIP_VALID_CHECK".to_string(),
            "1".to_string(),
        );
        let mut context = CliContext::snapshot().with_workspace_root(root.join("repo"));
        let target_manager = Arc::new(Mutex::new(McpServerManager::new()));
        let mut drain_checks = 0usize;

        let summary = run_ide_search_loop_with_env(
            &mut context,
            &env,
            &TestProbe {
                connection_open: true,
                ..TestProbe::default()
            },
            target_manager.clone(),
            0,
            || {
                drain_checks += 1;
                if drain_checks == 1 {
                    fs::write(
                        ide_dir.join("48123.lock"),
                        r#"{"workspaceFolders":["D:\\repo"],"ideName":"VS Code","runningInWindows":false}"#,
                    )
                    .unwrap();
                    true
                } else {
                    false
                }
            },
            IdeRuntimeSearchOptions {
                max_duration: Duration::from_secs(1),
                poll_interval: Duration::ZERO,
                max_attempts: Some(3),
            },
        )
        .unwrap();

        assert_eq!(summary.detected_ides, 1);
        assert!(summary.manager_injected);
        assert_eq!(drain_checks, 2);
        let manager = target_manager.lock().unwrap();
        assert!(manager.get_server(IDE_MCP_SERVER_NAME).is_some());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ide_search_loop_aborts_stale_generation() {
        let root = temp_root("poem-cli-ide-runtime-abort");
        let config_home = root.join("config");
        let ide_dir = config_home.join("ide");
        fs::create_dir_all(&ide_dir).unwrap();
        fs::write(
            ide_dir.join("48123.lock"),
            r#"{"workspaceFolders":["D:\\repo"],"ideName":"VS Code","runningInWindows":false}"#,
        )
        .unwrap();
        let mut env = BTreeMap::new();
        env.insert(
            "POEM_CONFIG_DIR".to_string(),
            config_home.to_string_lossy().to_string(),
        );
        env.insert(
            "POEM_CODE_IDE_SKIP_VALID_CHECK".to_string(),
            "1".to_string(),
        );
        let mut context = CliContext::snapshot().with_workspace_root(root.join("repo"));
        let target_manager = Arc::new(Mutex::new(McpServerManager::new()));
        IDE_SEARCH_GENERATION.store(100, Ordering::SeqCst);

        let summary = run_ide_search_loop_with_env(
            &mut context,
            &env,
            &TestProbe {
                connection_open: true,
                ..TestProbe::default()
            },
            target_manager.clone(),
            99,
            || false,
            IdeRuntimeSearchOptions {
                max_duration: Duration::from_secs(1),
                poll_interval: Duration::ZERO,
                max_attempts: Some(1),
            },
        );

        assert!(summary.is_none());
        assert!(target_manager.lock().unwrap().is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn attach_discovered_ide_runtime_uses_pid_ancestry_to_disambiguate_supported_terminal() {
        let root = temp_root("poem-cli-ide-runtime-ancestry");
        let config_home = root.join("config");
        let ide_dir = config_home.join("ide");
        fs::create_dir_all(&ide_dir).unwrap();
        fs::write(
            ide_dir.join("48123.lock"),
            r#"{"workspaceFolders":["D:\\repo"],"pid":111,"ideName":"Other VS Code","runningInWindows":false}"#,
        )
        .unwrap();
        fs::write(
            ide_dir.join("48124.lock"),
            r#"{"workspaceFolders":["D:\\repo"],"pid":222,"ideName":"Parent VS Code","runningInWindows":false}"#,
        )
        .unwrap();
        let mut env = BTreeMap::new();
        env.insert(
            "POEM_CONFIG_DIR".to_string(),
            config_home.to_string_lossy().to_string(),
        );
        env.insert(
            "POEM_CODE_IDE_SKIP_VALID_CHECK".to_string(),
            "1".to_string(),
        );
        env.insert("TERM_PROGRAM".to_string(), "vscode".to_string());
        let mut context = CliContext::snapshot().with_workspace_root(root.join("repo"));

        let summary = attach_discovered_ide_runtime_with_env(
            &mut context,
            &env,
            &TestProbe {
                connection_open: true,
                running_pids: BTreeSet::from([111, 222]),
                parent_pid: Some(222),
                ancestor_pids: Vec::new(),
            },
        )
        .unwrap();

        assert_eq!(summary.detected_ides, 1);
        assert!(summary.manager_injected);
        let manager = context.mcp_server_manager.unwrap();
        let manager = manager.lock().unwrap();
        let server = manager.get_server(IDE_MCP_SERVER_NAME).unwrap();
        assert_eq!(
            server.config.env.get("ideName").map(String::as_str),
            Some("Parent VS Code")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn attach_discovered_ide_runtime_skips_ancestry_when_env_port_matches() {
        let root = temp_root("poem-cli-ide-runtime-env-port");
        let config_home = root.join("config");
        let ide_dir = config_home.join("ide");
        fs::create_dir_all(&ide_dir).unwrap();
        fs::write(
            ide_dir.join("48123.lock"),
            r#"{"workspaceFolders":["D:\\repo"],"pid":111,"ideName":"Env VS Code","runningInWindows":false}"#,
        )
        .unwrap();
        let mut env = BTreeMap::new();
        env.insert(
            "POEM_CONFIG_DIR".to_string(),
            config_home.to_string_lossy().to_string(),
        );
        env.insert("POEM_CODE_SSE_PORT".to_string(), "48123".to_string());
        env.insert("TERM_PROGRAM".to_string(), "vscode".to_string());
        let mut context = CliContext::snapshot().with_workspace_root(root.join("repo"));

        let summary = attach_discovered_ide_runtime_with_env(
            &mut context,
            &env,
            &TestProbe {
                connection_open: true,
                running_pids: BTreeSet::from([111]),
                parent_pid: Some(999),
                ancestor_pids: Vec::new(),
            },
        )
        .unwrap();

        assert_eq!(summary.detected_ides, 1);
        assert!(summary.manager_injected);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn detect_ide_runtime_candidates_can_include_invalid_ides() {
        let root = temp_root("poem-cli-ide-runtime-detect-list");
        let config_home = root.join("config");
        let ide_dir = config_home.join("ide");
        fs::create_dir_all(&ide_dir).unwrap();
        let workspace = root.join("repo");
        let workspace_json = workspace.to_string_lossy().replace('\\', "\\\\");
        let other_json = root.join("other").to_string_lossy().replace('\\', "\\\\");
        fs::write(
            ide_dir.join("48123.lock"),
            format!(
                r#"{{"workspaceFolders":["{workspace_json}"],"pid":111,"ideName":"VS Code","runningInWindows":false}}"#
            ),
        )
        .unwrap();
        fs::write(
            ide_dir.join("48124.lock"),
            format!(
                r#"{{"workspaceFolders":["{other_json}"],"pid":222,"ideName":"Cursor","runningInWindows":false}}"#
            ),
        )
        .unwrap();
        let mut env = BTreeMap::new();
        env.insert(
            "POEM_CONFIG_DIR".to_string(),
            config_home.to_string_lossy().to_string(),
        );
        let context = CliContext::snapshot().with_workspace_root(workspace);

        let detection = detect_ide_runtime_candidates_with_env(
            &context,
            &env,
            &TestProbe {
                connection_open: true,
                running_pids: BTreeSet::from([111, 222]),
                ..TestProbe::default()
            },
            true,
        )
        .unwrap();

        assert_eq!(detection.detected_ides.len(), 2);
        assert!(
            detection
                .detected_ides
                .iter()
                .any(|ide| ide.port == 48123 && ide.name == "VS Code" && ide.is_valid)
        );
        assert!(
            detection
                .detected_ides
                .iter()
                .any(|ide| ide.port == 48124 && ide.name == "Cursor" && !ide.is_valid)
        );
        let _ = fs::remove_dir_all(root);
    }

    fn temp_root(prefix: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn find_python_command() -> Option<String> {
        ["python", "py"].into_iter().find_map(|command| {
            Command::new(command)
                .arg("--version")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .ok()
                .filter(|status| status.success())
                .map(|_| command.to_string())
        })
    }

    fn write_temp_ide_mcp_server() -> PathBuf {
        let path = temp_root("poem-cli-ide-runtime-stdio").with_extension("py");
        fs::write(
            &path,
            r#"
import json
import sys

for line in sys.stdin:
    request = json.loads(line)
    # 通知（如 notifications/initialized）没有 id，JSON-RPC 规定不能回复。
    if "id" not in request:
        continue
    method = request.get("method")
    if method == "initialize":
        result = {
            "protocolVersion": "2025-06-18",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "ide-fixture", "version": "1.0.0"}
        }
    elif method == "tools/list":
        result = {
            "tools": [
                {"name": "openDiff", "description": "", "inputSchema": {"type": "object"}},
                {"name": "close_tab", "description": "", "inputSchema": {"type": "object"}}
            ]
        }
    else:
        result = {}
    print(json.dumps({"jsonrpc": "2.0", "id": request.get("id"), "result": result}), flush=True)
"#,
        )
        .unwrap();
        path
    }
}
