//! PoemAI Rust CLI 真实进程入口。
//!
//! 该入口负责把进程参数交给库层执行，并根据结构化输出设置退出码。

// 进程加固：在 main 之前自动执行
// 这会通过 #[ctor] 属性在进程启动时自动调用进程加固代码
#[cfg(not(debug_assertions))]
use poem_hardening as _;

use crate::execute_from_env_with_remote_cancellation;

/// 启动模式枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaunchMode {
    /// 终端 TUI 模式。
    Tui,
    /// GUI 桌面模式（Tauri）。
    Gui,
}

/// 检测启动模式。
///
/// 优先级：
/// 1. 显式 `--gui` 或 `--tui` 参数
/// 2. Windows: 检测是否有控制台窗口（双击启动无控制台）
/// 3. Unix: 检测是否连接到 TTY
/// 4. 默认 TUI 模式
fn detect_launch_mode() -> LaunchMode {
    // 1. 显式参数优先
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--gui") {
        return LaunchMode::Gui;
    }
    if args.iter().any(|a| a == "--tui") {
        return LaunchMode::Tui;
    }

    if args.len() > 1 {
        return LaunchMode::Tui;
    }

    // 2. Windows: 检测控制台窗口
    #[cfg(windows)]
    {
        if !has_console_window() {
            return LaunchMode::Gui;
        }
    }

    // 3. Unix: 检测 TTY (使用 stdin 检查)
    #[cfg(not(windows))]
    {
        use std::io::IsTerminal;
        if !std::io::stdin().is_terminal() {
            return LaunchMode::Gui;
        }
    }

    LaunchMode::Tui
}

/// Windows 平台检测是否有控制台窗口。
#[cfg(windows)]
fn has_console_window() -> bool {
    // 使用 GetConsoleWindow API 检测
    // 如果返回 NULL 或无效句柄，说明是从 Explorer 双击启动
    use windows::Win32::System::Console::GetConsoleWindow;

    unsafe {
        let hwnd = GetConsoleWindow();
        // 如果控制台窗口句柄为 null，说明没有控制台
        !hwnd.0.is_null()
    }
}

/// 启动 PoemAI CLI 进程。
///
/// 函数从当前进程读取参数和环境变量，并把实际解析、配置加载和命令执行交给库层。
/// 成功时写入标准输出，失败时写入标准错误。
/// 该函数不直接访问旧项目目录，也不会修改用户配置文件。
pub fn run_process_entry() -> i32 {
    // Unix ctor runs before main, but `POEM_DISABLE_HARDENING` can make it
    // return false. Every release platform checks the result at the real entry
    // so that override cannot silently launch an unhardened process.
    if !poem_hardening::may_start_process() {
        eprintln!("process hardening could not be applied; refusing to start");
        return 1;
    }

    poem_telemetry::init::install_process_logging();
    // 语言必须在命令行解析和任何输出之前确定：配置 > 系统语言 > 中文。
    crate::startup_language::init_startup_language();
    // `poem Androidlogin`：转发给同目录的 poem-android（避免与 poem-gui-core 循环依赖）。
    if crate::android_forward::is_android_login(std::env::args().nth(1).as_deref()) {
        let rest = std::env::args().skip(2).collect::<Vec<_>>();
        return crate::android_forward::run(&rest);
    }
    if std::env::args().nth(1).as_deref() == Some("cache-status") {
        let result = std::env::current_dir()
            .map_err(|e| e.to_string())
            .and_then(|workspace| poem_config::cache_migration::storage_status(&workspace));
        return match result {
            Ok(status) => {
                println!("{}", serde_json::to_string_pretty(&status).unwrap());
                0
            }
            Err(error) => {
                eprintln!("{error}");
                1
            }
        };
    }
    if std::env::args().nth(1).as_deref() == Some("storage-move") {
        let arguments = std::env::args().skip(2).collect::<Vec<_>>();
        if arguments.len() != 2 {
            eprintln!(
                "usage: poem-cli storage-move <category> <absolute-directory> (current directory is the workspace)"
            );
            return 2;
        }
        let result = std::env::current_dir()
            .map_err(|e| e.to_string())
            .and_then(|workspace| {
                poem_config::cache_migration::migrate_directory(
                    &workspace,
                    &arguments[0],
                    std::path::Path::new(&arguments[1]),
                )
            });
        return match result {
            Ok(report) => {
                println!("{}", serde_json::to_string_pretty(&report).unwrap());
                0
            }
            Err(error) => {
                eprintln!("{error}");
                1
            }
        };
    }
    if std::env::args().nth(1).as_deref() == Some("cache-migrate") {
        let arguments = std::env::args().skip(2).collect::<Vec<_>>();
        if arguments.len() != 1 {
            eprintln!(
                "usage: poem-cli cache-migrate <absolute-cache-directory> (current directory is the workspace)"
            );
            return 2;
        }
        let result = std::env::current_dir()
            .map_err(|e| e.to_string())
            .and_then(|workspace| {
                poem_config::cache_migration::migrate(
                    &workspace,
                    std::path::Path::new(&arguments[0]),
                )
            });
        return match result {
            Ok(report) => {
                println!("{}", serde_json::to_string_pretty(&report).unwrap());
                0
            }
            Err(error) => {
                eprintln!("{error}");
                1
            }
        };
    }
    if let Err(error) = poem_config::cache_migration::register_process() {
        eprintln!("{error}");
        return 1;
    }

    // MCP stdio is a protocol process: it must never enter GUI/TUI startup or
    // write human-readable diagnostics to stdout before the JSON-RPC stream.
    if std::env::args().nth(1).as_deref() == Some("--mcp-server") {
        return run_mcp_server_from_stdio();
    }
    if let Some(result) = poem_plugins::wasm::run_plugin_host_worker_from_process_args() {
        return match result {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("{error}");
                1
            }
        };
    }
    // 检测启动模式
    let mode = detect_launch_mode();

    match mode {
        LaunchMode::Gui => {
            eprintln!("{}", poem_i18n::t("cli.startup.guiBinary"));
            eprintln!("{}", poem_i18n::t("cli.startup.guiUsage"));
            1
        }
        LaunchMode::Tui => {
            // TUI 模式：处理特殊模式或正常 CLI 执行
            match std::env::args().nth(1).as_deref() {
                Some("--chrome-native-host") => return run_chrome_native_host_from_stdio(),
                Some("--poem-in-chrome-mcp") => return run_poem_in_chrome_mcp_from_stdio(),
                Some("--mcp-server") => return run_mcp_server_from_stdio(),
                _ => {}
            }
            let _metrics_endpoint = start_metrics_endpoint_from_env();
            let _otlp_exporter = start_otlp_exporter_from_env();
            let remote_cancellation = poem_remote::RemoteCancellationToken::new();
            let signal_cancellation = remote_cancellation.clone();
            let _interrupt_registration =
                match poem_session::interrupt::register_interrupt_handler(move || {
                    signal_cancellation.cancel()
                }) {
                    Ok(registration) => registration,
                    Err(error) => {
                        eprintln!(
                            "{}",
                            poem_i18n::t_with_params(
                                "cli.startup.cancelFailed",
                                &[("detail", &error.to_string())]
                            )
                        );
                        return 1;
                    }
                };
            match execute_from_env_with_remote_cancellation(Some(remote_cancellation)) {
                Ok(output) => {
                    if !output.stdout.is_empty() {
                        println!("{}", output.stdout);
                    }
                    if !output.stderr.is_empty() {
                        eprintln!("{}", output.stderr);
                    }
                    output.code
                }
                Err(error) => {
                    eprintln!("{}", error.envelope());
                    error.exit_code()
                }
            }
        }
    }
}

fn start_metrics_endpoint_from_env() -> Option<poem_telemetry::MetricsEndpoint> {
    let value = std::env::var("POEM_METRICS_ADDR").ok()?;
    let address = match value.parse() {
        Ok(address) => address,
        Err(error) => {
            eprintln!("invalid POEM_METRICS_ADDR '{value}': {error}");
            return None;
        }
    };
    match poem_telemetry::MetricsEndpoint::start(address) {
        Ok(endpoint) => {
            eprintln!(
                "{}",
                poem_i18n::t_with_params(
                    "cli.processEntry.prometheusListening",
                    &[("address", &endpoint.address().to_string())]
                )
            );
            Some(endpoint)
        }
        Err(error) => {
            eprintln!(
                "{}",
                poem_i18n::t_with_params(
                    "cli.processEntry.prometheusStartFailed",
                    &[("error", &error.to_string())]
                )
            );
            None
        }
    }
}

/// 启动 OTLP 指标导出器（环境变量 `POEM_OTLP_ENDPOINT` 触发）。
///
/// 与 Prometheus 端点互补：Prometheus 是 pull 模型（被外部抓取），
/// OTLP 是 push 模型（主动推送到 collector）。两者可同时启用。
/// 导出器在独立后台线程批量刷新，失败隔离不影响主流程。
fn start_otlp_exporter_from_env() -> Option<poem_telemetry::OtlpMetricsExporter> {
    let endpoint = std::env::var("POEM_OTLP_ENDPOINT")
        .ok()
        .filter(|v| !v.trim().is_empty())?;
    let mut config = poem_telemetry::OtlpExporterConfig::new(endpoint.trim());
    // 可选：自定义刷新间隔与请求头
    if let Ok(interval_secs) = std::env::var("POEM_OTLP_INTERVAL_SECS") {
        if let Ok(secs) = interval_secs.parse::<u64>() {
            config.interval = std::time::Duration::from_secs(secs);
        }
    }
    match poem_telemetry::OtlpMetricsExporter::start(config) {
        Ok(exporter) => {
            eprintln!("{}", poem_i18n::t("cli.processEntry.otlpStarted"));
            Some(exporter)
        }
        Err(error) => {
            eprintln!(
                "{}",
                poem_i18n::t_with_params(
                    "cli.processEntry.otlpStartFailed",
                    &[("error", &error.to_string())]
                )
            );
            None
        }
    }
}

/// 运行 Chrome native host 的二进制 stdio 入口。
///
/// 该函数只处理已经迁移的 native messaging frame loop，不启动 socket/named-pipe MCP server。
/// 输入来自 stdin，输出直接写 stdout，不能使用 `println!`。
fn run_chrome_native_host_from_stdio() -> i32 {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let listener = match poem_mcp::bind_current_chrome_native_host_listener() {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("{error}");
            return 1;
        }
    };
    if let Err(error) = poem_mcp::run_chrome_native_host_transport(stdin, stdout.lock(), listener) {
        eprintln!("{error}");
        return 1;
    }
    0
}

/// 运行 Poem in Chrome MCP 的二进制 stdio 入口。
///
/// 该函数读取 MCP client 帧并写出 Chrome native messaging `tool_request` 帧。真实
/// socket/named-pipe 监听由 `bind_current_chrome_native_host_listener` 建立；当前入口把
/// MCP 请求转换为 Chrome native messaging 请求，并通过该监听器完成真实转发。
fn run_poem_in_chrome_mcp_from_stdio() -> i32 {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    if let Err(error) = poem_mcp::run_chrome_mcp_bridge_stream(stdin.lock(), stdout.lock()) {
        eprintln!("{error}");
        return 1;
    }
    0
}

/// Run the PoemAI MCP server over line-delimited JSON-RPC stdio.
/// No CLI text is written to stdout because stdout is the protocol channel.
fn run_mcp_server_from_stdio() -> i32 {
    match crate::agent_board_mcp::run_from_stdio(&std::env::args().skip(2).collect::<Vec<_>>()) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!(
                "{}",
                poem_i18n::t_with_params(
                    "cli.processEntry.mcpServerStopped",
                    &[("error", &error.to_string())]
                )
            );
            1
        }
    }
}
