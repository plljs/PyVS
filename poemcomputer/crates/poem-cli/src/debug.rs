//! Debug 模式日志。
//!
//! 当命令行传入 `--debug` 时，在应用日志目录创建私有日志文件，
//! 记录程序运行过程中的关键事件和调试信息。
//! 日志格式为 `[YYYY-MM-DD HH:MM:SS.mmm] [LEVEL] message`。
//!
//! 日志内容包括：
//! - 软件启动/退出
//! - 用户输入
//! - 命令解析与执行
//! - 函数进入/退出（含耗时）
//! - 线程创建/退出
//! - API 请求/响应
//! - 工具调用/结果
//! - 会话事件
//! - 错误与警告

use poem_i18n::t_with_params;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Debug 日志级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugLevel {
    /// 调试信息。
    Debug,
    /// 一般信息。
    Info,
    /// 警告。
    Warn,
    /// 错误。
    Error,
}

impl DebugLevel {
    /// 返回级别标签。
    fn as_str(&self) -> &'static str {
        match self {
            DebugLevel::Debug => "DEBUG",
            DebugLevel::Info => "INFO",
            DebugLevel::Warn => "WARN",
            DebugLevel::Error => "ERROR",
        }
    }
}

/// 最多保留的历史 debug 日志数量（不含当前这份）。
const DEBUG_LOG_KEEP: usize = 20;
/// 历史 debug 日志的最长保留时间。
const DEBUG_LOG_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(14 * 24 * 3600);

/// 清理历史 debug 日志：每次 `--debug` 启动都会新建一份，从不清理会无限增长。
/// 删除超过保留期的，以及按修改时间排序后超出数量上限的；永远不动 `current`
/// 和非 `debug-*.log` 的文件。清理失败只忽略，不影响启动。
fn prune_debug_logs(directory: &Path, current: &Path) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let now = std::time::SystemTime::now();
    let mut logs: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            if !(name.starts_with("debug-") && name.ends_with(".log")) || path == current {
                return None;
            }
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((modified, path))
        })
        .collect();
    // 新的在前。
    logs.sort_by(|a, b| b.0.cmp(&a.0));
    for (index, (modified, path)) in logs.into_iter().enumerate() {
        let too_old = now
            .duration_since(modified)
            .is_ok_and(|age| age > DEBUG_LOG_MAX_AGE);
        if index >= DEBUG_LOG_KEEP || too_old {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Debug 日志记录器。
///
/// 线程安全：内部使用 `Mutex` 保护文件写入。
/// 当 debug 模式关闭时，所有写入操作为空操作（零开销）。
pub struct DebugLogger {
    /// 日志文件路径。
    path: PathBuf,
    /// 日志文件句柄，用 Mutex 保护以支持多线程写入。
    file: Option<Mutex<File>>,
}

impl DebugLogger {
    /// 创建并初始化 debug logger。
    ///
    /// 如果 `enabled` 为 `true`，在应用日志目录创建唯一的私有日志。
    /// 如果 `enabled` 为 `false`，返回一个空操作的 logger。
    pub fn init(enabled: bool, _workspace_root: &Path) -> Self {
        if !enabled {
            return Self {
                path: PathBuf::new(),
                file: None,
            };
        }

        let directory = poem_config::cache_migration::global_logs_directory();
        let path = directory.join(format!("debug-{}.log", uuid::Uuid::new_v4()));
        let opened = std::fs::create_dir_all(&directory)
            .and_then(|_| poem_config::private_file::create_new(&path));
        if opened.is_ok() {
            prune_debug_logs(&directory, &path);
        }
        match opened {
            Ok(file) => {
                let logger = Self {
                    path,
                    file: Some(Mutex::new(file)),
                };
                logger.log(
                    DebugLevel::Info,
                    "══════════════════════════════════════════════════",
                );
                logger.log(
                    DebugLevel::Info,
                    &format!(
                        "  PoemAI debug session started — log_path={}",
                        logger.path.display()
                    ),
                );
                logger.log(
                    DebugLevel::Info,
                    &format!(
                        "  PID={}  Thread={:?}",
                        std::process::id(),
                        std::thread::current().name().unwrap_or("<unnamed>")
                    ),
                );
                logger.log(
                    DebugLevel::Info,
                    "══════════════════════════════════════════════════",
                );
                logger
            }
            Err(e) => {
                eprintln!(
                    "{}",
                    t_with_params("debug.cannotCreateDebugLog", &[("error", &e.to_string())])
                );
                Self { path, file: None }
            }
        }
    }

    /// 是否启用 debug 模式。
    pub fn is_enabled(&self) -> bool {
        self.file.is_some()
    }

    /// 获取日志文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    // ─── 核心写入方法 ────────────────────────────────────────

    /// 写入一条日志。
    ///
    /// 如果 debug 模式未启用，此操作为空操作。
    pub fn log(&self, level: DebugLevel, message: &str) {
        let Some(file) = &self.file else {
            return;
        };

        let timestamp = chrono_now_string();
        let message = poem_secrets::sanitize(message);
        let line = format!("[{}] [{}] {}\n", timestamp, level.as_str(), message);

        if let Ok(mut file) = file.lock() {
            let _ = file.write_all(line.as_bytes());
            let _ = file.flush();
        }
    }

    /// 记录 DEBUG 级别日志。
    pub fn debug(&self, message: &str) {
        self.log(DebugLevel::Debug, message);
    }

    /// 记录 INFO 级别日志。
    pub fn info(&self, message: &str) {
        self.log(DebugLevel::Info, message);
    }

    /// 记录 WARN 级别日志。
    pub fn warn(&self, message: &str) {
        self.log(DebugLevel::Warn, message);
    }

    /// 记录 ERROR 级别日志。
    pub fn error(&self, message: &str) {
        self.log(DebugLevel::Error, message);
    }

    // ─── 软件生命周期 ────────────────────────────────────────

    /// 记录软件启动。
    pub fn log_program_start(&self, version: &str, args: &[String]) {
        self.info(&format!(
            "PROGRAM_START: version={version} arg_count={}",
            args.len()
        ));
    }

    /// 记录软件退出。
    pub fn log_program_end(&self, exit_code: i32, total_elapsed_ms: u64) {
        self.info(&format!(
            "PROGRAM_END: exit_code={exit_code} total_elapsed_ms={total_elapsed_ms}"
        ));
        self.info("══════════════════════════════════════════════════");
        self.info("  PoemAI debug session ended");
        self.info("══════════════════════════════════════════════════");
    }

    // ─── 用户输入 ────────────────────────────────────────────

    /// 记录用户输入。
    pub fn log_user_input(&self, input: &str) {
        self.info(&format!("USER_INPUT: chars={}", input.chars().count()));
    }

    /// 记录用户输入（含行数）。
    pub fn log_user_input_multiline(&self, input: &str, line_count: usize) {
        self.info(&format!(
            "USER_INPUT: lines={line_count} chars={}",
            input.chars().count()
        ));
    }

    // ─── 命令解析与执行 ──────────────────────────────────────

    /// 记录 CLI 参数原始值。
    pub fn log_raw_args(&self, args: &[String]) {
        self.debug(&format!("CLI_ARGS: count={}", args.len()));
    }

    /// 记录命令解析结果。
    pub(crate) fn log_command_dispatch(&self, command: &crate::CliCommand) -> &'static str {
        let name = command.log_name();
        self.log_command_parsed(name);
        self.log_command_start(name);
        name
    }

    pub fn log_command_parsed(&self, command_name: &str) {
        self.info(&format!("COMMAND_PARSED: command={command_name}"));
    }

    /// 记录命令执行开始。
    pub fn log_command_start(&self, command_name: &str) {
        self.info(&format!("COMMAND_START: command={command_name}"));
    }

    /// 记录命令执行结束。
    pub fn log_command_end(&self, command_name: &str, success: bool, elapsed_ms: u64) {
        let status = if success { "OK" } else { "ERROR" };
        self.info(&format!(
            "COMMAND_END: command={command_name} status={status} elapsed_ms={elapsed_ms}"
        ));
    }

    // ─── 函数执行跟踪 ────────────────────────────────────────

    /// 记录函数进入。
    pub fn log_fn_enter(&self, fn_name: &str) {
        self.debug(&format!("FN_ENTER: {fn_name}"));
    }

    /// 记录函数退出。
    pub fn log_fn_exit(&self, fn_name: &str, elapsed_us: u64) {
        self.debug(&format!("FN_EXIT: {fn_name} elapsed_us={elapsed_us}"));
    }

    /// 记录函数退出（含结果摘要）。
    pub fn log_fn_exit_with_result(&self, fn_name: &str, elapsed_us: u64, result: &str) {
        self.debug(&format!(
            "FN_EXIT: {fn_name} elapsed_us={elapsed_us} result={result}"
        ));
    }

    // ─── 线程跟踪 ────────────────────────────────────────────

    /// 记录线程创建。
    pub fn log_thread_spawn(&self, thread_name: &str) {
        self.debug(&format!(
            "THREAD_SPAWN: name={thread_name} caller={}",
            truncate_str(std::thread::current().name().unwrap_or("<unnamed>"), 32)
        ));
    }

    /// 记录线程开始执行。
    pub fn log_thread_enter(&self) {
        self.debug(&format!(
            "THREAD_ENTER: name={} id={:?}",
            std::thread::current().name().unwrap_or("<unnamed>"),
            std::thread::current().id()
        ));
    }

    /// 记录线程退出。
    pub fn log_thread_exit(&self) {
        self.debug(&format!(
            "THREAD_EXIT: name={} id={:?}",
            std::thread::current().name().unwrap_or("<unnamed>"),
            std::thread::current().id()
        ));
    }

    /// 记录线程 panic。
    pub fn log_thread_panic(&self, thread_name: &str, panic_msg: &str) {
        self.error(&format!(
            "THREAD_PANIC: name={thread_name} message=\"{panic_msg}\""
        ));
    }

    // ─── API 请求/响应 ───────────────────────────────────────

    /// 记录 API 请求。
    pub fn log_api_request(&self, provider: &str, model: &str, stream: bool) {
        self.info(&format!(
            "API_REQUEST: provider={provider} model={model} stream={stream}"
        ));
    }

    /// 记录 API 请求（含消息数）。
    pub fn log_api_request_detailed(
        &self,
        provider: &str,
        model: &str,
        stream: bool,
        message_count: usize,
        tool_count: usize,
    ) {
        self.info(&format!(
            "API_REQUEST: provider={provider} model={model} stream={stream} messages={message_count} tools={tool_count}"
        ));
    }

    /// 记录 API 响应。
    pub fn log_api_response(&self, provider: &str, status_code: u16, elapsed_ms: u64) {
        self.info(&format!(
            "API_RESPONSE: provider={provider} status={status_code} elapsed_ms={elapsed_ms}"
        ));
    }

    /// 记录 API 响应（含 token 用量）。
    pub fn log_api_response_detailed(
        &self,
        provider: &str,
        status_code: u16,
        elapsed_ms: u64,
        input_tokens: u64,
        output_tokens: u64,
    ) {
        self.info(&format!(
            "API_RESPONSE: provider={provider} status={status_code} elapsed_ms={elapsed_ms} input_tokens={input_tokens} output_tokens={output_tokens}"
        ));
    }

    /// 记录 API 错误。
    pub fn log_api_error(&self, provider: &str, error: &str) {
        self.error(&format!("API_ERROR: provider={provider} error=\"{error}\""));
    }

    /// 记录 API 重试。
    pub fn log_api_retry(&self, provider: &str, attempt: u32, max_retries: u32, reason: &str) {
        self.warn(&format!(
            "API_RETRY: provider={provider} attempt={attempt}/{max_retries} reason=\"{reason}\""
        ));
    }

    /// 记录 SSE 流事件。
    pub fn log_sse_event(&self, event_type: &str) {
        self.debug(&format!("SSE_EVENT: type={event_type}"));
    }

    /// 记录流式响应超时。
    pub fn log_stream_timeout(&self, provider: &str, elapsed_ms: u64) {
        self.warn(&format!(
            "STREAM_TIMEOUT: provider={provider} idle_ms={elapsed_ms}"
        ));
    }

    // ─── 工具调用 ────────────────────────────────────────────

    /// 记录工具调用开始。
    pub fn log_tool_call(&self, tool_name: &str, tool_use_id: &str) {
        self.info(&format!("TOOL_CALL: name={tool_name} id={tool_use_id}"));
    }

    /// 记录工具调用（含输入摘要）。
    pub fn log_tool_call_detailed(&self, tool_name: &str, tool_use_id: &str, input_summary: &str) {
        self.info(&format!(
            "TOOL_CALL: name={tool_name} id={tool_use_id} input_chars={}",
            input_summary.chars().count()
        ));
    }

    /// 记录工具结果。
    pub fn log_tool_result(&self, tool_use_id: &str, is_error: bool) {
        let status = if is_error { "ERROR" } else { "OK" };
        self.info(&format!("TOOL_RESULT: id={tool_use_id} status={status}"));
    }

    /// 记录工具结果（含耗时和输出摘要）。
    pub fn log_tool_result_detailed(
        &self,
        tool_use_id: &str,
        is_error: bool,
        elapsed_ms: u64,
        output_summary: &str,
    ) {
        let status = if is_error { "ERROR" } else { "OK" };
        self.info(&format!(
            "TOOL_RESULT: id={tool_use_id} status={status} elapsed_ms={elapsed_ms} output_chars={}",
            output_summary.chars().count()
        ));
    }

    /// 记录工具执行开始。
    pub fn log_tool_execute_start(&self, tool_name: &str, tool_use_id: &str) {
        self.debug(&format!(
            "TOOL_EXECUTE_START: name={tool_name} id={tool_use_id}"
        ));
    }

    /// 记录工具执行结束。
    pub fn log_tool_execute_end(&self, tool_name: &str, tool_use_id: &str, elapsed_ms: u64) {
        self.debug(&format!(
            "TOOL_EXECUTE_END: name={tool_name} id={tool_use_id} elapsed_ms={elapsed_ms}"
        ));
    }

    // ─── 会话事件 ────────────────────────────────────────────

    /// 记录会话事件。
    pub fn log_session_event(&self, event_type: &str, detail: &str) {
        self.info(&format!("SESSION_EVENT: type={event_type} detail={detail}"));
    }

    /// 记录会话创建。
    pub fn log_session_create(&self, session_id: &str) {
        self.info(&format!("SESSION_CREATE: id={session_id}"));
    }

    /// 记录会话恢复。
    pub fn log_session_resume(&self, session_id: &str) {
        self.info(&format!("SESSION_RESUME: id={session_id}"));
    }

    /// 记录会话压缩。
    pub fn log_session_compact(&self, before_msgs: usize, after_msgs: usize) {
        self.info(&format!(
            "SESSION_COMPACT: before={before_msgs} after={after_msgs}"
        ));
    }

    // ─── 消息/对话 ────────────────────────────────────────────

    /// 记录消息追加。
    pub fn log_message_append(&self, role: &str, block_count: usize) {
        self.debug(&format!("MESSAGE_APPEND: role={role} blocks={block_count}"));
    }

    /// 记录流式文本增量。
    pub fn log_stream_text_delta(&self, text: &str) {
        self.debug(&format!(
            "STREAM_TEXT_DELTA: chars={}",
            text.chars().count()
        ));
    }

    // ─── 配置 ────────────────────────────────────────────────

    /// 记录配置加载。
    pub fn log_config_load(&self, config_files: &[String]) {
        self.info(&format!("CONFIG_LOAD: files=[{}]", config_files.join(", ")));
    }

    /// 记录配置变更。
    pub fn log_config_change(&self, key: &str, value: &str) {
        self.info(&format!(
            "CONFIG_CHANGE: {key} value_chars={}",
            value.chars().count()
        ));
    }

    // ─── 权限 ────────────────────────────────────────────────

    /// 记录权限检查。
    pub fn log_permission_check(&self, tool_name: &str, decision: &str) {
        self.debug(&format!(
            "PERMISSION_CHECK: tool={tool_name} decision={decision}"
        ));
    }

    /// 记录权限请求。
    pub fn log_permission_request(&self, tool_name: &str, reason: &str) {
        self.info(&format!(
            "PERMISSION_REQUEST: tool={tool_name} reason=\"{reason}\""
        ));
    }

    // ─── 错误与异常 ──────────────────────────────────────────

    /// 记录错误（含上下文）。
    pub fn log_error_context(&self, error: &str, context: &str) {
        self.error(&format!("ERROR: {error} context={context}"));
    }

    /// 记录 panic 捕获。
    pub fn log_panic_caught(&self, panic_msg: &str, location: &str) {
        self.error(&format!(
            "PANIC_CAUGHT: location={location} message=\"{panic_msg}\""
        ));
    }

    // ─── 通用分隔线 ──────────────────────────────────────────

    /// 记录分隔线。
    pub fn log_separator(&self) {
        self.debug("──────────────────────────────────────────────────");
    }

    /// 记录阶段标记。
    pub fn log_phase(&self, phase: &str) {
        self.info(&format!("── PHASE: {phase} ──"));
    }
}

// ─── 辅助函数 ────────────────────────────────────────────────

/// 截断字符串到指定长度，超出部分用 "..." 替代。
///
/// 安全处理 Unicode 字符边界，避免截断到字符中间。
fn truncate_str(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        s.to_string()
    } else {
        // 找到不超过 max_len 的最后一个字符边界
        let mut char_end = max_len;
        while !s.is_char_boundary(char_end) && char_end > 0 {
            char_end -= 1;
        }
        format!("{}...", &s[..char_end])
    }
}

/// 生成当前时间的格式化字符串。
///
/// 格式为 `YYYY-MM-DD HH:MM:SS.mmm`（毫秒级精度）。
fn chrono_now_string() -> String {
    let duration = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = duration.as_secs();
    let millis = duration.subsec_millis();

    let days = secs / 86400;
    let time_of_day = secs % 86400;
    let hours = time_of_day / 3600;
    let minutes = (time_of_day % 3600) / 60;
    let seconds = time_of_day % 60;

    let (year, month, day) = days_to_date(days);

    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        year, month, day, hours, minutes, seconds, millis
    )
}

/// 将 Unix epoch 以来的天数转换为 (year, month, day)。
fn days_to_date(days_since_epoch: u64) -> (u64, u64, u64) {
    let mut year = 1970u64;
    let mut remaining_days = days_since_epoch;

    loop {
        let days_in_year = if is_leap_year(year) { 366 } else { 365 };
        if remaining_days < days_in_year {
            break;
        }
        remaining_days -= days_in_year;
        year += 1;
    }

    let leap = is_leap_year(year);
    let month_days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];

    let mut month = 1u64;
    for &days_in_month in &month_days {
        if remaining_days < days_in_month {
            break;
        }
        remaining_days -= days_in_month;
        month += 1;
    }

    let day = remaining_days + 1;
    (year, month, day)
}

/// 判断是否为闰年。
fn is_leap_year(year: u64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

// ─── 全局单例 ────────────────────────────────────────────────

use std::sync::OnceLock;

static GLOBAL_DEBUG_LOGGER: OnceLock<DebugLogger> = OnceLock::new();

/// 初始化全局 debug logger。
///
/// 只能调用一次，后续调用会被忽略。
/// 返回 logger 的引用。
pub fn init_global_debug_logger(enabled: bool, workspace_root: &Path) -> &'static DebugLogger {
    GLOBAL_DEBUG_LOGGER.get_or_init(|| DebugLogger::init(enabled, workspace_root))
}

/// 获取全局 debug logger 引用。
///
/// 如果尚未初始化，返回一个空操作的 logger。
pub fn global_debug_logger() -> &'static DebugLogger {
    GLOBAL_DEBUG_LOGGER.get_or_init(|| DebugLogger {
        path: PathBuf::new(),
        file: None,
    })
}

// ─── 便捷宏 ──────────────────────────────────────────────────

/// 记录 debug 日志。
#[macro_export]
macro_rules! debug_log {
    ($($arg:tt)*) => {
        $crate::debug::global_debug_logger().debug(&format!($($arg)*))
    };
}

/// 记录 info 日志。
#[macro_export]
macro_rules! debug_log_info {
    ($($arg:tt)*) => {
        $crate::debug::global_debug_logger().info(&format!($($arg)*))
    };
}

/// 记录 warn 日志。
#[macro_export]
macro_rules! debug_log_warn {
    ($($arg:tt)*) => {
        $crate::debug::global_debug_logger().warn(&format!($($arg)*))
    };
}

/// 记录 error 日志。
#[macro_export]
macro_rules! debug_log_error {
    ($($arg:tt)*) => {
        $crate::debug::global_debug_logger().error(&format!($($arg)*))
    };
}

/// 记录函数进入（自动使用函数名）。
#[macro_export]
macro_rules! debug_fn_enter {
    () => {
        $crate::debug::global_debug_logger().log_fn_enter({
            // 使用 caller location 获取函数名
            fn f() {}
            fn type_name_of<T>(_: T) -> &'static str {
                std::any::type_name::<T>()
            }
            let name = type_name_of(f);
            // 提取函数名部分
            &name[..name.len() - 3]
        });
    };
}

/// 记录函数进入（指定名称）。
#[macro_export]
macro_rules! debug_fn_enter_named {
    ($name:expr) => {
        $crate::debug::global_debug_logger().log_fn_enter($name);
    };
}

/// 记录函数退出（指定名称和耗时）。
#[macro_export]
macro_rules! debug_fn_exit {
    ($name:expr, $elapsed_us:expr) => {
        $crate::debug::global_debug_logger().log_fn_exit($name, $elapsed_us);
    };
}

/// 记录线程进入。
#[macro_export]
macro_rules! debug_thread_enter {
    () => {
        $crate::debug::global_debug_logger().log_thread_enter();
    };
}

/// 记录线程退出。
#[macro_export]
macro_rules! debug_thread_exit {
    () => {
        $crate::debug::global_debug_logger().log_thread_exit();
    };
}

// ─── 测试 ────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    #[test]
    fn prune_debug_logs_caps_count_and_age_and_spares_current_and_foreign_files() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("debug-current.log");
        std::fs::write(&current, "x").unwrap();
        std::fs::write(dir.path().join("keep-me.txt"), "x").unwrap();
        for index in 0..(DEBUG_LOG_KEEP + 5) {
            std::fs::write(dir.path().join(format!("debug-{index}.log")), "x").unwrap();
        }
        let old = dir.path().join("debug-ancient.log");
        std::fs::write(&old, "x").unwrap();
        let ancient =
            std::time::SystemTime::now() - DEBUG_LOG_MAX_AGE - std::time::Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(ancient)
            .unwrap();

        prune_debug_logs(dir.path(), &current);

        let remaining: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(current.exists(), "current log must survive");
        assert!(
            dir.path().join("keep-me.txt").exists(),
            "foreign file must survive"
        );
        assert!(
            !old.exists(),
            "log older than the retention window is removed"
        );
        let debug_logs = remaining
            .iter()
            .filter(|name| name.starts_with("debug-") && name.as_str() != "debug-current.log")
            .count();
        assert_eq!(debug_logs, DEBUG_LOG_KEEP);
    }

    use super::*;
    use std::fs;

    #[test]
    fn debug_logger_disabled_is_noop() {
        let logger = DebugLogger::init(false, Path::new("."));
        assert!(!logger.is_enabled());
        logger.info("test");
        logger.debug("test");
        logger.warn("test");
        logger.error("test");
    }

    #[test]
    fn debug_logger_does_not_persist_user_or_tool_payloads() {
        let root = temp_dir("payload-security");
        let logger = DebugLogger::init(true, &root);
        let secret = "arbitrary-sensitive-input-with-no-key-prefix";
        logger.log_program_start("test", &[secret.into()]);
        logger.log_raw_args(&[secret.into()]);
        logger.log_user_input(secret);
        logger.log_user_input_multiline(secret, 1);
        for command in [
            crate::CliCommand::Query {
                prompt: secret.into(),
                resume: Some(secret.into()),
            },
            crate::CliCommand::ConfigSet {
                key: "api_key".into(),
                value: secret.into(),
                source: None,
            },
            crate::CliCommand::DebugAssist {
                issue: secret.into(),
            },
        ] {
            let name = logger.log_command_dispatch(&command);
            logger.log_command_end(name, true, 1);
        }
        logger.log_tool_call_detailed("Read", "call", secret);
        logger.log_tool_result_detailed("call", false, 1, secret);
        logger.log_stream_text_delta(secret);
        logger.log_config_change("api.api_key", secret);
        logger.info("Bearer abcdefghijklmnopqrstuvwxyz");
        let content = fs::read_to_string(logger.path()).unwrap();
        assert!(!content.contains(secret));
        assert!(content.contains("COMMAND_PARSED: command=query"));
        assert!(content.contains("COMMAND_END: command=config_set"));
        assert!(!content.contains("abcdefghijklmnopqrstuvwxyz"));
        assert!(!root.join("debug.log").exists());
    }

    #[test]
    fn debug_logger_enabled_creates_file() {
        let dir = temp_dir("enabled");
        fs::create_dir_all(&dir).unwrap();

        let logger = DebugLogger::init(true, &dir);
        assert!(logger.is_enabled());

        logger.info("test message");
        logger.debug("debug message");
        logger.warn("warn message");
        logger.error("error message");

        let log_path = logger.path().to_path_buf();
        assert!(log_path.exists());

        let contents = fs::read_to_string(&log_path).unwrap();
        assert!(contents.contains("[INFO] test message"));
        assert!(contents.contains("[DEBUG] debug message"));
        assert!(contents.contains("[WARN] warn message"));
        assert!(contents.contains("[ERROR] error message"));
        assert!(contents.contains("PoemAI debug session started"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn debug_logger_sessions_use_separate_private_files() {
        let dir = temp_dir("append");
        fs::create_dir_all(&dir).unwrap();

        let logger1 = DebugLogger::init(true, &dir);
        logger1.info("first session");

        let logger2 = DebugLogger::init(true, &dir);
        logger2.info("second session");

        assert_ne!(logger1.path(), logger2.path());
        let first = fs::read_to_string(logger1.path()).unwrap();
        let second = fs::read_to_string(logger2.path()).unwrap();
        assert!(first.contains("first session"));
        assert!(!first.contains("second session"));
        assert!(second.contains("second session"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn debug_logger_lifecycle_methods() {
        let dir = temp_dir("lifecycle");
        fs::create_dir_all(&dir).unwrap();

        let logger = DebugLogger::init(true, &dir);
        logger.log_program_start("1.0.0", &["poem".to_string(), "--debug".to_string()]);
        logger.log_user_input("写一首诗");
        logger.log_user_input_multiline("第一行\n第二行\n第三行", 3);
        logger.log_command_parsed("query");
        logger.log_command_start("query");
        logger.log_command_end("query", true, 150);
        logger.log_program_end(0, 5000);

        let contents = fs::read_to_string(logger.path()).unwrap();
        assert!(contents.contains("PROGRAM_START: version=1.0.0"));
        assert!(contents.contains("USER_INPUT: chars=4"));
        assert!(!contents.contains("写一首诗"));
        assert!(contents.contains("USER_INPUT: lines=3"));
        assert!(contents.contains("COMMAND_PARSED: command=query"));
        assert!(contents.contains("COMMAND_START: command=query"));
        assert!(contents.contains("COMMAND_END: command=query status=OK"));
        assert!(contents.contains("PROGRAM_END: exit_code=0"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn debug_logger_function_trace() {
        let dir = temp_dir("fn_trace");
        fs::create_dir_all(&dir).unwrap();

        let logger = DebugLogger::init(true, &dir);
        logger.log_fn_enter("do_query");
        logger.log_fn_exit("do_query", 1234);
        logger.log_fn_exit_with_result("do_query", 1234, "Ok(3 messages)");

        let contents = fs::read_to_string(logger.path()).unwrap();
        assert!(contents.contains("FN_ENTER: do_query"));
        assert!(contents.contains("FN_EXIT: do_query elapsed_us=1234"));
        assert!(contents.contains("FN_EXIT: do_query elapsed_us=1234 result=Ok(3 messages)"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn debug_logger_thread_trace() {
        let dir = temp_dir("thread");
        fs::create_dir_all(&dir).unwrap();

        let logger = DebugLogger::init(true, &dir);
        logger.log_thread_spawn("worker-1");
        logger.log_thread_enter();
        logger.log_thread_exit();
        logger.log_thread_panic("worker-1", "unexpected error");

        let contents = fs::read_to_string(logger.path()).unwrap();
        assert!(contents.contains("THREAD_SPAWN: name=worker-1"));
        assert!(contents.contains("THREAD_ENTER:"));
        assert!(contents.contains("THREAD_EXIT:"));
        assert!(contents.contains("THREAD_PANIC: name=worker-1"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn debug_logger_api_trace() {
        let dir = temp_dir("api");
        fs::create_dir_all(&dir).unwrap();

        let logger = DebugLogger::init(true, &dir);
        logger.log_api_request("anthropic", "claude-sonnet-4-20250514", true);
        logger.log_api_request_detailed("anthropic", "claude-sonnet-4-20250514", true, 5, 10);
        logger.log_api_response("anthropic", 200, 1200);
        logger.log_api_response_detailed("anthropic", 200, 1200, 500, 200);
        logger.log_api_error("anthropic", "timeout");
        logger.log_api_retry("anthropic", 1, 5, "timeout");
        logger.log_sse_event("message_start");
        logger.log_stream_timeout("anthropic", 30000);

        let contents = fs::read_to_string(logger.path()).unwrap();
        assert!(contents.contains("API_REQUEST: provider=anthropic"));
        assert!(contents.contains("API_RESPONSE: provider=anthropic status=200"));
        assert!(contents.contains("API_ERROR: provider=anthropic error=\"timeout\""));
        assert!(contents.contains("API_RETRY: provider=anthropic attempt=1/5"));
        assert!(contents.contains("SSE_EVENT: type=message_start"));
        assert!(contents.contains("STREAM_TIMEOUT: provider=anthropic"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn debug_logger_tool_trace() {
        let dir = temp_dir("tool");
        fs::create_dir_all(&dir).unwrap();

        let logger = DebugLogger::init(true, &dir);
        logger.log_tool_call("Read", "toolu_001");
        logger.log_tool_call_detailed("Read", "toolu_001", "path=src/main.rs");
        logger.log_tool_execute_start("Read", "toolu_001");
        logger.log_tool_execute_end("Read", "toolu_001", 45);
        logger.log_tool_result("toolu_001", false);
        logger.log_tool_result_detailed("toolu_001", false, 45, "1024 bytes");

        let contents = fs::read_to_string(logger.path()).unwrap();
        assert!(contents.contains("TOOL_CALL: name=Read id=toolu_001"));
        assert!(contents.contains("TOOL_EXECUTE_START: name=Read id=toolu_001"));
        assert!(contents.contains("TOOL_EXECUTE_END: name=Read id=toolu_001 elapsed_ms=45"));
        assert!(contents.contains("TOOL_RESULT: id=toolu_001 status=OK"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn debug_logger_session_trace() {
        let dir = temp_dir("session");
        fs::create_dir_all(&dir).unwrap();

        let logger = DebugLogger::init(true, &dir);
        logger.log_session_create("session-001");
        logger.log_session_resume("session-001");
        logger.log_session_compact(50, 10);
        logger.log_session_event("started", "session-001");
        logger.log_message_append("user", 1);
        logger.log_message_append("assistant", 3);
        logger.log_stream_text_delta("这是模型返回的文本内容...");

        let contents = fs::read_to_string(logger.path()).unwrap();
        assert!(contents.contains("SESSION_CREATE: id=session-001"));
        assert!(contents.contains("SESSION_RESUME: id=session-001"));
        assert!(contents.contains("SESSION_COMPACT: before=50 after=10"));
        assert!(contents.contains("MESSAGE_APPEND: role=user blocks=1"));
        assert!(contents.contains("MESSAGE_APPEND: role=assistant blocks=3"));
        assert!(contents.contains("STREAM_TEXT_DELTA:"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn debug_logger_config_and_permission() {
        let dir = temp_dir("config");
        fs::create_dir_all(&dir).unwrap();

        let logger = DebugLogger::init(true, &dir);
        logger.log_config_load(&[".poemrc.json".to_string()]);
        logger.log_config_change("model", "sonnet");
        logger.log_permission_check("Read", "allow");
        logger.log_permission_request("Bash", "git status");
        logger.log_error_context("file not found", "Read(src/main.rs)");
        logger.log_panic_caught("index out of bounds", "tui_app.rs:1234");
        logger.log_separator();
        logger.log_phase("TOOL_EXECUTION");

        let contents = fs::read_to_string(logger.path()).unwrap();
        assert!(contents.contains("CONFIG_LOAD:"));
        assert!(contents.contains("CONFIG_CHANGE: model value_chars=6"));
        assert!(contents.contains("PERMISSION_CHECK: tool=Read decision=allow"));
        assert!(contents.contains("PERMISSION_REQUEST: tool=Bash"));
        assert!(contents.contains("ERROR: file not found"));
        assert!(contents.contains("PANIC_CAUGHT:"));
        assert!(contents.contains("── PHASE: TOOL_EXECUTION ──"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn truncate_str_works() {
        assert_eq!(truncate_str("hello", 10), "hello");
        assert_eq!(truncate_str("hello world", 5), "hello...");
        assert_eq!(truncate_str("", 5), "");
    }

    #[test]
    fn truncate_str_unicode_safe() {
        // 使用制表符绘制字符（多字节 UTF-8）进行测试
        let box_str = "┌─────────────────────────────────────────────────┐";
        let truncated = truncate_str(box_str, 100);
        // 不应崩溃且应为有效 UTF-8
        assert!(truncated.is_char_boundary(truncated.len()));
        assert!(truncated.ends_with("..."));

        // 使用中文字符测试
        let chinese = "你好世界这是测试";
        let truncated = truncate_str(chinese, 10);
        assert!(truncated.is_char_boundary(truncated.len()));
        assert!(truncated.ends_with("..."));

        // 使用表情符号测试
        let emoji = "😀😃😄😁😆😅😂🤣😊😇";
        let truncated = truncate_str(emoji, 15);
        assert!(truncated.is_char_boundary(truncated.len()));
    }

    #[test]
    fn days_to_date_correctness() {
        assert_eq!(days_to_date(0), (1970, 1, 1));
        assert_eq!(days_to_date(1), (1970, 1, 2));
        assert_eq!(days_to_date(31), (1970, 2, 1));
        assert_eq!(days_to_date(365), (1971, 1, 1));
        assert_eq!(days_to_date(10957), (2000, 1, 1));
    }

    #[test]
    fn is_leap_year_correctness() {
        assert!(!is_leap_year(1970));
        assert!(is_leap_year(1972));
        assert!(!is_leap_year(1900));
        assert!(is_leap_year(2000));
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2023));
    }

    fn temp_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "poem-debug-{}-{}",
            name,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }
}
