//! PoemAI GUI 模块。
//!
//! 使用 Tauri 2 构建桌面应用，前端使用 React + TailwindCSS。

use std::process::ExitCode;

/// 本地时间前缀，格式 `HH:MM:SS.mmm`，供下面遮蔽标准输出宏的两个宏使用。
#[doc(hidden)]
pub fn log_timestamp() -> impl std::fmt::Display {
    chrono::Local::now().format("%H:%M:%S%.3f")
}

// 遮蔽标准 `println!`/`eprintln!`：本 crate 内（必须写在所有 `mod` 声明之前，
// 靠宏的文本作用域生效）每行日志统一加 `[时:分:秒]` 前缀，便于对照卡顿发生的时刻。
macro_rules! println {
    () => { ::std::println!("[{}]", $crate::log_timestamp()) };
    ($($arg:tt)*) => {
        ::std::println!("[{}] {}", $crate::log_timestamp(), ::std::format_args!($($arg)*))
    };
}
macro_rules! eprintln {
    () => { ::std::eprintln!("[{}]", $crate::log_timestamp()) };
    ($($arg:tt)*) => {
        ::std::eprintln!("[{}] {}", $crate::log_timestamp(), ::std::format_args!($($arg)*))
    };
}

/// 启动 Tauri GUI 应用。
pub fn run() -> ExitCode {
    poem_telemetry::init::install_process_logging();
    // A GUI executable may be reused as the isolated WASM worker. Dispatch
    // before Tauri/single-instance setup so plugin calls never launch a window.
    if let Some(result) = poem_plugins::wasm::run_plugin_host_worker_from_process_args() {
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::from(1)
            }
        };
    }
    if let Err(error) = poem_config::cache_migration::register_process() {
        eprintln!("{error}");
        return ExitCode::from(1);
    }
    let _ = std::thread::Builder::new()
        .name("private-session-migration".into())
        .spawn(poem_session::private_storage::migrate_registered_sessions);
    match crate::app::build_app() {
        Ok(app) => {
            app.run(|app_handle, event| {
                if matches!(
                    event,
                    tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
                ) {
                    // Tauri may keep managed state alive while dispatching the
                    // final event. Close MCP providers here so local Python
                    // stdio children receive shutdown before the process ends.
                    crate::commands::plugin_embed::kill_all();
                    crate::app::shutdown_mcp_for_exit(&app_handle);
                    crate::app::local_services_script("stop");
                }
            });
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("GUI error: {e}");
            ExitCode::from(1)
        }
    }
}

// 内部模块
/// 测试进程级隔离：在任何测试运行之前，把用户目录指到一个临时目录。
///
/// 很多测试会写“用户级设置”（`~/.poem/settings.json`），而路径是在运行时从
/// `POEM_CONFIG_DIR`/`USERPROFILE`/`HOME` 解析的。逐个测试隔离既漏又守不住新增的测试，
/// 所以在进程启动时统一指走，真实配置从一开始就不在这个测试进程的视野里。
/// 需要自己设置这些变量的测试（如 `IsolatedUserHome`）会覆盖并在结束时恢复到这里的值。
#[cfg(test)]
mod test_process_isolation {
    #[ctor::ctor]
    fn isolate_user_home_for_all_tests() {
        let original_temp = std::env::temp_dir();
        let root = original_temp.join(format!("poem-test-home-{}", std::process::id()));
        let config_home = root.join(".poem");
        // 临时目录也放进隔离家目录：工作区设置发现是从测试目录一路向上找 `.poem`，
        // 只有临时目录位于 `USERPROFILE` 之下，查找才会在隔离家目录停住，
        // 而不会越过去读到（甚至写到）真实的 ~/.poem。
        let temp_root = root.join("tmp");
        let _ = std::fs::create_dir_all(&config_home);
        let _ = std::fs::create_dir_all(&temp_root);
        // SAFETY: 在 main 之前、单线程阶段执行，此时没有其它线程读写环境变量。
        unsafe {
            std::env::set_var("POEM_CONFIG_DIR", &config_home);
            std::env::set_var("CLAUDE_CONFIG_DIR", &config_home);
            std::env::set_var("USERPROFILE", &root);
            std::env::set_var("HOME", &root);
            std::env::set_var("APPDATA", &root);
            std::env::set_var("LOCALAPPDATA", &root);
            std::env::set_var("XDG_CONFIG_HOME", &root);
            std::env::set_var("TMP", &temp_root);
            std::env::set_var("TEMP", &temp_root);
            std::env::set_var("TMPDIR", &temp_root);
        }
        // 清理早先测试进程遗留的临时家目录（进程号已不存在的才会留下）。
        if let Ok(entries) = std::fs::read_dir(&original_temp) {
            let me = format!("poem-test-home-{}", std::process::id());
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("poem-test-home-") && name != me {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
    }
}

pub mod agent_bridge;
mod app;
pub mod commands;
mod cron_runtime;
pub mod error;
mod events;
mod memos_services;
mod mobile_relay;
mod sync_cache;
// History is archived by the relay only when a phone requests a page.
mod model_sync_push;
pub mod state;

// 导出状态供命令使用
pub use state::GuiState;
